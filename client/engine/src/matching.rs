//! Whether two listings from different services are the same recording.

use crate::store::{now_ms, replace};
use serafin_sources::Track;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Lowercase words without accents or punctuation, in any script.
pub fn normalized(s: &str) -> String {
    let plain: String = s.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

const VERSIONS: [&str; 11] = ["remix", "live", "acoustic", "instrumental", "unplugged", "extended", "sped up", "slowed", "nightcore", "karaoke", "cover"];

fn versions(title: &str) -> BTreeSet<&'static str> {
    let padded = format!(" {} ", normalized(title));
    VERSIONS.into_iter().filter(|v| padded.contains(&format!(" {v} "))).collect()
}

/// The title without bracketed parts and without the artist in front of a dash.
fn core(title: &str, artist: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0);
    for c in title.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                out.push(' ');
            }
            ')' | ']' | '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let artist = normalized(artist);
    match out.split_once(" - ") {
        Some((head, tail)) => {
            let head_n = normalized(head);
            let by = !artist.is_empty() && (artist.contains(&head_n) || head_n.contains(&artist));
            normalized(if by { tail } else { head })
        }
        None => normalized(&out),
    }
}

fn names(artists: &str) -> BTreeSet<String> {
    let mut names = vec![String::new()];
    for word in artists.replace([',', '&', '/'], " , ").split_whitespace() {
        match word.to_lowercase().trim_end_matches('.') {
            "," | "feat" | "ft" | "featuring" | "x" => names.push(String::new()),
            _ => {
                let name = names.last_mut().unwrap();
                name.push(' ');
                name.push_str(word);
            }
        }
    }
    names.iter().map(|n| normalized(n)).filter(|n| !n.is_empty()).collect()
}

pub struct Wanted<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub seconds: Option<u32>,
    pub album: Option<&'a str>,
}

/// `None` when `hit` is something else. A song by other artists only counts when the title and the length are the same.
fn score(hit: &Track, want: &Wanted) -> Option<u32> {
    let (a, b) = (core(want.title, want.artist), core(&hit.title, want.artist));
    if a.is_empty() || b.is_empty() || versions(want.title) != versions(&hit.title) {
        return None;
    }
    let long = |s: &str| s.chars().count() > 3;
    let exact = a == b;
    if !exact && !(long(&a) && long(&b) && (a.contains(&b) || b.contains(&a))) {
        return None;
    }
    let shared = !names(want.artist).is_disjoint(&names(&hit.artists.join(", ")));
    let drift = want.seconds.zip(hit.duration_sec).map(|(a, b)| a.abs_diff(b));
    if drift.is_some_and(|d| d > 30) || !(shared || exact && drift.is_some_and(|d| d <= 2)) {
        return None;
    }
    let close = match drift {
        None => 0,
        Some(..=3) => 25,
        Some(..=10) => 15,
        Some(_) => 5,
    };
    let album = want.album.zip(hit.album.as_deref()).is_some_and(|(a, b)| !a.is_empty() && normalized(a) == normalized(b));
    Some(if exact { 100 } else { 60 } + if shared { 40 } else { 0 } + close + if album { 10 } else { 0 })
}

/// The first of equals wins: services list their likeliest hit first.
pub fn best(hits: Vec<Track>, want: &Wanted) -> Option<Track> {
    let mut top: Option<(u32, Track)> = None;
    for hit in hits {
        if let Some(s) = score(&hit, want).filter(|s| top.as_ref().is_none_or(|t| *s > t.0)) {
            top = Some((s, hit));
        }
    }
    top.map(|t| t.1)
}

/// Like [`best`], but only the same edit, to stand in for a song that can't be played.
pub fn same_edit(hits: Vec<Track>, title: &str, artist: &str, seconds: Option<u32>) -> Option<Track> {
    let near = |t: &Track| seconds.zip(t.duration_sec).is_none_or(|(a, b)| a.abs_diff(b) <= 5);
    best(hits.into_iter().filter(near).collect(), &Wanted { title, artist, seconds, album: None })
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    track: Option<Track>,
    #[serde(default)]
    at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Entries {
    entries: HashMap<String, Entry>,
}

/// Which YouTube Music song each Spotify track turned out to be, kept in `spotify-matches.json`.
pub struct Matches {
    file: PathBuf,
    entries: Mutex<Entries>,
    saving: Mutex<bool>,
}

/// A song that wasn't found is looked for again after a day.
const MISS_MS: u64 = 24 * 60 * 60 * 1000;

impl Matches {
    pub fn load(file: PathBuf) -> Arc<Self> {
        let entries = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Arc::new(Self { file, entries: Mutex::new(entries), saving: Mutex::new(false) })
    }

    pub fn key(id: &str, want: &Wanted) -> String {
        if !id.is_empty() {
            return format!("spotify:{}", id.trim_start_matches("spotify:"));
        }
        let seconds = want.seconds.map_or(String::new(), |s| s.to_string());
        format!("meta:{}|{}|{seconds}|{}", normalized(want.title), normalized(want.artist), normalized(want.album.unwrap_or_default()))
    }

    /// `Some(None)` when it is known not to be there.
    pub fn get(&self, key: &str) -> Option<Option<Track>> {
        let entries = self.entries.lock().unwrap();
        let e = entries.entries.get(key)?;
        (e.track.is_some() || now_ms().saturating_sub(e.at) < MISS_MS).then(|| e.track.clone())
    }

    pub fn put(self: &Arc<Self>, key: String, track: Option<Track>) {
        self.entries.lock().unwrap().entries.insert(key, Entry { track, at: now_ms() });
        // Matches come in bursts, so one save covers a couple of seconds of them.
        if !std::mem::replace(&mut *self.saving.lock().unwrap(), true) {
            let me = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                *me.saving.lock().unwrap() = false;
                let bytes = serde_json::to_vec(&*me.entries.lock().unwrap());
                if let Err(e) = bytes.map_err(|e| e.to_string()).and_then(|b| replace(&me.file, &b)) {
                    eprintln!("matches: {e}");
                }
            });
        }
    }
}
