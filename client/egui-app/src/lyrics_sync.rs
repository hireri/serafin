//! Lyrics providers picked by hand for a song (`Player::lyr_pick`), shared between linked devices over the same encrypted
//! channel as settings (`sync`). Each pick carries when it was made and the later one wins, so a song shows the same lyrics everywhere.

use crate::app::App;
use crate::sync::{self, Msg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

/// `data::song_key` to the provider's name and when it was picked (epoch ms).
pub(crate) type Picks = HashMap<String, (String, i64)>;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Stored {
    /// Taking part. Picks made while it was not are stamped oldest, so the others' win on joining.
    joined: bool,
    picks: Picks,
}

static ST: Mutex<Option<Stored>> = Mutex::new(None);
static INCOMING: Mutex<Vec<Picks>> = Mutex::new(Vec::new());

fn path() -> std::path::PathBuf {
    crate::backend::data_dir().join("lyrics-sync.json")
}

fn with<R>(f: impl FnOnce(&mut Stored) -> R) -> R {
    f(ST.lock().unwrap().get_or_insert_with(|| std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()))
}

fn save(s: &Stored) {
    if let Err(e) = std::fs::write(path(), serde_json::to_vec(s).unwrap_or_default()) {
        eprintln!("lyrics sync: can't save: {e}");
    }
}

/// This device's picks for the others, once it takes part.
pub(crate) fn message() -> Option<Msg> {
    with(|s| (s.joined && !s.picks.is_empty()).then(|| Msg::LyrPicks { picks: s.picks.clone() }))
}

/// Picks from another device, for the UI thread to apply.
pub(crate) fn receive(picks: Picks) {
    INCOMING.lock().unwrap().push(picks);
    crate::tray::wake();
}

impl Stored {
    /// Stamps the picks in `local` that differ from what is stored; true if any did.
    fn note(&mut self, local: &HashMap<String, String>, now: i64) -> bool {
        let mut changed = !self.joined;
        for (k, v) in local {
            let old = self.picks.get(k);
            if old.is_some_and(|o| o.0 == *v) {
                continue;
            }
            let at = match old {
                Some(o) if self.joined => now.max(o.1 + 1),
                _ if self.joined => now,
                _ => 1,
            };
            self.picks.insert(k.clone(), (v.clone(), at));
            changed = true;
        }
        self.joined = true;
        changed
    }

    /// Takes over the newer of `theirs`; returns the picks whose provider changed. Equal times settle on the same one everywhere.
    fn merge(&mut self, theirs: Picks) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (k, (v, at)) in theirs {
            if self.picks.get(&k).is_some_and(|m| (at, &v) <= (m.1, &m.0)) {
                continue;
            }
            self.picks.insert(k.clone(), (v.clone(), at));
            out.push((k, v));
        }
        out
    }
}

impl App {
    /// Call every frame: sends lyrics picks made here and applies those made on another device.
    pub(crate) fn lyrics_sync_tick(&mut self, ctx: &eframe::egui::Context) {
        let incoming = std::mem::take(&mut *INCOMING.lock().unwrap());
        let on = sync::linked() && sync::lyrics_on();
        let applied = with(|s| {
            if !on {
                if s.joined {
                    s.joined = false;
                    save(s);
                }
                return Vec::new();
            }
            let changed = s.note(&self.pl.lyr_pick, sync::epoch_ms());
            let applied: Vec<_> = incoming.into_iter().flat_map(|p| s.merge(p)).collect();
            if changed || !applied.is_empty() {
                save(s);
            }
            if changed {
                sync::send_msg(Msg::LyrPicks { picks: s.picks.clone() });
            }
            applied
        });
        if !applied.is_empty() {
            for (k, v) in applied {
                self.pl.apply_lyr_pick(&k, v);
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picks(of: &[(&str, &str)]) -> HashMap<String, String> {
        of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn the_later_pick_wins_on_both_devices() {
        let (mut a, mut b) = (Stored { joined: true, ..Default::default() }, Stored { joined: true, ..Default::default() });
        a.note(&picks(&[("song", "LRCLIB")]), 1000);
        b.note(&picks(&[("song", "Kugou")]), 2000);
        let (pa, pb) = (a.picks.clone(), b.picks.clone());
        assert!(a.merge(pb).len() == 1 && b.merge(pa).is_empty());
        assert_eq!(a.picks, b.picks);
        assert_eq!(a.picks["song"].0, "Kugou");
    }

    #[test]
    fn picks_made_before_joining_give_way() {
        let (mut a, mut b) = (Stored::default(), Stored { joined: true, ..Default::default() });
        a.note(&picks(&[("song", "LRCLIB")]), 9000);
        b.note(&picks(&[("song", "Kugou")]), 2000);
        assert!(b.merge(a.picks.clone()).is_empty());
        assert_eq!(a.merge(b.picks.clone()), [("song".to_string(), "Kugou".to_string())]);
    }
}
