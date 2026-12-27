//! Settings shared between linked devices, over the same encrypted channel as history (`sync`). Each setting carries when
//! it was last changed and the later change wins, so edits to different settings on different devices are both kept.

use crate::app::App;
use crate::settings::Opts;
use crate::sync::{self, Msg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The `Opts` that follow the user, by the category each device can leave out, with its name and what it covers. What
/// belongs to one device stays out: its screen, window, sound output, storage, folders and notifications, and `logo`, whose
/// change restarts the Android app.
pub(crate) const CATEGORIES: [(&str, &str, &[&str]); 5] = [
    ("Appearance", "Theme, player style and visualizer", &[
        "tint", "mode", "colours", "accent", "pure_black", "stripes", "artist_banner", "viz_style", "viz_wave", "cover_style",
        "immersive_style", "sync_player_theme", "crop_videos",
    ]),
    ("Playback", "Transitions, volume, queue, equalizer presets and parties", &[
        "crossfade", "gapless", "endless", "normalize", "target_lufs", "seek_step", "vol_step", "progressive_seek", "restore_queue",
        "skip_on_error", "no_dupes", "add_top", "eq_presets", "remember_modes", "party_auto_sync", "party_fallback",
    ]),
    ("Lyrics", "Layout, following, tap to seek and romanization", &["romaji", "lyrics_best", "lyrics_center", "lyrics_follow", "lyrics_tap_seek"]),
    ("Browsing", "Sections, filters and what artist pages show", &[
        "hide_off", "home_layout", "hide_explicit", "hide_video", "show_bio", "show_subs", "show_monthly", "hide_recents",
        "hide_moods", "hide_top_picks", "hide_shorts", "music_only", "search_chips", "search_recents", "search_browse",
        "search_top_played", "auto_playlists",
    ]),
    ("Sleep timer", "Fade out, extending and the automatic schedule", &["sleep_fade", "sleep_extend", "sleep_auto", "sleep_at", "sleep_wk", "sleep_at_wk"]),
];

/// Whether `key` is shared by a device that leaves out the categories in `off`.
fn shared(key: &str, off: &[String]) -> bool {
    CATEGORIES.iter().any(|(name, _, keys)| keys.contains(&key) && !off.iter().any(|o| o == name))
}
/// The shared settings that decide what Home loads.
const HOME: &[&str] = &["home_layout", "hide_recents", "hide_moods", "hide_top_picks", "hide_shorts", "music_only"];
/// A change is sent once the settings have been still for this long, so a dragged slider is one change.
const SETTLE: Duration = Duration::from_secs(1);

/// Setting name to its value and when it was changed (epoch ms).
pub(crate) type Fields = BTreeMap<String, (Value, i64)>;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Shared {
    /// Taking part. While it is not, edits here are this device's own and are not stamped.
    joined: bool,
    fields: Fields,
    /// The categories this device leaves out.
    #[serde(skip)]
    off: Vec<String>,
}

struct St {
    shared: Shared,
    /// The settings as of the last look, and when to look at a change made since.
    seen: Option<Opts>,
    due: Option<Instant>,
}

static ST: Mutex<Option<St>> = Mutex::new(None);
static INCOMING: Mutex<Vec<Fields>> = Mutex::new(Vec::new());

fn with<R>(f: impl FnOnce(&mut St) -> R) -> R {
    f(ST.lock().unwrap().get_or_insert_with(|| St {
        shared: std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        seen: None,
        due: None,
    }))
}

fn path() -> std::path::PathBuf {
    crate::backend::data_dir().join("settings-sync.json")
}

fn save(s: &Shared) {
    if let Err(e) = std::fs::write(path(), serde_json::to_vec(s).unwrap_or_default()) {
        eprintln!("settings sync: can't save: {e}");
    }
}

/// This device's settings for the others, once it takes part.
pub(crate) fn message() -> Option<Msg> {
    with(|s| s.shared.joined.then(|| Msg::Settings { set: s.shared.fields.clone() }))
}

/// Settings from another device, for the UI thread to apply.
pub(crate) fn receive(set: Fields) {
    INCOMING.lock().unwrap().push(set);
    crate::tray::wake();
}

fn json(o: &Opts) -> Map<String, Value> {
    match serde_json::to_value(o) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

impl Shared {
    /// Stamps what differs from the last look; true if anything did. On joining, a setting still at its default gives way
    /// to any other, and a computer's beats a phone's.
    fn note(&mut self, cur: &Map<String, Value>, def: &Map<String, Value>, now: i64, phone: bool) -> bool {
        let mut changed = !self.joined;
        for &k in CATEGORIES.iter().flat_map(|c| c.2).filter(|k| shared(k, &self.off)) {
            let Some(v) = cur.get(k) else { continue };
            let old = self.fields.get(k);
            if old.is_some_and(|o| o.0 == *v) {
                continue;
            }
            let at = match old {
                Some(o) if self.joined => now.max(o.1 + 1),
                _ if def.get(k) == Some(v) => 0,
                _ if phone => 1,
                _ => 2,
            };
            self.fields.insert(k.into(), (v.clone(), at));
            changed = true;
        }
        self.joined = true;
        changed
    }

    /// Takes over the newer of `theirs`; returns the settings whose value changed. Two changes with the same time settle on
    /// the same one everywhere.
    fn merge(&mut self, theirs: Fields) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        for (k, (v, at)) in theirs {
            // A custom theme is a file on the device that made it.
            if at <= 0 || !shared(&k, &self.off) || (k == "colours" && v == "Custom") {
                continue;
            }
            let mine = self.fields.get(&k);
            if mine.is_some_and(|m| (at, v.to_string()) <= (m.1, m.0.to_string())) {
                continue;
            }
            if mine.is_none_or(|m| m.0 != v) {
                out.push((k.clone(), v.clone()));
            }
            self.fields.insert(k, (v, at));
        }
        out
    }
}

/// `o` with `set` applied; a value this version doesn't know is skipped.
fn patched(o: &Opts, set: &[(String, Value)]) -> Opts {
    let mut o = o.clone();
    for (k, v) in set {
        let mut m = json(&o);
        m.insert(k.clone(), v.clone());
        if let Ok(n) = serde_json::from_value(Value::Object(m)) {
            o = n;
        }
    }
    o
}

impl App {
    /// Call every frame: sends settings changed here and applies those changed on another device.
    pub(crate) fn settings_sync_tick(&mut self, ctx: &eframe::egui::Context) {
        let incoming = std::mem::take(&mut *INCOMING.lock().unwrap());
        let on = sync::linked() && sync::settings_on();
        let set = with(|s| {
            if !on {
                (s.seen, s.due) = (None, None);
                if s.shared.joined {
                    s.shared.joined = false;
                    save(&s.shared);
                }
                return Vec::new();
            }
            let now = Instant::now();
            let off = sync::settings_skipped();
            if s.shared.off != off {
                // Forgotten, so a category taken up again gives way to the others' as on joining.
                s.shared.off = off;
                s.shared.fields.retain(|k, _| shared(k, &s.shared.off));
                s.seen = None;
                save(&s.shared);
            }
            if s.seen.as_ref() != Some(&self.opts) {
                s.due = Some(if s.seen.is_none() { now } else { now + SETTLE });
                s.seen = Some(self.opts.clone());
                ctx.request_repaint_after(SETTLE);
            }
            // Changes made here are stamped before anything from elsewhere is compared with them.
            if s.due.is_some_and(|d| now >= d) || (!incoming.is_empty() && s.due.is_some()) {
                s.due = None;
                if s.shared.note(&json(&self.opts), &json(&Opts::default()), sync::epoch_ms(), crate::phone::is_phone()) {
                    save(&s.shared);
                    sync::send_msg(Msg::Settings { set: s.shared.fields.clone() });
                }
            }
            incoming.into_iter().flat_map(|f| s.shared.merge(f)).collect()
        });
        if set.is_empty() {
            return;
        }
        // As in `revert`: what the player's own toggles changed for this session stays.
        let session = (self.pl.endless, self.video_on, self.video_h);
        self.apply_opts(ctx, patched(&self.opts, &set));
        (self.pl.endless, self.video_on, self.video_h) = session;
        if set.iter().any(|(k, _)| HOME.contains(&k.as_str())) {
            self.data.home.reset();
        }
        with(|s| {
            // What was applied may be a corrected value; it is not a change made here.
            let cur = json(&self.opts);
            for (k, _) in &set {
                if let (Some(f), Some(v)) = (s.shared.fields.get_mut(k), cur.get(k)) {
                    f.0 = v.clone();
                }
            }
            s.seen = Some(self.opts.clone());
            save(&s.shared);
        });
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(f: impl FnOnce(&mut Opts)) -> Opts {
        let mut o = Opts::default();
        f(&mut o);
        o
    }

    fn device(o: &Opts, phone: bool) -> Shared {
        let mut s = Shared::default();
        s.note(&json(o), &json(&Opts::default()), 1000, phone);
        s
    }

    fn edit(s: &mut Shared, o: &Opts, at: i64) {
        assert!(s.note(&json(o), &json(&Opts::default()), at, false));
    }

    #[test]
    fn every_shared_setting_exists() {
        let m = json(&Opts::default());
        assert_eq!(CATEGORIES.iter().flat_map(|c| c.2).filter(|k| !m.contains_key(**k)).collect::<Vec<_>>(), Vec::<&&str>::new());
    }

    #[test]
    fn edits_on_two_devices_are_both_kept_and_the_later_one_wins() {
        let (mut a, mut b) = (device(&Opts::default(), false), device(&Opts::default(), true));
        edit(&mut a, &opts(|o| { o.mode = 1; o.seek_step = 10; }), 2000);
        edit(&mut b, &opts(|o| { o.romaji = true; o.seek_step = 15; }), 3000);
        let (fa, fb) = (a.fields.clone(), b.fields.clone());
        let (na, nb) = (patched(&opts(|o| { o.mode = 1; o.seek_step = 10; }), &a.merge(fb)), patched(&opts(|o| { o.romaji = true; o.seek_step = 15; }), &b.merge(fa)));
        assert!(na == nb && na == opts(|o| { o.mode = 1; o.romaji = true; o.seek_step = 15; }));
        assert_eq!(a.fields, b.fields);
    }

    #[test]
    fn joining_keeps_what_was_set_up_and_a_computer_beats_a_phone() {
        let (mut pc, mut phone) = (device(&opts(|o| { o.mode = 1; }), false), device(&opts(|o| { o.mode = 2; o.romaji = true; }), true));
        let (p, q) = (pc.fields.clone(), phone.fields.clone());
        assert_eq!(phone.merge(p), [("mode".to_string(), Value::from(1))]);
        assert_eq!(pc.merge(q), [("romaji".to_string(), Value::from(true))]);
    }

    #[test]
    fn edits_made_while_off_give_way_on_rejoining() {
        let (mut a, mut b) = (device(&Opts::default(), false), device(&Opts::default(), false));
        edit(&mut b, &opts(|o| { o.mode = 1; }), 2000);
        a.joined = false;
        edit(&mut a, &opts(|o| { o.mode = 2; }), 9000);
        assert!(b.merge(a.fields.clone()).is_empty());
        assert_eq!(a.merge(b.fields.clone()), [("mode".to_string(), Value::from(1))]);
    }

    #[test]
    fn a_category_left_out_is_neither_sent_nor_taken() {
        let mut a = Shared { off: vec!["Lyrics".into()], ..Default::default() };
        edit(&mut a, &opts(|o| { o.romaji = true; o.mode = 1; }), 2000);
        assert!(a.fields.contains_key("mode") && !a.fields.contains_key("romaji"));
        assert!(a.merge(Fields::from([("romaji".to_string(), (false.into(), 5000))])).is_empty());
    }

    #[test]
    fn device_settings_and_unknown_values_are_refused() {
        let mut s = device(&Opts::default(), false);
        let f = |k: &str, v: Value| Fields::from([(k.to_string(), (v, 5000))]);
        assert!(s.merge(f("output", "speaker".into())).is_empty());
        assert!(s.merge(f("colours", "Custom".into())).is_empty());
        assert!(patched(&Opts::default(), &[("mode".into(), "later version".into())]) == Opts::default());
    }
}
