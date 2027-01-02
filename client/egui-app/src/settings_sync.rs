//! Settings and pins shared between linked devices, over the same encrypted channel as history (`sync`). Each setting carries when
//! it was last changed and the later change wins, so edits to different settings on different devices are both kept.

use crate::app::App;
use crate::settings::{Daemon, Opts};
use crate::sync::{self, Msg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The settings that follow the user, by the category each device can leave out, with its name and what it covers. The
/// categories are named after the settings pages. Mostly fields of `Opts`; the rest is what `Look` adds, with one
/// `PIN` key per pinned item. What stays on each device is in the tests' `LOCAL`.
pub(crate) const CATEGORIES: [(&str, &str, &[&str]); 6] = [
    ("Appearance", "Theme, colours, song rows", &["tint", "viz_ambient", "mode", "colour", "music_colour", "wallpaper", "pure_black", "muted", "stripes"]),
    ("Player", "Artwork, fullscreen, visualizer", &[
        "viz_style", "viz_wave", "viz_logo", "cover_style", "immersive_style", "sync_player_theme", "crop_videos",
    ]),
    ("Playback", "Transitions, loudness, queue, sleep timer", &[
        "crossfade", "gapless", "endless", "normalize", "target_lufs", "seek_step", "vol_step", "progressive_seek", "restore_queue",
        "skip_on_error", "no_dupes", "add_top", "eq_presets", "remember_modes", "video", "sleep_fade", "sleep_extend", "sleep_auto",
        "sleep_at", "sleep_wk", "sleep_at_wk",
    ]),
    (LYRICS, "Layout, providers, picks for a song", &["romaji", "lyrics_best", "lyrics_center", "lyrics_follow", "lyrics_tap_seek", "lyrics_order", "lyrics_off"]),
    ("Library & browsing", "Pins, sorting, Home, language", &[
        "hide_off", "home_layout", "hide_explicit", "hide_video", "swap_videos", "show_bio", "show_subs", "show_monthly", "artist_banner", "hide_recents",
        "hide_moods", "hide_top_picks", "hide_shorts", "music_only", "search_chips", "search_recents", "search_browse",
        "search_top_played", "auto_playlists", "lib_sort", "content_language", "content_country", PIN,
    ]),
    ("Sharing & parties", "What Discord shows, how parties work", &[
        "discord_paused", "discord_party", "discord_join", "discord_type", "discord_status", "discord_link", "discord_link2",
        "party_auto_accept", "party_auto_sync", "party_fallback",
    ]),
];
/// Also covers the providers picked for single songs (`lyrics_sync`).
pub(crate) const LYRICS: &str = "Lyrics";
/// Before an item's id: whether its pin is flipped from how it comes. Each is a setting of its own, so linking keeps both
/// devices' pins.
const PIN: &str = "pin:";

/// The categories left out before they were named after the pages, as they are called now. What was off stays off, along with
/// what it is now part of.
pub(crate) fn renamed(off: &[String], lyrics: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for o in off {
        let now: &[&str] = match o.as_str() {
            "Appearance" => &["Appearance", "Player"],
            "Playback" => &["Playback", "Sharing & parties"],
            "Browsing" => &["Library & browsing"],
            "Sleep timer" => &["Playback"],
            LYRICS => &[LYRICS],
            _ => &[],
        };
        out.extend(now.iter().map(|n| n.to_string()));
    }
    if !lyrics {
        out.push(LYRICS.into());
    }
    out.sort();
    out.dedup();
    out
}

/// Whether `key` is shared by a device that leaves out the categories in `off`.
fn shared(key: &str, off: &[String]) -> bool {
    let key = if key.starts_with(PIN) { PIN } else { key };
    CATEGORIES.iter().any(|(name, _, keys)| keys.contains(&key) && !off.iter().any(|o| o == name))
}
/// The shared settings that decide what Home loads.
const HOME: &[&str] = &["content_language", "content_country", "home_layout", "hide_recents", "hide_moods", "hide_top_picks", "hide_shorts", "music_only"];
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
    seen: Option<Look>,
    due: Option<Instant>,
}

/// Everything shared from, as it is now.
#[derive(Clone)]
struct Look {
    opts: Opts,
    sort: crate::library::LibSort,
    pins: Vec<String>,
    engine: std::sync::Arc<Daemon>,
}

impl PartialEq for Look {
    fn eq(&self, o: &Look) -> bool {
        std::sync::Arc::ptr_eq(&self.engine, &o.engine) && self.sort == o.sort && self.pins == o.pins && self.opts == o.opts
    }
}

impl Look {
    fn json(&self) -> Map<String, Value> {
        let mut m = json(&self.opts);
        m.insert("lib_sort".into(), serde_json::to_value(self.sort).unwrap_or_default());
        m.extend(self.pins.iter().map(|id| (format!("{PIN}{id}"), true.into())));
        m.extend(self.engine.shared());
        m
    }
}

/// What a setting is worth before anyone touched it.
fn defaults(engine: &Daemon) -> Map<String, Value> {
    let mut m = json(&Opts::default());
    m.insert("lib_sort".into(), serde_json::to_value(crate::library::LibSort::Recents).unwrap_or_default());
    m.extend(engine.shared_defaults());
    m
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
        // A pin that is no longer flipped is not in `cur` at all.
        let unpinned: Vec<(String, Value)> = self.fields.keys().filter(|k| k.starts_with(PIN) && !cur.contains_key(*k)).map(|k| (k.clone(), false.into())).collect();
        for (k, v) in cur.iter().chain(unpinned.iter().map(|(k, v)| (k, v))).filter(|(k, _)| shared(k, &self.off)) {
            let old = self.fields.get(k);
            if old.is_some_and(|o| o.0 == *v) {
                continue;
            }
            let at = match old {
                Some(o) if self.joined => now.max(o.1 + 1),
                _ if def.get(k).unwrap_or(&Value::Bool(false)) == v => 0,
                _ if phone => 1,
                _ => 2,
            };
            self.fields.insert(k.clone(), (v.clone(), at));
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
            let mine = self.fields.get(&k);
            if at <= 0 || !shared(&k, &self.off) {
                continue;
            }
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
    fn look(&self, ctx: &eframe::egui::Context) -> Option<Look> {
        Some(Look { opts: self.opts.clone(), sort: self.lib_sort, pins: self.pin_flipped.clone(), engine: self.engine_settings(ctx)? })
    }

    /// Call every frame: sends settings changed here and applies those changed on another device.
    pub(crate) fn settings_sync_tick(&mut self, ctx: &eframe::egui::Context) {
        let on = sync::linked() && sync::settings_on();
        // Without the engine's settings nothing can be told apart from a change, so what came in waits for them.
        let look = on.then(|| self.look(ctx)).flatten();
        if on && look.is_none() {
            return;
        }
        let incoming = std::mem::take(&mut *INCOMING.lock().unwrap());
        let set = with(|s| {
            let Some(look) = &look else {
                (s.seen, s.due) = (None, None);
                if s.shared.joined {
                    s.shared.joined = false;
                    save(&s.shared);
                }
                return Vec::new();
            };
            let now = Instant::now();
            let off = sync::settings_skipped();
            if s.shared.off != off {
                // Forgotten, so a category taken up again gives way to the others' as on joining.
                s.shared.off = off;
                s.shared.fields.retain(|k, _| shared(k, &s.shared.off));
                s.seen = None;
                save(&s.shared);
            }
            if s.seen.as_ref() != Some(look) {
                s.due = Some(if s.seen.is_none() { now } else { now + SETTLE });
                s.seen = Some(look.clone());
                ctx.request_repaint_after(SETTLE);
            }
            // Changes made here are stamped before anything from elsewhere is compared with them.
            if s.due.is_some_and(|d| now >= d) || (!incoming.is_empty() && s.due.is_some()) {
                s.due = None;
                if s.shared.note(&look.json(), &defaults(&look.engine), sync::epoch_ms(), crate::phone::is_phone()) {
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
        for (k, v) in &set {
            if let Some(id) = k.strip_prefix(PIN) {
                self.pin_flipped.retain(|p| p != id);
                if v == true {
                    self.pin_flipped.push(id.into());
                }
            } else if let ("lib_sort", Ok(sort)) = (k.as_str(), serde_json::from_value(v.clone())) {
                self.lib_sort = sort;
            }
        }
        self.apply_engine_settings(ctx, &set);
        let Some(look) = self.look(ctx) else { return };
        if set.iter().any(|(k, _)| HOME.contains(&k.as_str())) {
            self.data.home.reset();
        }
        with(|s| {
            // What was applied may be a corrected value; it is not a change made here.
            let cur = look.json();
            for (k, _) in &set {
                if let (Some(f), Some(v)) = (s.shared.fields.get_mut(k), cur.get(k)) {
                    f.0 = v.clone();
                }
            }
            s.seen = Some(look);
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

    /// What belongs to one device: its theme file, screen, window, sound output, storage, folders, sources and notifications; `logo`,
    /// whose change restarts the Android app; and `keep_search`, which clears the recent searches when it goes off.
    const LOCAL: &[&str] = &[
        "compact", "spotify_direct", "spotify_connect", "video_h", "pip", "discord", "notify_requests", "notify_people", "notify_ended",
        "notify_background", "notify_events", "cache_mb", "cache_audio", "local_dirs", "local_seeded", "shuffle_local", "independent_volume", "font",
        "lyrics_size", "reduce_motion", "custom_titlebar", "close_tray", "start_minimized", "autostart", "keep_search", "ui_scale",
        "opacity", "scroll_speed", "eq", "eq_tone", "eq_mode", "sleep_log", "sleep_told", "image_cache", "auto_update", "output",
        "logo", "viz_fps", "immersive_window", "liquid_glass", "glass_tint", "glass_blur", "glass_bend", "player_glass_buttons", "often", "theme_file",
    ];

    /// Fails for a new setting until it is put in a category or in `LOCAL`.
    #[test]
    fn every_setting_is_either_shared_or_local() {
        let engine = Daemon::default();
        let mut all: Vec<String> = defaults(&engine).keys().cloned().chain([PIN.to_string()]).collect();
        let mut listed: Vec<String> = CATEGORIES.iter().flat_map(|c| c.2).chain(LOCAL).map(|k| k.to_string()).collect();
        all.sort();
        listed.sort();
        assert_eq!(all, listed);
    }

    #[test]
    fn linking_keeps_both_devices_pins_and_unpinning_reaches_the_other() {
        let (mut a, mut b) = (Shared::default(), Shared::default());
        let pins = |ids: &[&str]| ids.iter().map(|i| (format!("{PIN}{i}"), true.into())).collect::<Map<String, Value>>();
        a.note(&pins(&["x"]), &Map::new(), 1000, false);
        b.note(&pins(&["y"]), &Map::new(), 1000, true);
        assert_eq!(a.merge(b.fields.clone()), [("pin:y".to_string(), Value::from(true))]);
        assert_eq!(b.merge(a.fields.clone()), [("pin:x".to_string(), Value::from(true))]);
        assert!(a.note(&pins(&["x"]), &Map::new(), 2000, false));
        assert_eq!(b.merge(a.fields.clone()), [("pin:y".to_string(), Value::from(false))]);
    }

    #[test]
    fn what_was_left_out_stays_out_under_the_new_names() {
        assert_eq!(renamed(&["Sleep timer".into(), "Browsing".into()], true), ["Library & browsing", "Playback"]);
        assert_eq!(renamed(&["Appearance".into()], false), ["Appearance", "Lyrics", "Player"]);
        assert!(renamed(&[], true).is_empty());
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
        assert!(s.merge(f("theme_file", true.into())).is_empty());
        assert!(patched(&Opts::default(), &[("mode".into(), "later version".into())]) == Opts::default());
    }
}
