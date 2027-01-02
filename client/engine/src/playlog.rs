//! Every counted play, one JSON line each (`plays.jsonl`), for the History & stats page.

use serafin_sources::Held;
use crate::store::now_ms;
use crate::{say, Result};
use serafin_sources::Track;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Epoch milliseconds.
    pub at: u64,
    pub track: Track,
    /// The device it was played on, when it came from another one.
    #[serde(default)]
    pub dev: Option<String>,
    /// Heard in a listening party. Nothing about which one or with whom.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub party: bool,
}

pub struct PlayLog {
    file: Mutex<PathBuf>,
}

impl PlayLog {
    pub fn new(file: PathBuf) -> Self {
        Self { file: Mutex::new(file) }
    }

    /// Oldest first. A line cut short by a crash is skipped.
    pub fn all(&self) -> Vec<Entry> {
        read(&self.file.held())
    }

    pub fn add(&self, track: Track, party: bool) -> Result<()> {
        append(&self.file.held(), &[Entry { at: now_ms(), track, dev: None, party }])
    }

    /// Removes the plays up to `before` (epoch ms); later ones stay.
    pub fn clear(&self, before: u64) -> Result<()> {
        let file = self.file.held();
        let mut kept = vec![];
        for e in read(&file).iter().filter(|e| e.at > before) {
            serde_json::to_writer(&mut kept, e).map_err(say)?;
            kept.push(b'\n');
        }
        crate::store::replace(&file, &kept)
    }

    /// Adds the plays not logged yet, and says how many there were.
    pub fn import(&self, plays: Vec<Entry>) -> Result<usize> {
        let file = self.file.held();
        let mut seen: HashSet<(u64, String)> = read(&file).iter().map(dedup_key).collect();
        let fresh: Vec<Entry> = plays.into_iter().filter(|e| seen.insert(dedup_key(e))).collect();
        append(&file, &fresh)?;
        Ok(fresh.len())
    }
}

/// Identity of a play for deduplication: `(at, id)`, stripping the server tag from Jellyfin/Navidrome
/// ids (`<kind>-<tag>:<raw>` -> `<kind>:<raw>`) so plays logged before and after `rekey` or across two
/// devices' old random 4-hex server ids collapse instead of double-counting.
pub fn dedup_key(e: &Entry) -> (u64, String) {
    let key = match e.track.id.split_once(':') {
        Some((src, raw)) => match src.split_once('-') {
            Some((kind @ ("jellyfin" | "navidrome"), _)) => format!("{kind}:{raw}"),
            _ => e.track.id.clone(),
        },
        None => e.track.id.clone(),
    };
    (e.at, key)
}

/// Drops duplicate plays (keeping the first, or replacing an old 4-hex server id with a newer canonical one).
pub fn dedup(plays: Vec<Entry>) -> Vec<Entry> {
    let mut index: std::collections::HashMap<(u64, String), usize> = std::collections::HashMap::new();
    let mut out: Vec<Entry> = Vec::with_capacity(plays.len());
    let is_old_tag = |e: &Entry| e.track.source.split_once('-').is_some_and(|(k, tag)| matches!(k, "jellyfin" | "navidrome") && tag.len() == 4);
    for e in plays {
        let k = dedup_key(&e);
        if let Some(&i) = index.get(&k) {
            let party = out[i].party || e.party;
            if is_old_tag(&out[i]) && !is_old_tag(&e) {
                out[i] = e;
            }
            out[i].party = party;
        } else {
            index.insert(k, out.len());
            out.push(e);
        }
    }
    out
}

fn read(file: &PathBuf) -> Vec<Entry> {
    let text = std::fs::read(file).unwrap_or_default();
    text.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
}

fn append(file: &PathBuf, plays: &[Entry]) -> Result<()> {
    if plays.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    // After a line cut short by a crash, a new one would be lost with it.
    if std::fs::read(file).is_ok_and(|b| b.last().is_some_and(|l| *l != b'\n')) {
        text.push('\n');
    }
    for p in plays {
        text += &serde_json::to_string(p).map_err(say)?;
        text.push('\n');
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(say)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(file).and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| format!("Can't save the play: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: u64, source: &str, raw: &str) -> Entry {
        let id = if source == "yt" { raw.into() } else { format!("{source}:{raw}") };
        Entry { at, track: Track { id, source: source.into(), ..Default::default() }, dev: None, party: false }
    }

    #[test]
    fn the_party_flag_is_only_written_when_set_and_old_lines_still_load() {
        let old = r#"{"at":1,"track":{"id":"a","title":"","artists":[],"source":"yt"}}"#;
        let mut e: Entry = serde_json::from_str(&serde_json::to_string(&entry(1, "yt", "a")).unwrap()).unwrap();
        assert!(!serde_json::to_string(&e).unwrap().contains("party"));
        assert!(!serde_json::from_str::<Entry>(old).is_ok_and(|e| e.party));
        assert!(serde_json::from_str::<Entry>(old).is_ok());
        e.party = true;
        assert!(serde_json::from_str::<Entry>(&serde_json::to_string(&e).unwrap()).unwrap().party);
    }

    #[test]
    fn rekeyed_jellyfin_play_is_not_duplicated_on_import_or_read() {
        let dir = std::env::temp_dir().join(format!("serafin-playlog-{}", std::process::id()));
        let file = dir.join("plays.jsonl");
        let log = PlayLog::new(file);
        let old = entry(1000, "jellyfin-2aa5", "track1");
        let new = entry(1000, "jellyfin-3b56bddeb14457a9", "track1");
        let later = entry(2000, "jellyfin-3b56bddeb14457a9", "track1");

        assert_eq!(log.import(vec![old.clone()]).unwrap(), 1);
        assert_eq!(log.import(vec![new.clone(), later.clone()]).unwrap(), 1);
        assert_eq!(log.all().len(), 2);

        log.clear(1500).unwrap();
        assert_eq!(log.all().iter().map(|e| e.at).collect::<Vec<_>>(), [2000]);

        let collapsed = dedup(vec![old, new, later]);
        assert_eq!(collapsed.len(), 2);
        assert_eq!(collapsed[0].track.source, "jellyfin-3b56bddeb14457a9");
        assert_eq!(collapsed[1].at, 2000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
