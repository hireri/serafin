//! Optional search-history sync between paired devices, over the same encrypted channel as listening history (`sync`).
//! Uses per-query timestamps, per-query removal tombstones, and a `cleared_at` watermark so concurrent searches on two
//! devices merge cleanly and clears/deletions propagate instead of resurrecting.

use crate::app::App;
use crate::palette::RECENTS;
use crate::sync::{self, Msg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

const MAX_REMOVED: usize = 64;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct State {
    /// Recent searches, newest first: `(query, epoch_ms)`.
    pub entries: Vec<(String, i64)>,
    /// Epoch ms of the last "Clear search history"; entries at or before this are dropped.
    pub cleared_at: i64,
    /// Lowercase query -> epoch ms when it was individually removed.
    pub removed: HashMap<String, i64>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Stored {
    joined: bool,
    state: State,
}

struct St {
    stored: Stored,
    seen: Option<Vec<String>>,
}

static ST: Mutex<Option<St>> = Mutex::new(None);
static INCOMING: Mutex<Vec<State>> = Mutex::new(Vec::new());

fn with<R>(f: impl FnOnce(&mut St) -> R) -> R {
    f(ST.lock().unwrap().get_or_insert_with(|| St {
        stored: std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        seen: None,
    }))
}

fn path() -> std::path::PathBuf {
    crate::backend::data_dir().join("search-sync.json")
}

fn save(s: &Stored) {
    if let Err(e) = std::fs::write(path(), serde_json::to_vec(s).unwrap_or_default()) {
        eprintln!("search sync: can't save: {e}");
    }
}

/// This device's search history for the others, once it takes part.
pub(crate) fn message() -> Option<Msg> {
    with(|s| s.stored.joined.then(|| Msg::Searches { state: s.stored.state.clone() }))
}

/// Search history from another device, for the UI thread to apply.
pub(crate) fn receive(state: State) {
    INCOMING.lock().unwrap().push(state);
    crate::tray::wake();
}

impl State {
    /// Ordered query strings, newest first.
    pub fn queries(&self) -> Vec<String> {
        self.entries.iter().map(|(q, _)| q.clone()).collect()
    }

    fn normalize(&mut self) {
        self.removed.retain(|_, t| *t > self.cleared_at);
        if self.removed.len() > MAX_REMOVED {
            let mut pairs: Vec<_> = self.removed.drain().collect();
            pairs.sort_by(|a, b| b.1.cmp(&a.1));
            pairs.truncate(MAX_REMOVED);
            self.removed = pairs.into_iter().collect();
        }
        let mut best: HashMap<String, (String, i64)> = HashMap::new();
        for (q, at) in std::mem::take(&mut self.entries) {
            let q = q.trim().to_string();
            if q.is_empty() || at <= self.cleared_at {
                continue;
            }
            let key = q.to_lowercase();
            if self.removed.get(&key).is_some_and(|&rt| at <= rt) {
                continue;
            }
            match best.get_mut(&key) {
                Some(cur) if at > cur.1 || (at == cur.1 && q < cur.0) => *cur = (q, at),
                Some(_) => {}
                None => {
                    best.insert(key, (q, at));
                }
            }
        }
        let mut all: Vec<(String, i64)> = best.into_values().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(RECENTS);
        self.entries = all;
    }

    /// Incorporates local edits to `recents` (additions, re-searches, individual removals, or full clear).
    /// Returns true if the synced state changed and should be broadcast.
    fn note_local(&mut self, recents: &[String], prev_seen: Option<&[String]>, joined: bool, now: i64) -> bool {
        let before = self.clone();
        let top_stamp = self.entries.first().map_or(0, |(_, t)| *t).max(self.cleared_at);
        if recents.is_empty() {
            if joined && prev_seen.is_some_and(|p| !p.is_empty()) {
                self.cleared_at = top_stamp.max(now).max(self.cleared_at + 1);
                self.entries.clear();
                self.removed.clear();
            }
            return *self != before || !joined;
        }
        // Any query present in `prev_seen` (or our synced entries) that is gone from `recents` was removed locally.
        if joined && prev_seen.is_some() {
            let cur_keys: std::collections::HashSet<String> = recents.iter().map(|q| q.trim().to_lowercase()).collect();
            let rm_at = top_stamp.max(now).max(self.cleared_at + 1);
            for (q, _) in &self.entries {
                let k = q.to_lowercase();
                if !cur_keys.contains(&k) {
                    self.removed.entry(k).and_modify(|t| *t = (*t).max(rm_at)).or_insert(rm_at);
                }
            }
        }
        let existing: HashMap<String, i64> = self.entries.iter().map(|(q, t)| (q.to_lowercase(), *t)).collect();
        // Not right after a start (`prev_seen` unset): stamping the top search again would bring it back where it was cleared.
        let promoted = prev_seen.is_some_and(|p| p.first().map(|s| s.to_lowercase()) != recents.first().map(|s| s.to_lowercase()));
        let base = if joined { top_stamp.max(now).max(self.cleared_at + 1) } else { now.max(self.cleared_at + 1) };
        let mut next = Vec::with_capacity(recents.len());
        for (i, q) in recents.iter().enumerate() {
            let k = q.trim().to_lowercase();
            let at = if i == 0 && promoted && joined {
                base + 1
            } else if let Some(&t) = existing.get(&k) {
                t
            } else {
                // Preserve relative order when seeding or adding multiple items at once.
                (base - i as i64).max(self.cleared_at + 1)
            };
            // Re-searching a previously removed query supersedes its removal tombstone.
            if self.removed.get(&k).is_some_and(|&rt| at <= rt) {
                let fresh = self.removed[&k].max(now) + 1;
                next.push((q.clone(), fresh));
            } else {
                next.push((q.clone(), at));
            }
        }
        self.entries = next;
        self.normalize();
        *self != before || !joined
    }

    /// CRDT merge of another device's search history state. Returns true if the visible list changed.
    fn merge(&mut self, other: State) -> bool {
        let before = self.queries();
        self.cleared_at = self.cleared_at.max(other.cleared_at);
        for (k, t) in other.removed {
            self.removed.entry(k).and_modify(|e| *e = (*e).max(t)).or_insert(t);
        }
        self.entries.extend(other.entries);
        self.normalize();
        self.queries() != before
    }
}

impl App {
    /// Call every frame: sends search-history changes made here and merges those from linked devices.
    pub(crate) fn search_sync_tick(&mut self, ctx: &eframe::egui::Context) {
        let incoming = std::mem::take(&mut *INCOMING.lock().unwrap());
        let on = sync::linked() && sync::searches_on() && self.opts.keep_search;
        let updated = with(|s| {
            if !on {
                s.seen = None;
                if s.stored.joined {
                    // Kept entries would come back on joining again, though cleared here in between.
                    s.stored = Stored::default();
                    save(&s.stored);
                }
                return None;
            }
            let now = sync::epoch_ms();
            let mut broadcast = false;
            if s.seen.as_deref() != Some(self.recents.as_slice()) {
                let prev = s.seen.clone();
                if s.stored.state.note_local(&self.recents, prev.as_deref(), s.stored.joined, now) {
                    broadcast = true;
                }
                s.stored.joined = true;
                s.seen = Some(self.recents.clone());
                save(&s.stored);
            }
            let mut changed = false;
            for other in incoming {
                changed |= s.stored.state.merge(other);
            }
            if changed {
                let merged = s.stored.state.queries();
                s.seen = Some(merged.clone());
                save(&s.stored);
                if broadcast {
                    sync::send_msg(Msg::Searches { state: s.stored.state.clone() });
                }
                return Some(merged);
            }
            if broadcast {
                sync::send_msg(Msg::Searches { state: s.stored.state.clone() });
            }
            None
        });
        if let Some(recents) = updated {
            self.recents = recents;
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_concurrent_searches_and_respects_removes_and_clears() {
        let mut a = State::default();
        let mut b = State::default();
        assert!(a.note_local(&["miku".into()], None, false, 1000));
        assert!(b.note_local(&["ado".into()], None, false, 1050));

        assert!(a.merge(b.clone()));
        assert!(b.merge(a.clone()));
        assert_eq!(a.queries(), vec!["ado", "miku"]);
        assert_eq!(b.queries(), vec!["ado", "miku"]);

        // Removing one item on A removes it on B after merge.
        assert!(a.note_local(&["ado".into()], Some(&["ado".into(), "miku".into()]), true, 2000));
        assert!(b.merge(a.clone()));
        assert_eq!(b.queries(), vec!["ado"]);

        // Clearing on B clears A, while a newer search on A survives.
        assert!(b.note_local(&[], Some(&["ado".into()]), true, 3000));
        assert!(a.merge(b.clone()));
        assert!(a.queries().is_empty());
        assert!(a.note_local(&["yoasobi".into()], Some(&[]), true, 4000));
        assert!(b.merge(a.clone()));
        assert_eq!(b.queries(), vec!["yoasobi"]);

        // Cleared on A while B was closed: B's start must not bring its last search back.
        assert!(a.note_local(&[], Some(&["yoasobi".into()]), true, 5000));
        assert!(!b.note_local(&["yoasobi".into()], None, true, 6000));
        assert!(b.merge(a) && b.queries().is_empty());
    }
}
