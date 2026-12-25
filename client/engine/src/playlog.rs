//! Every counted play, one JSON line each (`plays.jsonl`), for the History & stats page.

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
        read(&self.file.lock().unwrap())
    }

    pub fn add(&self, track: Track) -> Result<()> {
        append(&self.file.lock().unwrap(), &[Entry { at: now_ms(), track, dev: None }])
    }

    /// Adds the plays not logged yet, and says how many there were.
    pub fn import(&self, plays: Vec<Entry>) -> Result<usize> {
        let file = self.file.lock().unwrap();
        let mut seen: HashSet<(u64, String)> = read(&file).into_iter().map(|e| (e.at, e.track.id)).collect();
        let fresh: Vec<Entry> = plays.into_iter().filter(|e| seen.insert((e.at, e.track.id.clone()))).collect();
        append(&file, &fresh)?;
        Ok(fresh.len())
    }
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
