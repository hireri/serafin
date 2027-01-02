//! Settings: the pages, as titled sections of rows and blocks (cards). `settings_window.rs` shows them on a computer, `phone/settings.rs` on a phone.

#[cfg(target_os = "ios")]
use crate::rfd;
use crate::menu::Item;
use crate::gfx::Calm;
use crate::tip::Tip;
use crate::app::{App, VIDEO_HEIGHTS};
use crate::data::State;
use crate::gfx::*;
use crate::theme::PRESETS;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, ScrollArea, Sense};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

/// Where the app's colours came from before that was `music_colour`, `wallpaper` and `theme_file`; only read.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
pub enum Colours {
    Accent,
    Artwork,
    Custom,
    System,
}

/// The wallpaper's accent tones for [`crate::theme::Theme::material`], where the platform has them.
pub(crate) fn system_colours() -> Option<[egui::Color32; 7]> {
    #[cfg(target_os = "android")]
    return crate::android::material_colours();
    #[cfg(not(target_os = "android"))]
    None
}

/// What Android's folder picker answered, for the page to take up.
#[cfg(target_os = "android")]
static PICKED_DIR: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Preferences edited on this page; saved with the rest of the UI prefs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opts {
    /// 34px track rows instead of 44px.
    pub compact: bool,
    /// Library items from a source that is off or unreachable are hidden instead of greyed out.
    pub hide_off: bool,
    /// Home: 0 shelves mixed from every source, 1 one section per source.
    pub home_layout: u8,
    /// Album and artist headers wash with the cover's colour instead of a flat tone.
    pub tint: bool,
    /// 0 follow the system, 1 light, 2 dark.
    pub mode: u8,
    /// The app colour, an index into `PRESETS`.
    pub colour: u8,
    /// The app takes the playing cover's colour.
    pub music_colour: bool,
    /// Android 12+: the wallpaper's Material You colours stand in for `colour`.
    pub wallpaper: bool,
    /// Every colour comes from `theme.toml`.
    pub theme_file: bool,
    /// What the four above replaced, oldest last; only read, so `sanitize` can carry an old file over.
    #[serde(skip_serializing)]
    colours: Option<Colours>,
    #[serde(skip_serializing)]
    accent: Option<u8>,
    #[serde(skip_serializing)]
    custom: bool,
    #[serde(skip_serializing)]
    auto_theme: bool,
    /// Spotify songs stream from Spotify instead of playing their YouTube Music match.
    pub spotify_direct: bool,
    /// Spotify apps can see and control this player.
    pub spotify_connect: bool,
    /// Whole seconds, 0..=12; 0 is off.
    pub crossfade: u8,
    pub gapless: bool,
    /// Defaults the player starts each session with (its own toggles change them for the session only).
    pub endless: bool,
    pub video: bool,
    /// One of `VIDEO_HEIGHTS`.
    pub video_h: u32,
    /// Leaving the app with a video open keeps it in a small window (Android).
    pub pip: bool,
    /// Show the current song as Discord Rich Presence.
    pub discord: bool,
    /// Keep the presence up (marked paused, no timer) while playback is paused.
    pub discord_paused: bool,
    /// In a party: show the listener count and elapsed time instead of a progress bar.
    pub discord_party: bool,
    /// As host of a party with room left: let Discord friends join from your profile or an invite in chat.
    pub discord_join: bool,
    /// 0 listening, 1 playing (a playing card shows the party size natively).
    pub discord_type: u8,
    /// What the members list shows: 0 track, 1 artist, 2 album, 3 Serafin.
    pub discord_status: u8,
    /// The two Discord buttons, each one of `discord::KINDS`.
    pub discord_link: u8,
    pub discord_link2: u8,
    /// Host: let people in without asking.
    pub party_auto_accept: bool,
    /// Pull our player back to the party whenever it drifts; off leaves that to the Sync button.
    pub party_auto_sync: bool,
    pub party_fallback: bool,
    /// Party notifications: join requests and answers to yours; people joining and leaving; being removed or the party ending.
    pub notify_requests: bool,
    pub notify_people: bool,
    pub notify_ended: bool,
    /// Only notify while the window is not in the foreground.
    pub notify_background: bool,
    /// A quiet notification when Wrapped is there.
    pub notify_events: bool,
    /// What the whole disk cache may take, in MB (one of `CACHE`).
    pub cache_mb: u16,
    /// Keep played audio in it.
    pub cache_audio: bool,
    /// Folders Local Music reads.
    pub local_dirs: Vec<String>,
    /// The system's Music folder has been added once; removing it sticks.
    pub local_seeded: bool,
    /// "Shuffle your library" also draws from the local music folders.
    pub shuffle_local: bool,
    /// Hide explicit songs / music-video versions from lists and search (daemon flags, filtered on arrival).
    pub hide_explicit: bool,
    pub hide_video: bool,
    /// "Video songs" set to Auto; `hide_video` is Never.
    pub swap_videos: bool,
    /// Artist page parts.
    pub show_bio: bool,
    pub show_subs: bool,
    pub show_monthly: bool,
    /// Every other song row sits on a faint band (desktop).
    pub stripes: bool,
    /// The artist's wide picture behind the page header.
    pub artist_banner: bool,
    /// Dark mode only: pure black window and sidebar.
    pub pure_black: bool,
    /// Grey surfaces and text, colour only in the accents.
    pub muted: bool,
    /// Scale each track toward the loudness target using the loudness YouTube reports.
    pub normalize: bool,
    /// Android: the expanded player's volume slider controls app volume instead of device media volume.
    pub independent_volume: bool,
    /// Installed font family used for the UI ahead of Allo; empty keeps Allo.
    pub font: String,
    /// Show a romaji line under Japanese lyrics.
    pub romaji: bool,
    /// Ask every lyrics provider and open the richest (word timing over line timing over plain text).
    pub lyrics_best: bool,
    /// Lyrics text size in percent, one of `LYR_SIZES`.
    pub lyrics_size: u8,
    /// Lyrics are centered instead of left-aligned.
    pub lyrics_center: bool,
    /// Synced lyrics follow the playing line; off leaves scrolling to the wheel.
    pub lyrics_follow: bool,
    /// Clicking a synced line seeks to it.
    pub lyrics_tap_seek: bool,
    /// Skips blur and fades on the cover and lyrics, for weak GPUs or less movement.
    pub reduce_motion: bool,
    /// Serafin draws its own window title bar and controls instead of the system's.
    pub custom_titlebar: bool,
    /// Closing the window hides it to the tray (when there is one) instead of quitting.
    pub close_tray: bool,
    /// Start hidden in the tray (only when there is one).
    pub start_minimized: bool,
    /// Launch on login (Linux XDG autostart).
    pub autostart: bool,
    /// Seconds an arrow key seeks, and percent Ctrl+arrow changes the volume.
    pub seek_step: u8,
    pub vol_step: u8,
    /// Adding a song that is already queued does nothing.
    pub no_dupes: bool,
    /// "Add to playlist" puts songs at the start of the playlist instead of the end.
    pub add_top: bool,
    /// Keep recent searches for the command palette.
    pub keep_search: bool,
    /// Interface scale in percent, one of `SCALES`.
    pub ui_scale: u8,
    /// Window opacity in percent; below 100 the window is see-through (needs a compositor).
    pub opacity: u8,
    /// Points one mouse-wheel notch scrolls, one of `SCROLL`.
    pub scroll_speed: u8,
    /// Loudness target in LUFS, one of `LOUD`.
    pub target_lufs: i8,
    /// Equalizer, effects and the user's saved band presets; edited in the titlebar popup.
    pub eq: crate::eq::Eq,
    /// The simple equalizer's pad, and which of the two plays (`Opts::eq_simple`; None until chosen).
    pub eq_tone: crate::eq::Tone,
    pub eq_mode: Option<bool>,
    pub eq_presets: Vec<(String, [f32; crate::eq::BANDS])>,
    /// Restore shuffle and repeat on the next start.
    pub remember_modes: bool,
    /// Sleep timer lowers the volume over its last 30 seconds.
    pub sleep_fade: bool,
    /// Each tap, key or media command adds a little time to a running sleep timer.
    pub sleep_extend: bool,
    /// Start a sleep timer by itself when music plays near bedtime.
    pub sleep_auto: bool,
    /// Bedtime in minutes after midnight, for weekday nights, and for Friday and Saturday nights when `sleep_wk`.
    pub sleep_at: u16,
    pub sleep_wk: bool,
    pub sleep_at_wk: u16,
    /// Nights the user overran bedtime: (day number, weekend night, minutes past bedtime).
    pub sleep_log: Vec<(i32, bool, i16)>,
    /// Newest `sleep_log` night a bedtime suggestion was announced for.
    pub sleep_told: i32,
    /// Held arrow-key seeks grow by 5 s each press.
    pub progressive_seek: bool,
    /// Covers kept in memory (one of `IMAGE_CACHE`).
    pub image_cache: u16,
    /// Home shelves hidden, and music videos / podcasts dropped from it.
    pub hide_recents: bool,
    pub hide_moods: bool,
    pub hide_top_picks: bool,
    pub hide_shorts: bool,
    pub music_only: bool,
    /// Parts of the phone's search page while the box is empty.
    pub search_chips: bool,
    pub search_recents: bool,
    pub search_browse: bool,
    pub search_top_played: bool,
    /// Sidebar shortcuts to Liked songs, Downloads and History & stats.
    pub auto_playlists: bool,
    /// Look for a newer release once at startup.
    pub auto_update: bool,
    /// Bring the last queue back (paused) on the next start.
    pub restore_queue: bool,
    /// Skip a song that fails to play.
    pub skip_on_error: bool,
    /// Output device name; empty is the system default.
    pub output: String,
    /// Style of the player's visualizer view: index into `crate::viz::STYLES` (0 = off).
    pub viz_style: u8,
    /// The app logo pulses with the bass.
    pub viz_logo: bool,
    /// The logo in the app and the app icon, numbered as in `logo3d::NAMES`. Metal (1) is a 3D model you can drag to turn.
    pub logo: u8,
    /// Blurred album art glows behind the album-page cover, breathing with the bass.
    pub viz_ambient: bool,
    /// The progress bar is a waveform of the track.
    pub viz_wave: bool,
    /// Frame rate cap of the visualizers.
    pub viz_fps: u8,
    /// Player art: 0 auto (covers fill the card, videos float 16:9), 1 all framed (covers float in their own square like a
    /// video and shrink while paused), 2 all cropped (videos are cropped to a square cover).
    pub cover_style: u8,
    /// Fullscreen player layout: 0 Apple Music, 1 YouTube Music.
    pub immersive_style: u8,
    /// Fullscreen player fills the app window instead of switching the system window to fullscreen.
    pub immersive_window: bool,
    /// The sidebar player follows the app's light or dark mode instead of the cover's brightness.
    pub sync_player_theme: bool,
    /// Videos' thumbnails are cropped square everywhere but the player, instead of shown 16:9.
    pub crop_videos: bool,
    /// Phone: refracting liquid-glass bars, sheets, and droplet controls instead of plain frost.
    pub liquid_glass: bool,
    /// Android's glass sliders, 0..=12 with 6 as designed. iOS follows the system instead.
    pub glass_tint: u8,
    pub glass_blur: u8,
    pub glass_bend: u8,
    /// Phone: wrap skip, play/pause, and mode controls in circular liquid-glass buttons.
    pub player_glass_buttons: bool,
    /// How often each of `OFTEN` is changed, decaying; this device's own.
    pub often: std::collections::BTreeMap<String, f32>,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { compact: false, hide_off: false, home_layout: 0, tint: true, mode: 0, colour: 0, music_colour: true, wallpaper: false, theme_file: false, colours: None, accent: None, custom: false, auto_theme: true, spotify_direct: false, spotify_connect: false, crossfade: 0, gapless: true, endless: true, video: true, video_h: VIDEO_HEIGHTS[0], pip: true, discord: true, discord_paused: false, discord_party: true, discord_join: false, discord_type: 0, discord_status: 0, discord_link: 0, discord_link2: 0, party_auto_accept: false, party_auto_sync: true, party_fallback: true, notify_requests: true, notify_people: true, notify_ended: true, notify_background: true, notify_events: true, cache_mb: 512, cache_audio: true, local_dirs: Vec::new(), local_seeded: false, shuffle_local: false, hide_explicit: false, hide_video: false, swap_videos: false, show_bio: true, show_subs: true, show_monthly: true, artist_banner: true, stripes: true, pure_black: false, muted: false, normalize: true, independent_volume: false, font: String::new(), romaji: false, lyrics_best: true, lyrics_size: 100, lyrics_center: false, lyrics_follow: true, lyrics_tap_seek: true, reduce_motion: false, close_tray: true, start_minimized: false, autostart: false, seek_step: 5, vol_step: 5, no_dupes: true, add_top: false, keep_search: true, ui_scale: 100, opacity: 100, scroll_speed: 100, target_lufs: -14, eq: Default::default(), eq_tone: Default::default(), eq_mode: None, eq_presets: Vec::new(), remember_modes: true, sleep_fade: false, sleep_extend: true, sleep_auto: false, sleep_at: 23 * 60, sleep_wk: false, sleep_at_wk: 24 * 60 - 30, sleep_log: Vec::new(), sleep_told: 0, progressive_seek: false, image_cache: 96, hide_recents: false, hide_moods: false, hide_top_picks: false, hide_shorts: false, music_only: false, search_chips: true, search_recents: true, search_browse: true, search_top_played: true, auto_playlists: true, auto_update: true, restore_queue: true, skip_on_error: true, output: String::new(), viz_style: 1, viz_logo: true, logo: 1, viz_ambient: false, viz_wave: false, viz_fps: 60, cover_style: 0, immersive_style: 0, immersive_window: false, sync_player_theme: false, crop_videos: false, liquid_glass: cfg!(any(target_os = "android", target_os = "ios")), glass_tint: 6, glass_blur: 6, glass_bend: 6, player_glass_buttons: false, custom_titlebar: true, often: Default::default() }
    }
}

/// The daemon's `GET /settings` (and the reply of `PUT /settings`); the lists are read-only.
#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Daemon {
    audio_quality: String,
    content_language: String,
    content_country: String,
    proxy: Proxy,
    report_history: bool,
    combine_likes: bool,
    lyrics: LyricsCfg,
    languages: Vec<Named>,
    countries: Vec<Named>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
struct Proxy {
    enabled: bool,
    r#type: String,
    url: String,
    username: String,
    password: String,
}

impl Daemon {
    /// The engine's settings linked devices share, by their name there (`settings_sync`).
    pub(crate) fn shared(&self) -> [(String, serde_json::Value); 4] {
        // In the engine's own order, so that the same ones off always read the same.
        let off: Vec<&String> = self.lyrics.providers.iter().filter(|n| self.lyrics.enabled.get(*n) == Some(&false)).collect();
        [("content_language".into(), json!(self.content_language)), ("content_country".into(), json!(self.content_country)), ("lyrics_order".into(), json!(self.lyrics.order)), ("lyrics_off".into(), json!(off))]
    }

    pub(crate) fn shared_defaults(&self) -> [(String, serde_json::Value); 4] {
        [("content_language".into(), json!(SYSTEM)), ("content_country".into(), json!(SYSTEM)), ("lyrics_order".into(), json!(self.lyrics.providers)), ("lyrics_off".into(), json!([]))]
    }

    /// The proxy as a URL ureq takes (`None` when it is off). The player request already goes through it, and
    /// googlevideo serves a signed stream URL only to the address that asked for it, so audio has to leave through
    /// the same one. The daemon stores `host:port`; `socks` support needs ureq's `socks-proxy` feature.
    pub fn proxy_url(&self) -> Option<String> {
        let p = &self.proxy;
        if !p.enabled || p.url.is_empty() {
            return None;
        }
        let scheme = if p.r#type.eq_ignore_ascii_case("socks") { "socks5" } else { "http" };
        let auth = if p.username.is_empty() && p.password.is_empty() {
            String::new()
        } else {
            // Not percent-encoded: ureq sends these exactly as written.
            format!("{}:{}@", p.username, p.password)
        };
        Some(format!("{scheme}://{auth}{}", p.url))
    }
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
struct LyricsCfg {
    /// In the order they come in.
    providers: Vec<String>,
    enabled: HashMap<String, bool>,
    order: Vec<String>,
}

#[derive(Deserialize, Clone, Default)]
struct Named {
    code: String,
    name: String,
}

/// Which list the Library tab has open.
#[derive(Clone, Copy, PartialEq)]
pub enum Pick {
    Language,
    Country,
}

const SYSTEM: &str = "SYSTEM_DEFAULT";
/// The settings pages. The first group of names is the list itself (`Tab::ROOT`), the rest open from a row on one of those.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Tab {
    /// Profile and sharing; what the window opens on.
    #[default]
    Me,
    Sound,
    Look,
    Playback,
    Lyrics,
    Library,
    Accounts,
    Devices,
    Party,
    Storage,
    General,
    About,
    Discord,
    LastFm,
    ListenBrainz,
    Player,
    Visualizer,
    Lists,
    /// The look of liquid glass, where there is a say in it: iOS has its own.
    Glass,
    Sleep,
    Search,
    Artist,
    /// The source in `sources.open`.
    Source,
    AddSource,
    SyncWhat,
    Keys,
    Import,
}

impl Tab {
    /// The list, most to least often changed.
    pub const ROOT: [&'static [Tab]; 5] = [&[Tab::Me], &[Tab::Sound, Tab::Look, Tab::Playback, Tab::Lyrics, Tab::Library], &[Tab::Accounts, Tab::Devices, Tab::Party], &[Tab::Storage, Tab::General], &[Tab::About]];
    /// The window's list: it has room for two more pages, so that none of its settings are a page further in.
    pub const SIDE: [&'static [Tab]; 5] = [
        &[Tab::Me], &[Tab::Sound, Tab::Look, Tab::Player, Tab::Playback, Tab::Lyrics, Tab::Library], &[Tab::Accounts, Tab::Discord, Tab::Devices, Tab::Party], &[Tab::Storage, Tab::General], &[Tab::About],
    ];
    /// Every page a search looks through.
    pub const ALL: [Tab; 23] = [
        Tab::Me, Tab::Discord, Tab::LastFm, Tab::ListenBrainz, Tab::Sound, Tab::Look, Tab::Player, Tab::Visualizer, Tab::Lists, Tab::Glass, Tab::Playback, Tab::Sleep, Tab::Lyrics, Tab::Library, Tab::Search,
        Tab::Artist, Tab::Accounts, Tab::Devices, Tab::SyncWhat, Tab::Party, Tab::Storage, Tab::General, Tab::About,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Tab::Me => "Profile",
            Tab::Sound => "Sound",
            Tab::Look => "Appearance",
            Tab::Playback => "Playback",
            Tab::Lyrics => "Lyrics",
            Tab::Library => "Library & browsing",
            Tab::Accounts => "Accounts & sources",
            Tab::Devices => "Your devices",
            Tab::Party => "Listening party",
            Tab::Storage => "Storage",
            Tab::General => "General",
            Tab::About => "About",
            Tab::Discord if !phone() => "Sharing",
            Tab::Discord => "Discord",
            Tab::LastFm => "Last.fm",
            Tab::ListenBrainz => "ListenBrainz",
            Tab::Player => "Player",
            Tab::Visualizer => "Visualizer",
            Tab::Lists => "Lists & motion",
            Tab::Glass => "Glass look",
            Tab::Sleep => "Sleep timer",
            Tab::Search => "Search page",
            Tab::Artist => "Artist page",
            Tab::Source => "Source",
            Tab::AddSource => "Add a server",
            Tab::SyncWhat => "Synced settings",
            Tab::Keys => "Keyboard shortcuts",
            Tab::Import => "Import playlists",
        }
    }
    /// What is inside, under the title in the phone's list.
    pub fn hint(self) -> &'static str {
        match self {
            Tab::Me => "Profile and sharing",
            Tab::Sound => "Equalizer, output, quality",
            Tab::Look => "Theme, liquid glass, player",
            Tab::Playback => "Sleep timer, queue, transitions",
            Tab::Lyrics => "Size, romaji, providers",
            Tab::Library => "Home, search, artists",
            Tab::Accounts => "Your music sources",
            Tab::Devices => "Sync and playback",
            Tab::Party => "Joining, notifications",
            Tab::Storage => "Space used, local music",
            Tab::General => "Language, backup",
            Tab::About => "Version, updates, what's new",
            _ => "",
        }
    }
    /// Icon and colour in the list.
    pub fn badge(self) -> (&'static str, Color32) {
        let c = Color32::from_rgb;
        match self {
            Tab::Sound => (icon!("b-sliders"), c(0xf2, 0xc1, 0x4e)),
            Tab::Look => (icon!("b-look"), c(0x8b, 0x7b, 0xff)),
            Tab::Player => (icon!("b-song"), c(0xff, 0x8a, 0x65)),
            Tab::Discord => (icon!("b-group"), c(0x8b, 0x7b, 0xff)),
            Tab::Playback => (icon!("b-play"), c(0x5f, 0xd3, 0x8a)),
            Tab::Lyrics => (icon!("b-lyr"), c(0xff, 0x6f, 0xae)),
            Tab::Library => (icon!("b-lib"), c(0x48, 0xc7, 0xd6)),
            Tab::Accounts => (icon!("b-user"), c(0x5a, 0xa9, 0xff)),
            Tab::Devices => (icon!("b-phone"), c(0x48, 0xc7, 0xd6)),
            Tab::Party => (icon!("b-party"), c(0xff, 0x6f, 0xae)),
            Tab::Storage => (icon!("b-dir"), c(0xb9, 0xa6, 0x9c)),
            Tab::General => (icon!("b-gear"), c(0xc4, 0xa2, 0x7f)),
            _ => (icon!("b-info"), c(0xb9, 0xa6, 0x9c)),
        }
    }
    /// The page of the window that shows this one's settings.
    pub fn page(self) -> Tab {
        match self {
            Tab::LastFm | Tab::ListenBrainz => Tab::Discord,
            Tab::Visualizer => Tab::Player,
            Tab::Discord | Tab::Player => self,
            _ => self.parent().unwrap_or(self),
        }
    }
    /// The page whose row opens this one; none for the list's own.
    pub fn parent(self) -> Option<Tab> {
        Some(match self {
            Tab::Discord | Tab::LastFm | Tab::ListenBrainz => Tab::Me,
            Tab::Player | Tab::Visualizer | Tab::Lists | Tab::Glass => Tab::Look,
            Tab::Sleep => Tab::Playback,
            Tab::Search | Tab::Artist => Tab::Library,
            Tab::Source | Tab::AddSource | Tab::Import => Tab::Accounts,
            Tab::SyncWhat => Tab::Devices,
            Tab::Keys => Tab::General,
            _ => return None,
        })
    }
}

const BADGE_INK: Color32 = Color32::from_rgb(0x1c, 0x10, 0x0a);

/// A page's icon, `d` across: on a coloured circle, or with glass as iOS and macOS have it, on a rounded square that is dark in
/// the dark, with the colour in the icon.
/// A rounded square running from `top` to `bottom`, with a hairline of light that is strongest along its upper edge.
fn tile(p: &egui::Painter, r: Rect, radius: f32, top: Color32, bottom: Color32, light: f32) {
    use egui::epaint::{tessellator::path::rounded_rectangle, PathShape, PathStroke, Vertex, WHITE_UV};
    let outline = |by: f32| {
        let mut pts = vec![];
        rounded_rectangle(&mut pts, egui::epaint::RoundedRect::new(r.shrink(by), radius - by));
        pts
    };
    let (pts, body) = (outline(0.), outline(0.6));
    let y = move |q: egui::Pos2| ((q.y - r.min.y) / r.height()).clamp(0., 1.);
    let mut m = egui::Mesh::default();
    m.vertices.extend(body.iter().map(|&q| Vertex { pos: q, uv: WHITE_UV, color: top.lerp_to_gamma(bottom, y(q)) }));
    m.indices.extend((2..body.len() as u32).flat_map(|i| [0, i - 1, i]));
    p.add(m);
    // Opaque and smooth, unlike the mesh's edge, which stays under it.
    let rim = PathStroke::new_uv(1., move |_, q| {
        let k = y(q);
        top.lerp_to_gamma(bottom, k).lerp_to_gamma(Color32::WHITE, light * ((1. - 3. * k).max(0.) + 0.35 * (3. * k - 2.).max(0.)))
    });
    p.add(PathShape { points: pts, closed: true, fill: Color32::TRANSPARENT, stroke: rim.inside() });
}

pub(crate) fn badge(ui: &egui::Ui, t: &crate::theme::Theme, c: egui::Pos2, d: f32, (ic, col): (&'static str, Color32)) {
    if !crate::glass::liquid_on() {
        ui.painter().circle_filled(c, d / 2., col);
        return icon(ui, ic, c, d * 0.55, BADGE_INK);
    }
    let r = Rect::from_center_size(c, vec2(d, d));
    let shade = |k: f32| if t.dark { t.s0.lerp_to_gamma(Color32::WHITE, k) } else { col.lerp_to_gamma(Color32::WHITE, k * 2.5) };
    tile(ui.painter(), r, d * 0.28, shade(0.1), shade(0.02), if t.dark { 0.2 } else { 0.5 });
    icon(ui, ic, c, d * 0.6, if t.dark { col } else { BADGE_INK });
}

pub const SCALES: [u8; 6] = [80, 90, 100, 110, 125, 150];
pub const OPACITIES: [u8; 6] = [100, 95, 90, 80, 70, 60];
const SCROLL: [u8; 3] = [60, 100, 150];
const LYR_SIZES: [u8; 3] = [85, 100, 125];

/// Mirrors the bindings in `App::keys` (plus the palette); each key is its own chip.
const SHORTCUTS: &[(&str, &[&str])] = &[
    ("Play / pause", &["Space"]),
    ("Undo", &["Ctrl", "Z"]),
    ("Redo", &["Ctrl", "Shift", "Z"]),
    ("Next track", &["Ctrl", "→"]),
    ("Previous track", &["Ctrl", "←"]),
    ("Seek forward", &["→"]),
    ("Seek back", &["←"]),
    ("Volume up", &["Ctrl", "↑"]),
    ("Volume down", &["Ctrl", "↓"]),
    ("Shuffle", &["Ctrl", "S"]),
    ("Repeat", &["Ctrl", "R"]),
    ("Like song", &["Ctrl", "L"]),
    ("Player: artwork", &["Ctrl", "1"]),
    ("Player: lyrics", &["Ctrl", "2"]),
    ("Player: queue", &["Ctrl", "3"]),
    ("Collapse library", &["Ctrl", "B"]),
    ("Search in playlist", &["Ctrl", "F"]),
    ("Show / hide player", &["Ctrl", "P"]),
    ("Fullscreen player", &["F"]),
    ("Back", &["Alt", "←"]),
    ("Forward", &["Alt", "→"]),
    ("Command palette", &["Ctrl", "K"]),
    ("Performance overlay", &["Ctrl", "Shift", "D"]),
    ("Quit", &["Ctrl", "Q"]),
];

/// One row of `App::ranked`.
struct Rank<'a> {
    id: &'a str,
    title: &'a str,
    desc: String,
    /// Logo and its tint.
    icon: Option<(&'static str, egui::Color32)>,
    on: bool,
    /// Always on: no switch.
    fixed: bool,
}

/// What happened in `App::ranked` this frame; indices are into its items.
#[derive(Default)]
struct Ranked {
    clicked: Option<usize>,
    toggled: Option<(usize, bool)>,
    moved: Option<(usize, usize)>,
    dragging: bool,
}

/// Symbolic and brand-colour logo of a source type; Navidrome has no mark of its own.
pub(crate) fn source_icons(ty: &str) -> (&'static str, Option<&'static str>) {
    match ty {
        "youtube" => (icon!("src-youtube"), Some(icon!("src-youtube-color"))),
        "jellyfin" => (icon!("src-jellyfin"), Some(icon!("src-jellyfin-color"))),
        "navidrome" => (icon!("src-navidrome"), Some(icon!("src-navidrome-color"))),
        "soundcloud" => (icon!("src-soundcloud"), Some(icon!("src-soundcloud-color"))),
        "bandcamp" => (icon!("src-bandcamp"), Some(icon!("src-bandcamp-color"))),
        "spotify" => (icon!("mspot"), Some(icon!("src-spotify-color"))),
        _ => (icon!("src-generic"), None),
    }
}

/// Candidates for the overview's "Often changed"; the first `OFTEN_DEFAULT` are what it shows before anything is changed.
const OFTEN: [&str; 10] = ["sleep", "quality", "theme", "crossfade", "eq", "glass", "lyrics-size", "romaji", "video", "normalize"];
const OFTEN_DEFAULT: usize = 3;

fn often_bump(scores: &mut std::collections::BTreeMap<String, f32>, id: &str) {
    scores.values_mut().for_each(|v| *v *= 0.95);
    *scores.entry(id.into()).or_default() += 1.;
}

/// The most changed, at most four, made up to the default ones' number with those.
fn often_pick(scores: &std::collections::BTreeMap<String, f32>) -> Vec<&'static str> {
    let score = |id: &str| scores.get(id).copied().unwrap_or(0.);
    let mut out: Vec<_> = OFTEN.into_iter().filter(|id| score(id) > 0.).collect();
    out.sort_by(|a, b| score(b).total_cmp(&score(a)));
    out.truncate(4);
    for id in &OFTEN[..OFTEN_DEFAULT] {
        if out.len() < OFTEN_DEFAULT && !out.contains(id) {
            out.push(id);
        }
    }
    out
}

const ROW_H: f32 = 60.;

/// Room kept free left of a row's text for its control.
const CONTROL_W: f32 = 236.;

/// The app icons, decoded once.
fn app_icon_texture(ctx: &egui::Context, n: u8) -> egui::TextureHandle {
    let id = egui::Id::NULL.with(("settings-app-icon", n));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let img = image::load_from_memory(crate::logo3d::app_icon(n)).expect("bundled app icon").into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let tex = ctx.load_texture(format!("settings-app-icon-{n}"), egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

const ICON_TILE_H: f32 = 108.;
const ICON_GAP: f32 = 10.;

fn icon_grid_h() -> f32 {
    let rows = crate::logo3d::NAMES.len().div_ceil(3) as f32;
    rows * (ICON_TILE_H + ICON_GAP) - ICON_GAP
}

/// Every app icon, three to a row; the one clicked.
fn icon_grid(ui: &egui::Ui, t: &crate::theme::Theme, area: Rect, sel: usize) -> Option<usize> {
    let w = (area.width() - 2. * ICON_GAP) / 3.;
    let mut out = None;
    for (i, name) in crate::logo3d::NAMES.iter().enumerate() {
        let r = Rect::from_min_size(area.min + vec2((i % 3) as f32 * (w + ICON_GAP), (i / 3) as f32 * (ICON_TILE_H + ICON_GAP)), vec2(w, ICON_TILE_H));
        let hit = press(ui, ("app-icon", i), r);
        let on = sel == i;
        let h = ui.ctx().calm_bool_ease(ui.scope_id().with(("app-icon-hot", i)), hit.hovered(), 0.12, ease_out);
        let p = ui.painter();
        p.rect_filled(r, round(14., 20.), t.s2.lerp_to_gamma(t.s3, h).lerp_to_gamma(t.axc, on as u8 as f32));
        if on {
            p.rect_stroke(r, round(14., 20.), egui::Stroke::new(2., t.ax), egui::StrokeKind::Inside);
        }
        let img = Rect::from_center_size(pos2(r.center().x, r.min.y + 46.), vec2(64., 64.));
        p.image(app_icon_texture(ui.ctx(), i as u8).id(), img, Rect::from_min_max(egui::Pos2::ZERO, pos2(1., 1.)), Color32::WHITE);
        p.text(pos2(r.center().x, r.max.y - 16.), Align2::CENTER_CENTER, *name, font_w(12., if on { Weight::Semi } else { Weight::Medium }), t.tm.lerp_to_gamma(t.tx, (on as u8 as f32).max(h * 0.4)));
        if on {
            let c = pos2(img.max.x - 2., img.min.y + 2.);
            p.circle_filled(c, 9., t.ax);
            icon(ui, icon!("check"), c, 11., t.on_ax);
        }
        if hit.clicked() {
            out = Some(i);
        }
    }
    out
}

/// Layout cursor for one pass over the settings: sections are rounded cards of rows under a small title.
/// While `q` (the lowercased search text) is set, only rows whose title or description contain it are laid out.
pub(crate) struct Page {
    x0: f32,
    x1: f32,
    y: f32,
    q: String,
    /// Tab being drawn, named in section titles while searching.
    tab: &'static str,
    /// Title of the section waiting for its first visible row.
    head: Option<&'static str>,
    /// Background slot and top of the open section card.
    card: Option<(egui::layers::ShapeIdx, f32)>,
    rows: usize,
    /// Rows in the current card, for rounding the first and last row highlights on phone.
    card_rows: usize,
    /// Pending phone row highlight slot, base rect, and whether it is first in the card.
    last_row: Option<(egui::layers::ShapeIdx, Rect, bool)>,
    /// Extra left inset of a row's text, for rows that carry their own leading art.
    pad: f32,
    /// Where the last row's revert arrow goes: just past its title.
    mark: egui::Pos2,
    /// Leave out every row but this one, and every heading.
    only: Option<&'static str>,
    /// Phone layout: taller rows with wrapped descriptions, wide controls under the title, desktop-only rows left out.
    narrow: bool,
}

impl Page {
    /// Control edge: where a row's switch, buttons and fields end.
    pub(crate) fn right(&self) -> f32 {
        self.x1 - 20.
    }
}

/// Rows that only mean something with a mouse, a keyboard or a window; the phone page leaves them out.
const DESKTOP_ONLY: &[&str] = &[
    "Interface scale", "Scroll speed", "Logo pulses with the bass", "Visualizer frame rate", "Fullscreen inside the window", "Font",
    "Window opacity", "Custom title bar", "Keep playing in the tray", "Start minimized", "Launch on login", "Output device", "Seek step", "Progressive seek", "Volume step",
];

/// Terms & privacy page; a `**line**` is a heading.
pub(crate) const TERMS: &str = "**Terms**
Serafin is a personal project shared among friends. It's provided as is, without any warranty. It isn't affiliated with or endorsed by YouTube, Google, Spotify, or any other service it connects to, and you're responsible for using those services within their own terms.

**What stays on your device**
Your sign-ins, library, settings, downloads and listening history are stored on your device. Serafin talks to YouTube, Spotify, Jellyfin and the other services you sign in to directly; their own privacy policies apply to what they receive.

**Your profile**
The name and picture you set in Settings are stored on this device. They're sent only to people in your parties and to your own linked devices, inside the encrypted connection.

**Listen Together**
Parties are end-to-end encrypted: the invite link carries the key, and only people you let in can read what the party plays, who's in it, or anyone's name and picture. The party server (party.aveline.fish) only passes encrypted messages between members and never stores them. It sees your IP address and an anonymous ID for the party.

**Linked devices**
History, searches, lyrics choices, settings and playback across your devices are encrypted on your device with a key only your linked devices have. The server passes it to your other devices while they're online and never stores it. It sees your IP address and an anonymous ID for your devices, nothing more. Unlinking removes the key from this device.

**Network**
Connections to the party server pass through Cloudflare.

**Questions**
To ask what the server holds about you, or to have it removed, contact the operator at aveline.fish.";

/// Lyrics providers without a switch.
fn always_asked(name: &str) -> bool {
    name.starts_with("YouTube") || name == "Spotify"
}

fn flash_id() -> egui::Id {
    egui::Id::unique("settings-flash")
}

fn phone() -> bool {
    crate::phone::is_phone()
}

/// Phone rows publish their rect here so wide controls can sit under the title: `[left, right, bottom, top]`.
fn row_id() -> egui::Id {
    egui::Id::unique("phone-settings-row")
}

/// Phone: the strip under the row's title for a wide control of height `h`; the row grows to hold it before the next one is laid out.
fn under(ui: &egui::Ui, h: f32) -> Rect {
    let [l, r, b, _] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
    let extra = ui.data(|d| d.get_temp::<f32>(row_id().with("extra"))).unwrap_or(0.);
    let (y, new_extra) = if extra == 0. {
        (b - 6., h + 10.)
    } else {
        (b - 6. + extra, extra + h + 8.)
    };
    ui.data_mut(|d| d.insert_temp(row_id().with("extra"), new_extra));
    Rect::from_min_max(pos2(l, y), pos2(r, y + h))
}

/// Phone: `text` at the right end of the current row's title, the row being the button (only the text itself when `risky`).
/// None when the row already has a control or the text doesn't fit; the caller then draws one under the title.
fn on_row(ui: &egui::Ui, t: &crate::theme::Theme, key: impl std::hash::Hash + std::fmt::Debug, text: &str, ink: Color32, chevron: bool, risky: bool) -> Option<bool> {
    let [_, right, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
    let (x0, x1) = ui.data(|d| d.get_temp::<(f32, f32)>(row_id().with("card_x")))?;
    let end = ui.data(|d| d.get_temp::<f32>(row_id().with("end")))?;
    let f = font_w(15., if chevron { Weight::Medium } else { Weight::Semi });
    let (w, room) = (text_w(ui.painter(), text, f.clone()), right - end - 14. - if chevron { 18. } else { 0. });
    if ui.data(|d| d.get_temp::<bool>(row_id().with("used"))).is_some() || room < if chevron { w.min(90.) } else { w } {
        return None;
    }
    let shown = w.min(room).min(190.);
    let (tid, took, mid) = (row_id().with(("took", row_title(ui).as_str())), shown + if chevron { 32. } else { 14. }, (top + b) / 2.);
    if ui.data(|d| d.get_temp::<f32>(tid)) != Some(took) {
        ui.data_mut(|d| d.insert_temp(tid, took));
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(row_id().with("used"), true));
    let r = Rect::from_min_max(pos2(if risky { right - w - 16. } else { x0 }, top), pos2(x1, b));
    let hit = press(ui, key, r);
    let k = held(ui, &hit);
    if k > 0.001 && !risky {
        ui.data_mut(|d| d.insert_temp(row_id().with("hl_color"), t.tx.gamma_multiply(0.08 * k)));
    }
    let x = right - if chevron { 18. } else { 0. };
    let ink = ink.gamma_multiply(1. - 0.4 * k * risky as u8 as f32);
    trunc(ui.painter(), pos2(x - shown, mid), shown + 1., text, f, ink);
    if chevron {
        chev(ui.painter(), pos2(right - 5., mid), t.tf);
    }
    let clicked = hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, hit.rect).1;
    if clicked {
        crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
    }
    Some(clicked)
}

/// A chevron pointing right, centred on `c`.
pub(crate) fn chev(p: &egui::Painter, c: egui::Pos2, ink: Color32) {
    let s = egui::Stroke::new(1.8, ink);
    p.line_segment([c + vec2(-2.5, -5.), c + vec2(2.5, 0.)], s);
    p.line_segment([c + vec2(2.5, 0.), c + vec2(-2.5, 5.)], s);
}

/// Phone: the heading of the current row, for the picker sheets.
fn row_title(ui: &egui::Ui) -> String {
    ui.data(|d| d.get_temp::<String>(row_id().with("title"))).unwrap_or_default()
}

/// Phone: a value pill under the title that opens a list sheet; true when tapped.
fn pill_under(ui: &egui::Ui, t: &crate::theme::Theme, key: impl std::hash::Hash + std::fmt::Debug + Copy, text: &str) -> bool {
    if let Some(hit) = on_row(ui, t, key, text, t.tm, true, false) {
        return hit;
    }
    let r = under(ui, 48.);
    let hit = press(ui, key, r);
    let k = held(ui, &hit);
    let m = mark(ui);
    let p = ui.painter();
    p.rect_filled(r, rad(24.), t.s3.lerp_to_gamma(t.tx, 0.10 * k));
    trunc(p, pos2(r.min.x + 18., r.center().y), r.width() - 56., text, font_w(15., Weight::Medium), t.tx);
    let (c, st) = (pos2(r.max.x - 24., r.center().y), egui::Stroke::new(2., t.tf));
    p.line_segment([c + vec2(-5., -3.), c + vec2(0., 3.)], st);
    p.line_segment([c + vec2(0., 3.), c + vec2(5., -3.)], st);
    squish(ui, m, r.center(), 1. - 0.015 * k);
    let clicked = hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, hit.rect).1;
    if clicked {
        crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
    }
    clicked
}

/// Phone: a value pill under the title that opens the options as a sheet; returns the selected index.
fn sheet_pick(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, opts: &[&str], sel: usize) -> usize {
    let id = ui.scope_id().with(("settings-dd", key));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    open |= pill_under(ui, t, ("dd", key), opts.get(sel).unwrap_or(&"Custom"));
    let items: Vec<_> = opts.iter().map(|o| crate::phone::sheet::Item::new(o)).collect();
    let out = crate::phone::sheet::list_sheet(ui.ctx(), t, ("dd", key), &mut open, &row_title(ui), &items, Some(sel)).unwrap_or(sel);
    ui.data_mut(|d| d.insert_temp(id, open));
    out
}

impl App {
    /// The rows of page `tab` (or, with it unset, every one that matches `q`) from `x0..x1` down from `y`; returns the height used.
    pub(crate) fn settings_body(&mut self, ui: &mut egui::Ui, (x0, x1): (f32, f32), y: f32, tab: Option<Tab>, q: &str) -> f32 {
        let narrow = phone();
        if tab == Some(Tab::Import) {
            return self.import_phone_body(ui, (x0, x1), y);
        }
        let mut pg = Page { x0, x1, y, q: q.trim().to_lowercase(), tab: "", head: None, card: None, rows: 0, card_rows: 0, last_row: None, pad: 0., mark: Default::default(), only: None, narrow };
        for c in tab.as_ref().map_or(&Tab::ALL[..], std::slice::from_ref) {
            pg.tab = c.title();
            self.tab_body(ui, &mut pg, *c);
        }
        if !pg.q.is_empty() && pg.rows == 0 {
            let msg = format!("No settings match “{}”", q.trim());
            ui.painter().text(pos2((x0 + x1) / 2., pg.y + 48.), Align2::CENTER_CENTER, msg, font(if narrow { 15. } else { 13. }), self.t.tm);
            pg.y += 96.;
        }
        self.close(ui, &mut pg);
        pg.y - y
    }

    /// Opens settings on `tab`: the window on a computer, the route on a phone.
    pub(crate) fn open_settings(&mut self, ctx: &egui::Context, tab: Tab) {
        (self.settings_tab, self.settings_q) = (tab, String::new());
        if !phone() {
            if self.settings_at.is_none() {
                self.settings_at = Some(ctx.input(|i| i.time));
                self.settings_fresh();
            }
            return ctx.request_repaint();
        }
        if self.route != crate::app::Route::Settings {
            crate::phone::settings::reset();
        }
        self.go(crate::app::Route::Settings);
        if tab != Tab::Me {
            crate::phone::settings::push(tab);
        }
    }

    /// What every visit starts with: the daemon's settings and the sign-ins fetched again, no half-typed fields.
    pub(crate) fn settings_fresh(&mut self) {
        (self.settings_pick, self.proxy_buf, self.lfm_buf, self.settings_q) = (None, None, None, String::new());
        self.reload_custom();
        self.data.settings.reset();
        self.recheck_login = true;
    }

    /// Opens settings on `tab` and points out the row called `row`.
    pub(crate) fn show_setting(&mut self, ctx: &egui::Context, tab: Tab, row: &'static str) {
        self.open_settings(ctx, tab);
        let now = ctx.input(|i| i.time);
        ctx.data_mut(|d| d.insert_temp(flash_id(), (row, now)));
    }

    /// Lights up the row `show_setting` named, for a moment.
    fn flash(&self, ui: &egui::Ui, title: &str, r: Rect) {
        let Some((row, t0)) = ui.data(|d| d.get_temp::<(&'static str, f64)>(flash_id())).filter(|f| f.0 == title) else { return };
        let k = 1. - ((ui.input(|i| i.time) - t0) as f32 / 1.6);
        // The window's pages are long enough for the row to be further down.
        if !phone() && k > 0.8 {
            ui.scroll_to_rect(r, Some(egui::Align::Center));
        }
        if k <= 0. {
            return ui.data_mut(|d| d.remove_temp::<(&'static str, f64)>(flash_id())).map_or((), |_| ());
        }
        let _ = row;
        ui.painter().rect_filled(r, rad(12.), self.t.ax.gamma_multiply(0.22 * (k * 2.).min(1.)));
        ui.ctx().request_repaint();
    }

    /// Phone: the language or country list opened from Content & region, as a sheet.
    pub(crate) fn phone_pick(&mut self, ui: &egui::Ui) {
        let Some(which) = self.settings_pick else { return };
        let Ok(d) = self.daemon(ui) else { return self.settings_pick = None };
        let (title, list, cur) = match which {
            Pick::Language => ("Content language", &d.languages, &d.content_language),
            Pick::Country => ("Content country", &d.countries, &d.content_country),
        };
        let sys = Named { code: SYSTEM.into(), name: "System default".into() };
        let rows: Vec<&Named> = std::iter::once(&sys).chain(list.iter().filter(|n| n.code != SYSTEM)).collect();
        let items: Vec<crate::phone::sheet::Item> = rows.iter().map(|n| crate::phone::sheet::Item::new(&n.name)).collect();
        let mut open = true;
        let hit = crate::phone::sheet::list_sheet(ui.ctx(), &self.t, "settings-pick", &mut open, title, &items, rows.iter().position(|n| n.code == *cur));
        if let Some(i) = hit {
            let code = rows[i].code.clone();
            match which {
                Pick::Language => self.put(ui, json!({ "contentLanguage": code }), |d| d.content_language = code.clone()),
                Pick::Country => self.put(ui, json!({ "contentCountry": code }), |d| d.content_country = code.clone()),
            }
        }
        if !open {
            self.settings_pick = None;
        }
    }

    /// Fetches the daemon's settings once per visit; `Err` is what to show while they are not there.
    fn daemon(&self, ui: &egui::Ui) -> Result<Arc<Daemon>, String> {
        self.data.settings.ensure(ui.ctx(), || crate::backend::get("/settings"));
        match &*self.data.settings.lock() {
            State::Ready(d) => Ok(d.clone()),
            State::Failed(e) => Err(format!("Couldn't reach the daemon: {e}")),
            _ => Err("Connecting to the daemon…".into()),
        }
    }

    /// Applies `edit` to the loaded settings at once and sends only `body` (the changed field) to the daemon;
    /// the reply replaces the settings, a refusal refetches them.
    fn put(&self, ui: &egui::Ui, body: serde_json::Value, edit: impl FnOnce(&mut Daemon)) {
        self.put_engine(ui.ctx(), body, edit);
    }

    /// The engine's settings once they are loaded.
    pub(crate) fn engine_settings(&self, ctx: &egui::Context) -> Option<Arc<Daemon>> {
        self.data.settings.ensure(ctx, || crate::backend::get("/settings"));
        match &*self.data.settings.lock() {
            State::Ready(d) => Some(d.clone()),
            _ => None,
        }
    }

    /// Takes over the engine's settings among `set`, which another device changed. What this version doesn't know is left out:
    /// the engine would refuse all of it.
    pub(crate) fn apply_engine_settings(&self, ctx: &egui::Context, set: &[(String, serde_json::Value)]) {
        let Some(old) = self.engine_settings(ctx) else { return };
        let names = |v: &serde_json::Value| serde_json::from_value::<Vec<String>>(v.clone()).unwrap_or_default();
        let (mut d, mut body) = ((*old).clone(), json!({}));
        for (k, v) in set {
            let code = v.as_str().unwrap_or_default();
            match k.as_str() {
                "content_language" if code == SYSTEM || d.languages.iter().any(|l| l.code == code) => {
                    d.content_language = code.into();
                    body["contentLanguage"] = v.clone();
                }
                "content_country" if code == SYSTEM || d.countries.iter().any(|c| c.code == code) => {
                    d.content_country = code.into();
                    body["contentCountry"] = v.clone();
                }
                "lyrics_order" => {
                    let mut order = names(v);
                    order.retain(|n| d.lyrics.providers.contains(n));
                    order.extend(old.lyrics.order.iter().filter(|n| !order.contains(n)).cloned().collect::<Vec<_>>());
                    body["lyrics"]["order"] = json!(order);
                    d.lyrics.order = order;
                }
                "lyrics_off" => {
                    let off = names(v);
                    for n in old.lyrics.providers.iter().filter(|n| !always_asked(n)) {
                        d.lyrics.enabled.insert(n.clone(), !off.contains(n));
                        body["lyrics"]["enabled"][n] = json!(!off.contains(n));
                    }
                }
                _ => {}
            }
        }
        // All in one go: the replies to several could come back in the wrong order.
        if body != json!({}) {
            self.put_engine(ctx, body, |now| *now = d);
        }
    }

    fn put_engine(&self, ctx: &egui::Context, body: serde_json::Value, edit: impl FnOnce(&mut Daemon)) {
        if let State::Ready(d) = &mut *self.data.settings.lock() {
            edit(Arc::make_mut(d));
        }
        let (data, ctx) = (self.data.clone(), ctx.clone());
        std::thread::spawn(move || {
            match crate::backend::put_json::<_, Daemon>("/settings", &body) {
                Ok(v) => {
                    *data.settings.lock() = State::Ready(Arc::new(v));
                    if body.get("combineLikes").is_some() {
                        data.reset_content();
                        data.refilter();
                    }
                }
                Err(e) => {
                    crate::toast::error(format!("Couldn't save the setting: {e}"));
                    data.settings.reset();
                }
            }
            ctx.request_repaint();
        });
    }

    /// Starts a section: its title is drawn with its first row that survives the search.
    pub(crate) fn sec(&self, ui: &egui::Ui, pg: &mut Page, title: &'static str) {
        if pg.only.is_some() {
            return;
        }
        self.close(ui, pg);
        pg.head = Some(title);
    }

    /// Fills in the open section's card behind its rows.
    pub(crate) fn close(&self, ui: &egui::Ui, pg: &mut Page) {
        self.settle_row(ui, pg, true);
        if let Some((slot, y0)) = pg.card.take() {
            ui.painter().set(slot, egui::Shape::rect_filled(Rect::from_min_max(pos2(pg.x0, y0), pos2(pg.x1, pg.y)), self.card_style(pg).0, self.card_style(pg).1));
            pg.y += 22.;
        }
    }

    /// Corner radius and fill of a section card.
    pub(crate) fn card_style(&self, pg: &Page) -> (egui::CornerRadius, egui::Color32) {
        if pg.narrow { (round(16., 26.), self.t.s1) } else { (round(14., 20.), self.t.s2) }
    }

    /// Phone: makes room for wide controls under the last row and paints any pending highlight/gate with rounded card corners.
    fn settle_row(&self, ui: &egui::Ui, pg: &mut Page, is_last: bool) {
        if !pg.narrow {
            return;
        }
        let extra = ui.data_mut(|d| d.remove_temp::<f32>(row_id().with("extra"))).unwrap_or(0.);
        pg.y += extra;
        if let Some((hl_slot, mut rect, is_first)) = pg.last_row.take() {
            rect.max.y += extra;
            let c = self.card_style(pg).0.nw;
            let r = egui::CornerRadius {
                nw: if is_first { c } else { 0 },
                ne: if is_first { c } else { 0 },
                sw: if is_last { c } else { 0 },
                se: if is_last { c } else { 0 },
            };
            if let Some(hl_color) = ui.data_mut(|d| d.remove_temp::<Color32>(row_id().with("hl_color"))) {
                ui.painter().set(hl_slot, egui::Shape::rect_filled(rect, r, hl_color));
            }
            if let Some(Some((gate_slot, gate_color))) = ui.data_mut(|d| d.remove_temp::<Option<(egui::layers::ShapeIdx, Color32)>>(row_id().with("gate"))) {
                ui.painter().set(gate_slot, egui::Shape::rect_filled(rect, r, gate_color));
            }
        }
    }

    /// Draws the pending section title.
    pub(crate) fn head(&self, ui: &egui::Ui, pg: &mut Page) {
        let Some(h) = pg.head.take() else { return };
        let t = self.t;
        // The page already says it.
        if pg.q.is_empty() && h == pg.tab {
            return;
        }
        let label = if pg.q.is_empty() || h == pg.tab { h.to_string() } else { format!("{} · {h}", pg.tab) };
        if pg.narrow {
            // In line with the rows' text.
            ui.painter().text(pos2(pg.x0 + 16., pg.y + 9.), Align2::LEFT_CENTER, label, font_w(13., Weight::Semi), t.tm);
        } else {
            ui.painter().text(pos2(pg.x0 + 4., pg.y + 9.), Align2::LEFT_CENTER, label, font_w(12., Weight::Semi), t.tm);
        }
        pg.y += 26.;
    }

    /// Opens the card (and draws the section title) for the first row of a section.
    fn begin_card(&self, ui: &egui::Ui, pg: &mut Page) -> bool {
        if pg.card.is_some() {
            return false;
        }
        self.head(ui, pg);
        pg.card = Some((ui.painter().add(egui::Shape::Noop), pg.y));
        pg.card_rows = 0;
        pg.last_row = None;
        true
    }

    pub(crate) fn visible(pg: &Page, title: &str, desc: &str) -> bool {
        if pg.only.is_some_and(|o| o != title) || pg.narrow && DESKTOP_ONLY.contains(&title) {
            return false;
        }
        pg.q.is_empty() || title.to_lowercase().contains(&pg.q) || desc.to_lowercase().contains(&pg.q)
    }

    /// A card of its own with a title row and `body_h` of custom content under it; returns the card and the body rect,
    /// or `None` when the search hides it.
    fn block(&self, ui: &egui::Ui, pg: &mut Page, title: &str, desc: &str, body_h: f32) -> Option<(Rect, Rect)> {
        if !Self::visible(pg, title, desc) {
            return None;
        }
        self.close(ui, pg);
        self.head(ui, pg);
        let (p, t) = (ui.painter(), self.t);
        let inset = if pg.narrow { 16. } else { 20. };
        let card = Rect::from_min_size(pos2(pg.x0, pg.y), vec2(pg.x1 - pg.x0, ROW_H + body_h + 8.));
        p.rect_filled(card, self.card_style(pg).0, self.card_style(pg).1);
        let w = (card.width() - 2. * inset - if pg.narrow { 64. } else { 120. }).max(120.);
        let (tf, df) = if pg.narrow { (font_w(16., Weight::Medium), font(13.)) } else { (font(13.), font(12.)) };
        let tr = trunc(p, pos2(card.min.x + inset, card.min.y + 23.), w, title, tf, t.tx);
        pg.mark = pos2(tr.max.x + 14., tr.center().y);
        trunc(p, pos2(card.min.x + inset, card.min.y + 43.), w, desc, df, t.tm);
        pg.rows += 1;
        pg.y = card.max.y + 22.;
        Some((card, Rect::from_min_max(pos2(card.min.x + inset, card.min.y + ROW_H), pos2(card.max.x - inset, card.max.y - 8.))))
    }

    /// One setting: title and description on the left; returns the row's vertical centre for the caller's control,
    /// or `None` when the search hides it.
    pub(crate) fn row(&self, ui: &egui::Ui, pg: &mut Page, title: &str, desc: &str) -> Option<f32> {
        if !Self::visible(pg, title, desc) {
            return None;
        }
        let (p, t) = (ui.painter(), self.t);
        self.settle_row(ui, pg, false);
        if !self.begin_card(ui, pg) {
            p.hline((pg.x0 + if pg.narrow { 16. } else { 20. })..=(pg.x1 - if pg.narrow { 16. } else { 20. }), pg.y, egui::Stroke::new(1., if pg.narrow { t.s2 } else { t.s3.gamma_multiply(0.6) }));
        }
        pg.rows += 1;
        if pg.narrow {
            return Some(self.phone_row(ui, pg, title, desc));
        }
        // What `segmented` took on this row last frame.
        let wide = ui.data(|d| d.get_temp::<f32>(row_id().with(("wide", title)))).unwrap_or(0.);
        ui.data_mut(|d| d.insert_temp(row_id().with("title"), title.to_string()));
        let full = pg.x1 - pg.x0 - 40. - pg.pad;
        let mut w = full - CONTROL_W.max(wide + 16.);
        let below = wide > 0. && w < 150.;
        if below {
            w = full;
        }
        let w = w.max(120.);
        let g = (!desc.is_empty()).then(|| wrapped(p, desc, font(12.), t.tm, w, 2));
        let text_h = g.as_ref().map_or(50., |g| 44. + g.size().y);
        let h = text_h + if below { 38. } else { 0. };
        self.flash(ui, title, Rect::from_min_max(pos2(pg.x0, pg.y), pos2(pg.x1, pg.y + h)));
        let ty = if g.is_none() { pg.y + text_h / 2. } else { pg.y + 21. };
        let tr = trunc(p, pos2(pg.x0 + 20. + pg.pad, ty), w, title, font(13.), t.tx);
        pg.mark = pos2(tr.max.x + 14., tr.center().y);
        if let Some(g) = g {
            p.galley(pos2(pg.x0 + 20. + pg.pad, pg.y + 32.), g, t.tm);
        }
        pg.y += h;
        ui.data_mut(|d| d.insert_temp(row_id(), [pg.x0, pg.x1, pg.y, pg.y - h]));
        Some(if below { pg.y - 27. } else { pg.y - h / 2. })
    }

    /// Call every frame: scores the `OFTEN` settings changed since the last look.
    pub(crate) fn often_tick(&mut self, ctx: &egui::Context) {
        // A slider being dragged is one change, counted when it's let go.
        if ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let o = &self.opts;
        let quality = match &*self.data.settings.lock() {
            State::Ready(d) => ["AUTO", "LOW", "HIGH"].iter().position(|q| *q == d.audio_quality),
            _ => None,
        };
        // In `OFTEN` order. None is no value to compare: not loaded, or a timer that may just have run out.
        let now: [Option<u32>; OFTEN.len()] = [
            Some(self.sleep.slot() as u32).filter(|s| *s != 0),
            quality.map(|q| q as u32),
            Some(o.mode as u32),
            Some(o.crossfade as u32),
            Some(o.eq_simple() as u32),
            Some(o.liquid_glass as u32),
            Some(o.lyrics_size as u32),
            Some(o.romaji as u32),
            Some(o.video as u32),
            Some(o.normalize as u32),
        ];
        let Some(seen) = self.often_seen.replace(now) else { return };
        for (i, id) in OFTEN.iter().enumerate() {
            // The timer is off by default, so starting one counts; the rest need an earlier value.
            if now[i].is_some() && now[i] != seen[i] && (i == 0 || seen[i].is_some()) {
                often_bump(&mut self.opts.often, id);
            }
        }
    }

    fn often_rows(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        // Chosen when the page opens and kept while it is drawn, so rows don't move under the pointer.
        let (id, pass) = (egui::Id::unique("settings-often"), ui.ctx().cumulative_pass_nr());
        let pick = ui.data(|d| d.get_temp::<(u64, Vec<&'static str>)>(id)).filter(|p| p.0 + 1 >= pass).map_or_else(|| often_pick(&self.opts.often), |p| p.1);
        ui.data_mut(|d| d.insert_temp(id, (pass, pick.clone())));
        for id in pick {
            match id {
                "sleep" => self.sleep_row(ui, pg),
                "quality" => self.quality_row(ui, pg),
                "theme" => self.link_row(ui, pg, Tab::Look, "Theme", "", ["System", "Light", "Dark"][(self.opts.mode as usize).min(2)]),
                // Its own control is a whole card.
                "crossfade" => {
                    let v = if self.opts.crossfade == 0 { "Off".into() } else { format!("{} s", self.opts.crossfade) };
                    self.link_row(ui, pg, Tab::Playback, "Crossfade", "", &v);
                }
                _ => {
                    pg.only = Some(match id {
                        "eq" => "Advanced equalizer",
                        "glass" => "Liquid glass",
                        "lyrics-size" => "Lyrics size",
                        "romaji" => "Romanize Japanese",
                        "video" => "Play music videos by default",
                        _ => "Normalize volume",
                    });
                    match id {
                        "eq" | "normalize" => self.playback_sound(ui, pg),
                        "glass" => self.appearance_glass(ui, pg),
                        "video" => self.playback_video(ui, pg),
                        _ => self.lyrics(ui, pg),
                    }
                    pg.only = None;
                }
            }
        }
    }

    /// A row that opens page `tab`, with its current `value`.
    pub(crate) fn link_row(&mut self, ui: &mut egui::Ui, pg: &mut Page, tab: Tab, title: &str, desc: &str, value: &str) {
        let Some(cy) = self.row(ui, pg, title, desc) else { return };
        let t = self.t;
        let hit = if pg.narrow {
            on_row(ui, &t, ("settings-open", title), value, t.tm, true, false).unwrap_or(false)
        } else {
            let [x0, x1, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
            let hit = press(ui, ("settings-open", title), Rect::from_min_max(pos2(x0, top), pos2(x1, b)));
            let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("settings-open-hot", title)), hit.hovered(), 0.12, ease_out);
            let ink = t.tm.lerp_to_gamma(t.tx, k);
            ui.painter().text(pos2(pg.right() - 18., cy), Align2::RIGHT_CENTER, value, font_w(13., Weight::Medium), ink);
            let c = pos2(pg.right() - 4., cy);
            if tab.page() == self.settings_tab.page() {
                // Opens right here, under the row.
                let (up, s) = (if self.settings_tab == tab { -2.5 } else { 2.5 }, egui::Stroke::new(1.8, ink));
                ui.painter().line_segment([c + vec2(-5., -up), c + vec2(0., up)], s);
                ui.painter().line_segment([c + vec2(0., up), c + vec2(5., -up)], s);
            } else {
                chev(ui.painter(), c, ink);
            }
            hit.clicked()
        };
        if hit && !phone() && self.settings_tab == tab {
            self.settings_leave();
        } else if hit {
            self.settings_enter(tab);
        }
    }

    /// Back to the page this one opened from.
    pub(crate) fn settings_leave(&mut self) {
        if phone() {
            crate::phone::settings::pop();
        } else if let Some(p) = self.settings_tab.parent() {
            (self.settings_tab, self.settings_pick) = (p, None);
        }
    }

    /// `tab`'s title; a source's page has the source's name.
    pub(crate) fn settings_title(&self, ctx: &egui::Context, tab: Tab) -> String {
        if let (Tab::Source, Some(Ok(l))) = (tab, self.sources.list(ctx)) {
            if let Some(s) = l.iter().find(|s| self.sources.open.as_deref() == Some(s.id.as_str())) {
                return s.name.clone();
            }
        }
        tab.title().into()
    }

    /// Goes one page deeper.
    pub(crate) fn settings_enter(&mut self, tab: Tab) {
        if phone() {
            crate::phone::settings::push(tab);
        } else {
            (self.settings_tab, self.settings_q) = (tab, String::new());
        }
    }

    /// Phone row: 16 pt inset, title over a wrapped description, room on the right for a switch.
    fn phone_row(&self, ui: &egui::Ui, pg: &mut Page, title: &str, desc: &str) -> f32 {
        let (p, t) = (ui.painter(), self.t);
        let hl_slot = p.add(egui::Shape::Noop);
        let is_first = pg.card_rows == 0;
        pg.card_rows += 1;
        let w = pg.x1 - pg.x0 - 32. - 64. - pg.pad;
        // What the control on this row took up last frame: the description wraps clear of it.
        let took = ui.data(|d| d.get_temp::<f32>(row_id().with(("took", title)))).unwrap_or(0.);
        let g = (!desc.is_empty()).then(|| p.layout(desc.into(), font(13.), t.tm, w.min(pg.x1 - pg.x0 - 32. - pg.pad - took)));
        let h = g.as_ref().map_or(56., |g| (24. + 20. + 8. + g.size().y).max(56.));
        let (x, top) = (pg.x0 + 16. + pg.pad, pg.y);
        self.flash(ui, title, Rect::from_min_max(pos2(pg.x0, top), pos2(pg.x1, top + h)));
        // Measured whole, so a title that would be cut short sends the control under it instead.
        let end = x + text_w(p, title, font_w(16., Weight::Medium));
        match g {
            Some(g) => {
                trunc(p, pos2(x, top + 22.), w, title, font_w(16., Weight::Medium), t.tx);
                p.galley(pos2(x, top + 36.), g, t.tm);
            }
            None => {
                trunc(p, pos2(x, top + h / 2.), w, title, font_w(16., Weight::Medium), t.tx);
            }
        }
        let base = Rect::from_min_max(pos2(pg.x0, top), pos2(pg.x1, top + h));
        ui.data_mut(|d| {
            d.insert_temp(row_id(), [pg.x0 + 16., pg.x1 - 16., top + h, top]);
            d.insert_temp(row_id().with("card_x"), (pg.x0, pg.x1));
            d.insert_temp(row_id().with("end"), end);
            d.remove_temp::<bool>(row_id().with("used"));
            d.remove_temp::<Color32>(row_id().with("hl_color"));
            d.remove_temp::<Option<(egui::layers::ShapeIdx, Color32)>>(row_id().with("gate"));
            d.insert_temp(row_id().with("title"), title.to_string());
        });
        pg.last_row = Some((hl_slot, base, is_first));
        pg.y += h;
        top + h / 2.
    }

    /// Rows in priority order, each with its position, optional logo and switch; drag anywhere on desktop or by the grip on mobile.
    /// The others slide out of its way and it settles into place on release. `after` draws what hangs under row `i`.
    fn ranked(&mut self, ui: &mut egui::Ui, pg: &mut Page, key: &str, items: &[Rank], mut after: impl FnMut(&mut Self, &mut egui::Ui, &mut Page, usize)) -> Ranked {
        let (t, n, can_drag) = (self.t, items.len(), pg.q.is_empty());
        let drag_id = ui.scope_id().with((key, "drag"));
        // (row id, grab offset from row top, last known pointer y for Android's PointerGone on lift)
        let mut drag: Option<(String, f32, f32)> = ui.data(|d| d.get_temp(drag_id));
        let from = drag.as_ref().and_then(|(id, _, _)| items.iter().position(|r| r.id == id));
        let pointer = ui.input(|i| i.pointer.latest_pos());
        // Top of the first row and, while dragging, the lifted row's position in row units.
        let mut top = ui.data(|d| d.get_temp::<f32>(drag_id.with("top"))).unwrap_or(pg.y);
        let held_at = match (from, &mut drag) {
            (Some(_), Some((_, grab, last_y))) => {
                if let Some(p) = pointer {
                    *last_y = p.y;
                }
                Some(((*last_y - *grab - top) / ROW_H).clamp(0., (n - 1) as f32))
            }
            _ => None,
        };
        let to = held_at.map(|v| v.round() as usize);
        if pg.narrow {
            let to_id = drag_id.with("to");
            if let Some(to) = to {
                let prev: Option<usize> = ui.data(|d| d.get_temp(to_id));
                if prev.is_some() && prev != Some(to) {
                    crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
                }
                ui.data_mut(|d| d.insert_temp(to_id, to));
            } else {
                ui.data_mut(|d| d.remove_temp::<usize>(to_id));
            }
        }
        let mut out = Ranked::default();
        let mut held = None;
        for (i, r) in items.iter().enumerate() {
            if !Self::visible(pg, r.title, &r.desc) {
                continue;
            }
            self.settle_row(ui, pg, false);
            if !self.begin_card(ui, pg) {
                ui.painter().hline((pg.x0 + 20.)..=(pg.x1 - 20.), pg.y, egui::Stroke::new(1., t.s3.gamma_multiply(0.6)));
            }
            pg.card_rows += 1;
            if i == 0 {
                top = pg.y;
                ui.data_mut(|d| d.insert_temp(drag_id.with("top"), top));
            }
            let dragged = from == Some(i);
            let slot = match (held_at, from, to) {
                (Some(v), Some(f), _) if f == i => v,
                (_, Some(f), Some(to)) => shifted(i, f, to) as f32,
                _ => i as f32,
            };
            let slot = slide(ui.ctx(), ui.scope_id().with((key, "slot", r.id)), slot, dragged);
            let y = if dragged { top + slot * ROW_H } else { pg.y + (slot - i as f32) * ROW_H };
            let rect = Rect::from_min_size(pos2(pg.x0, y), vec2(pg.x1 - pg.x0, ROW_H));
            pg.rows += 1;
            pg.y += ROW_H;
            if dragged {
                held = Some((i, rect));
            } else {
                self.ranked_row(ui, pg, key, i, r, rect, can_drag, &mut drag, &mut out);
            }
            after(self, ui, pg, i);
        }
        // The lifted row is drawn last so it stays above the ones it passes.
        if let Some((i, rect)) = held {
            ui.painter().add(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: egui::Color32::from_black_alpha(80) }.as_shape(rect, rad(12.)));
            ui.painter().rect_filled(rect, rad(12.), t.s2.lerp_to_gamma(t.tx, 0.05));
            self.ranked_row(ui, pg, key, i, &items[i], rect, can_drag, &mut drag, &mut out);
        }
        out.dragging = drag.is_some();
        if !ui.input(|i| i.pointer.any_down()) {
            if let (Some(f), Some(to)) = (from, to) {
                out.moved = (f != to).then_some((f, to));
            }
            drag = None;
        }
        match drag {
            Some(d) => ui.data_mut(|m| {
                m.insert_temp(drag_id, d);
            }),
            None => ui.data_mut(|m| {
                m.remove_temp::<(String, f32, f32)>(drag_id);
            }),
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn ranked_row(&self, ui: &egui::Ui, pg: &Page, key: &str, i: usize, r: &Rank, rect: Rect, can_drag: bool, drag: &mut Option<(String, f32, f32)>, out: &mut Ranked) {
        let (t, cy) = (self.t, rect.center().y);
        let is_dragged = drag.as_ref().is_some_and(|d| d.0 == r.id);
        let grip_hot = if pg.narrow {
            if can_drag {
                let handle = Rect::from_min_max(rect.min, pos2(rect.min.x + 48., rect.max.y));
                crate::phone::scroll::keep_vertical(ui.ctx(), handle.intersect(ui.clip_rect()));
                let h = ui.interact(handle, ui.scope_id().with((key, "grip", r.id)), Sense::drag());
                if h.drag_started() {
                    let origin = ui.input(|i| i.pointer.press_origin()).map_or(cy, |p| p.y);
                    let pos_y = ui.input(|i| i.pointer.latest_pos()).map_or(origin, |p| p.y);
                    *drag = Some((r.id.to_string(), origin - rect.min.y, pos_y));
                    crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
                    ui.ctx().request_repaint();
                }
            }
            let body_min_x = if can_drag { rect.min.x + 48. } else { rect.min.x };
            let body_max_x = if r.fixed { rect.max.x } else { (pg.right() - 56.).max(body_min_x) };
            let body = Rect::from_min_max(pos2(body_min_x, rect.min.y), pos2(body_max_x, rect.max.y));
            let hit = ui.interact(body, ui.scope_id().with((key, "row", r.id)), Sense::click());
            if drag.is_none() && (hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, hit.rect).1) {
                out.clicked = Some(i);
            }
            is_dragged
        } else {
            let hit = ui.interact(rect, ui.scope_id().with((key, "row", r.id)), if can_drag { Sense::click_and_drag() } else { Sense::click() });
            if is_dragged {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if can_drag && hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if hit.drag_started() {
                let origin = ui.input(|i| i.pointer.press_origin()).map_or(cy, |p| p.y);
                let pos_y = ui.input(|i| i.pointer.latest_pos()).map_or(origin, |p| p.y);
                *drag = Some((r.id.to_string(), origin - rect.min.y, pos_y));
                ui.ctx().request_repaint();
            }
            if hit.clicked() {
                out.clicked = Some(i);
            }
            hit.hovered() || is_dragged
        };
        let p = ui.painter();
        if can_drag {
            icon(ui, icon!("grip"), pos2(rect.min.x + 22., cy), 16., if is_dragged { t.tx } else if grip_hot { t.tm } else { t.tf });
        }
        p.text(pos2(rect.min.x + 42., cy), Align2::CENTER_CENTER, i + 1, font_w(12., Weight::Semi), t.tm);
        let pad = if let Some((uri, tint)) = r.icon {
            icon(ui, uri, pos2(rect.min.x + 70., cy), 22., tint);
            75.
        } else {
            40.
        };
        let (x, w) = (rect.min.x + 20. + pad, (rect.width() - 40. - if pg.narrow { 56. } else { 90. } - pad).max(120.));
        let ty = if r.desc.is_empty() { cy } else { rect.min.y + 23. };
        trunc(p, pos2(x, ty), w, r.title, font(13.), if r.on { t.tx } else { t.tm });
        if !r.desc.is_empty() {
            trunc(p, pos2(x, rect.min.y + 43.), w, &r.desc, font(12.), t.tm);
        }
        let mut on = r.on;
        if !r.fixed && toggle(ui, &t, &format!("{key}-on-{}", r.id), pg.right(), cy, &mut on) {
            out.toggled = Some((i, on));
        }
    }

    /// A line of plain text in a card of its own (daemon status and the like); hidden while searching.
    pub(crate) fn info(&self, ui: &egui::Ui, pg: &mut Page, text: &str) {
        if pg.q.is_empty() {
            self.close(ui, pg);
            let inset = if pg.narrow { 16. } else { 6. };
            let g = wrapped(ui.painter(), text, font(13.), self.t.tf, pg.x1 - pg.x0 - 2. * inset, 3);
            let h = g.size().y;
            ui.painter().galley(pos2(pg.x0 + inset, pg.y - 12.), g, self.t.tf);
            pg.y += h + 8.;
        }
    }

    /// A revert arrow beside the last row's title while the preference `f` copies over from the defaults differs from it;
    /// true when clicked.
    fn revert(&mut self, ui: &egui::Ui, pg: &Page, f: impl FnOnce(&mut Opts, &Opts)) -> bool {
        if pg.narrow {
            return false;
        }
        let mut o = self.opts.clone();
        f(&mut o, &Opts::default());
        if o == self.opts {
            return false;
        }
        let t = self.t;
        let hit = press(ui, ("revert", pg.tab, pg.rows), Rect::from_center_size(pg.mark, vec2(22., 22.)));
        icon(ui, icon!("revert"), pg.mark, 13., if hit.hovered() { t.tx } else { t.tm });
        let clicked = hit.clicked();
        hit.tip(&t, "Reset to default");
        if clicked {
            // `apply_opts` also resets what the player's own toggles changed for this session; one row must not do that.
            let session = (self.pl.endless, self.video_on, self.video_h);
            self.apply_opts(ui.ctx(), o);
            (self.pl.endless, self.video_on, self.video_h) = session;
            ui.ctx().request_repaint();
        }
        clicked
    }

    /// Dims the row centred on `cy` while `why` is set and, over it, blocks the controls and says why on hover.
    pub(crate) fn gate(&self, ui: &egui::Ui, pg: &Page, cy: f32, key: &str, why: Option<&str>) {
        let id = ui.scope_id().with(("settings-gate", key));
        let k = ui.ctx().calm_bool_ease(id, why.is_some(), 0.2, ease_out);
        if pg.narrow {
            let [_, _, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
            let extra = ui.data(|d| d.get_temp::<f32>(row_id().with("extra"))).unwrap_or(0.);
            let r = Rect::from_min_max(pos2(pg.x0, top), pos2(pg.x1, b + extra));
            let gate_slot = ui.painter().add(egui::Shape::Noop);
            ui.data_mut(|d| d.insert_temp(row_id().with("gate"), Some((gate_slot, self.t.s1.gamma_multiply(0.55 * k)))));
            self.gate_interact(ui, r, id, why);
        } else {
            let r = Rect::from_center_size(pos2((pg.x0 + pg.x1) / 2., cy), vec2(pg.x1 - pg.x0, ROW_H));
            // Rounded like the card, whose colour this is, so it never pokes out of the corners.
            self.gate_rect(ui, r, self.card_style(pg).0, id, k, why);
        }
    }

    fn gate_rect(&self, ui: &egui::Ui, r: Rect, r_corner: egui::CornerRadius, id: egui::Id, k: f32, why: Option<&str>) {
        ui.painter().rect_filled(r, r_corner, if phone() { self.t.s1 } else { self.t.s2 }.gamma_multiply(0.6 * k));
        self.gate_interact(ui, r, id, why);
    }

    fn gate_interact(&self, ui: &egui::Ui, r: Rect, id: egui::Id, why: Option<&str>) {
        if let Some(why) = why {
            // Drag too, or a switch or segmented thumb underneath could still be dragged.
            let hit = ui.interact(r, id, Sense::click_and_drag());
            // Phone taps are also read from raw input, past egui's occlusion.
            crate::phone::scroll::veto(ui, r);
            if hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            }
            if phone() && hit.clicked() {
                crate::toast::info(why);
            }
            hit.tip(&self.t, why);
        }
    }

    fn appearance_theme(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Theme");
        if Self::visible(pg, "Theme", "mode light dark system") {
            self.begin_card(ui, pg);
            let inset = if pg.narrow { 16. } else { 20. };
            let body = Rect::from_min_max(pos2(pg.x0 + inset, pg.y + inset), pos2(pg.x1 - inset, pg.y + inset + 92.));
            pg.mark = pos2(body.min.x + 3. * 132. + 8., body.min.y + 36.);
            self.revert(ui, pg, |o, d| o.mode = d.mode);
            self.mode_tiles(ui, body);
            (pg.rows, pg.card_rows, pg.y) = (pg.rows + 1, pg.card_rows + 1, body.max.y + 12.);
        }
        let file = self.opts.theme_file.then_some("Set by the theme file");
        if let Some(cy) = self.row(ui, pg, "Pure black", "In dark mode") {
            self.revert(ui, pg, |o, d| o.pure_black = d.pure_black);
            toggle(ui, &self.t, "pure-black", right, cy, &mut self.opts.pure_black);
            self.gate(ui, pg, cy, "pure-black", file);
        }
        if let Some(cy) = self.row(ui, pg, "Font", "Empty for Allo") {
            let id = ui.scope_id().with("font-buf");
            if self.revert(ui, pg, |o, d| o.font = d.font.clone()) {
                ui.data_mut(|d| d.remove_temp::<String>(id));
            }
            let mut buf = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| self.opts.font.clone());
            if text_field(ui, &self.t, "font", right, cy, &mut buf, false) && buf.trim() != self.opts.font {
                if set_fonts(ui.ctx(), &buf) {
                    self.opts.font = buf.trim().to_string();
                } else {
                    crate::toast::error(format!("No installed font named “{}”", buf.trim()));
                    set_fonts(ui.ctx(), &self.opts.font);
                    buf = self.opts.font.clone();
                }
            }
            ui.data_mut(|d| d.insert_temp(id, buf));
        }
    }
    fn appearance_colour(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let file = self.opts.theme_file.then_some("Set by the theme file");
        self.sec(ui, pg, "Colour");
        if let Some(cy) = self.row(ui, pg, "App colour", "") {
            self.revert(ui, pg, |o, d| (o.colour, o.wallpaper) = (d.colour, d.wallpaper));
            let cur = self.wallpaper().is_none().then_some(self.opts.colour as usize);
            if let Some(i) = swatches(ui, &self.t, right, cy, cur) {
                (self.opts.colour, self.opts.wallpaper) = (i as u8, false);
            }
            self.gate(ui, pg, cy, "colour", file);
        }
        if system_colours().is_some() {
            if let Some(cy) = self.row(ui, pg, "Follow wallpaper", "Updates when your wallpaper does") {
                self.revert(ui, pg, |o, d| o.wallpaper = d.wallpaper);
                toggle(ui, &self.t, "wallpaper", right, cy, &mut self.opts.wallpaper);
                self.gate(ui, pg, cy, "wallpaper", file);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Change with the music", "Uses the cover’s colour while a song plays") {
            self.revert(ui, pg, |o, d| o.music_colour = d.music_colour);
            toggle(ui, &self.t, "music-colour", right, cy, &mut self.opts.music_colour);
            self.gate(ui, pg, cy, "music-colour", file);
        }
        if let Some(cy) = self.row(ui, pg, "Tint backgrounds", "Off keeps them grey") {
            self.revert(ui, pg, |o, d| o.muted = d.muted);
            let mut on = !self.opts.muted;
            toggle(ui, &self.t, "tint-backgrounds", right, cy, &mut on);
            self.opts.muted = !on;
            self.gate(ui, pg, cy, "tint-backgrounds", file);
        }
        self.sec(ui, pg, "Glow");
        if let Some(cy) = self.row(ui, pg, "Glow behind pages", "Light from the cover") {
            self.revert(ui, pg, |o, d| (o.tint, o.viz_ambient) = (d.tint, d.viz_ambient));
            if phone() {
                toggle(ui, &self.t, "glow", right, cy, &mut self.opts.tint);
            } else {
                let cur = if !self.opts.tint { 0 } else { 1 + self.opts.viz_ambient as usize };
                let sel = segmented(ui, &self.t, "glow", right, cy, &["Off", "Still", "Moves with music"], cur);
                if sel != cur {
                    (self.opts.tint, self.opts.viz_ambient) = (sel > 0, sel == 2);
                }
            }
        }
    }

    fn theme_file(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Advanced");
        let desc = if self.opts.theme_file { "theme.toml sets every colour" } else { "Set every colour yourself in theme.toml" };
        if let Some(cy) = self.row(ui, pg, "Use a theme file", desc) {
            self.revert(ui, pg, |o, d| o.theme_file = d.theme_file);
            if toggle(ui, &self.t, "theme-file", right, cy, &mut self.opts.theme_file) {
                self.reload_custom();
            }
            if phone() {
                // The switch has the row itself.
                ui.data_mut(|d| d.insert_temp(row_id().with("used"), true));
            }
            if button(ui, &self.t, "open-theme", right - 60., cy, "Open file") {
                open_theme(ui.ctx());
            }
        }
    }

    #[allow(unused_variables)]
    fn appearance_density(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Density");
        if let Some(cy) = self.row(ui, pg, "Row density", "") {
            self.revert(ui, pg, |o, d| o.compact = d.compact);
            let sel = segmented(ui, &self.t, "density", right, cy, &["Comfortable", "Compact"], self.opts.compact as usize);
            self.opts.compact = sel == 1;
        }
        if !crate::phone::is_phone() {
            if let Some(cy) = self.row(ui, pg, "Striped rows", "") {
                self.revert(ui, pg, |o, d| o.stripes = d.stripes);
                toggle(ui, &self.t, "stripes", right, cy, &mut self.opts.stripes);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Scroll speed", "Mouse wheel only") {
            self.revert(ui, pg, |o, d| o.scroll_speed = d.scroll_speed);
            let cur = SCROLL.iter().position(|v| *v == self.opts.scroll_speed).unwrap_or(1);
            let sel = segmented(ui, &self.t, "scroll-speed", right, cy, &["Slow", "Normal", "Fast"], cur);
            if SCROLL[sel] != self.opts.scroll_speed {
                self.opts.scroll_speed = SCROLL[sel];
                set_scroll_speed(ui.ctx(), self.opts.scroll_speed);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Reduce motion", "No lyrics blur either") {
            self.revert(ui, pg, |o, d| o.reduce_motion = d.reduce_motion);
            if toggle(ui, &self.t, "reduce-motion", right, cy, &mut self.opts.reduce_motion) {
                crate::gfx::set_reduced_motion(self.opts.reduce_motion);
            }
        }
    }
    #[allow(unused_variables)]
    fn appearance_player(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Player");
        if let Some(cy) = self.row(ui, pg, "Artwork", "") {
            self.revert(ui, pg, |o, d| o.cover_style = d.cover_style);
            self.opts.cover_style = segmented(ui, &self.t, "cover-style", right, cy, &["Auto", "Framed", "Cropped"], (self.opts.cover_style as usize).min(2)) as u8;
            self.opts.apply_globals();
        }
        if !phone() {
            if let Some(cy) = self.row(ui, pg, "Fullscreen player", "Opens from the player header, or with F") {
                self.revert(ui, pg, |o, d| o.immersive_style = d.immersive_style);
                self.opts.immersive_style = segmented(ui, &self.t, "immersive-style", right, cy, &["Apple Music", "YouTube Music"], (self.opts.immersive_style as usize).min(1)) as u8;
            }
        }
        if let Some(cy) = self.row(ui, pg, "Fullscreen inside the window", "") {
            self.revert(ui, pg, |o, d| o.immersive_window = d.immersive_window);
            toggle(ui, &self.t, "immersive-window", right, cy, &mut self.opts.immersive_window);
        }
        if let Some(cy) = self.row(ui, pg, "Light or dark player", "") {
            self.revert(ui, pg, |o, d| o.sync_player_theme = d.sync_player_theme);
            self.opts.sync_player_theme = segmented(ui, &self.t, "sync-player-theme", right, cy, &["Match cover", "Match app"], self.opts.sync_player_theme as usize) == 1;
        }
        if let Some(cy) = self.row(ui, pg, "Square video thumbnails", "In lists and cards") {
            self.revert(ui, pg, |o, d| o.crop_videos = d.crop_videos);
            if toggle(ui, &self.t, "crop-videos", right, cy, &mut self.opts.crop_videos) {
                self.opts.apply_globals();
            }
            self.gate(ui, pg, cy, "crop-videos", (self.opts.cover_style == 2).then_some("Artwork is set to Cropped, which squares these too"));
        }
    }
    fn appearance_glass(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Glass");
        // A phone keeps the sliders a page further in, beside the switch; a window has the room for them here.
        if phone() && pg.narrow && !cfg!(target_os = "ios") {
            if let Some(v) = self.feature_row(ui, pg, Tab::Glass, "Liquid glass", "", Some(self.opts.liquid_glass)) {
                self.opts.liquid_glass = v;
                self.opts.apply_globals();
            }
        } else {
            if let Some(cy) = self.row(ui, pg, "Liquid glass", "") {
                self.revert(ui, pg, |o, d| o.liquid_glass = d.liquid_glass);
                if toggle(ui, &self.t, "liquid-glass", right, cy, &mut self.opts.liquid_glass) {
                    self.opts.apply_globals();
                }
            }
            if !cfg!(target_os = "ios") {
                self.glass_sliders(ui, pg);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Glass player buttons", "") {
            self.revert(ui, pg, |o, d| o.player_glass_buttons = d.player_glass_buttons);
            toggle(ui, &self.t, "player-glass-buttons", right, cy, &mut self.opts.player_glass_buttons);
            self.gate(ui, pg, cy, "player-glass-buttons", (!self.opts.liquid_glass).then_some("Needs Liquid glass"));
        }
    }
    /// The phone's page for the sliders, with a pane to try them on where the page itself is all there is to see.
    fn glass_look(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        // A window has the sliders on Appearance itself.
        if cfg!(target_os = "ios") || !pg.narrow {
            return;
        }
        // A search wants the sliders it matched, not the switch again (Appearance has it) or the sample.
        if pg.q.is_empty() {
            let right = pg.right();
            if let Some(cy) = self.row(ui, pg, "Liquid glass", "") {
                self.revert(ui, pg, |o, d| o.liquid_glass = d.liquid_glass);
                if toggle(ui, &self.t, "liquid-glass", right, cy, &mut self.opts.liquid_glass) {
                    self.opts.apply_globals();
                }
            }
            // Bare on the page, as far from the sliders as from its sides.
            self.close(ui, pg);
            let margin = (pg.x0 - ui.max_rect().min.x).max(16.);
            let area = Rect::from_min_size(pos2(pg.x0, pg.y + 4.), vec2(pg.x1 - pg.x0, 340.));
            pg.y = area.max.y + margin;
            if ui.is_rect_visible(area) {
                self.glass_preview(ui, area);
            }
        } else {
            self.sec(ui, pg, "Glass");
        }
        self.glass_sliders(ui, pg);
    }

    /// A page to scroll under the app's own bottom bar, so the glass is tried on what it will sit on. The bar answers a
    /// press as the real one does.
    fn glass_preview(&self, ui: &mut egui::Ui, area: Rect) {
        const ROUND: f32 = 26.;
        const PAD: f32 = 16.;
        let t = self.t;
        let ctx = ui.ctx().clone();
        let id = egui::Id::NULL.with("glass-preview");
        // A vertical drag in here moves the sample, not the settings page.
        crate::phone::scroll::claim(&ctx, area, id);
        let w = area.width() - 2. * PAD;
        let art = w.min(230.);
        let tall = ctx.data(|d| d.get_temp::<f32>(id.with("tall"))).unwrap_or(area.height());
        let max = (tall - area.height()).max(0.);
        use crate::phone::scroll::{android_step, axis, ios_give, velocity, Axis, Spline};
        let (mut off, mut stretch, mut stretch_v, mut fling) = ctx.data(|d| d.get_temp::<(f32, f32, f32, Spline)>(id)).unwrap_or_default();
        let (origin, down, released, delta, dt) = ctx.input(|i| (i.pointer.press_origin(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.delta().y, i.stable_dt.min(0.05)));
        let held = down && origin.is_some_and(|o| area.contains(o) && ui.clip_rect().contains(o)) && axis(&ctx) != Some(Axis::Horizontal);
        if held {
            fling = Spline::default();
        } else if released && ctx.data(|d| d.get_temp::<bool>(id.with("held"))).unwrap_or(false) {
            fling = Spline::new(-velocity(&ctx).y);
        }
        // Pulled and let go as the pages themselves are.
        if android_step(&mut off, &mut stretch, &mut stretch_v, &mut fling, if held { delta } else { 0. }, held, false, max, area.height(), dt) {
            ctx.request_repaint();
        }
        off = off.min(max);
        ctx.data_mut(|d| {
            d.insert_temp(id, (off, stretch, stretch_v, fling));
            d.insert_temp(id.with("held"), held);
        });
        let off = off - ios_give(stretch * area.height(), area.height());

        let mut page = ui.new_child(egui::UiBuilder::new().max_rect(area));
        page.set_clip_rect(area.intersect(ui.clip_rect()));
        let p = page.painter().clone();
        p.rect_filled(area, rad(ROUND), t.s1);
        let now = self.pl.song();
        let (title, artist) = now.map_or(("Liquid glass", "Serafin"), |s| (s.title.as_str(), s.artist_line()));
        let top = area.min.y + PAD - off;
        let cover = Rect::from_min_size(pos2(area.center().x - art / 2., top), vec2(art, art));
        p.rect_filled(cover, rad(14.), t.ax.gamma_multiply(0.6));
        let url = now.and_then(|s| s.thumbnail.as_deref()).or_else(|| self.pl.played.iter().find_map(|s| s.thumbnail.as_deref()));
        if let Some(url) = url {
            crate::gfx::paint_cover(&page, url, cover, rad(14.), Color32::WHITE);
        }
        let (x, mut y) = (area.min.x + PAD, cover.max.y + 28.);
        trunc(&p, pos2(x, y), w, title, font_w(22., Weight::Bold), t.tx);
        y += 28.;
        for text in ["Glass bends and blurs whatever is behind it. Drag this page to watch it pass under the player.", "Tint sets how solid it looks, blur how much shows through, and refraction how far the edges bend."] {
            let galley = p.layout(text.into(), font(14.), t.tm, w);
            let h = galley.size().y;
            p.galley(pos2(x, y), galley, t.tm);
            y += h + 14.;
        }
        // A strip of covers running off the side, as the app's shelves do.
        const TILE: f32 = 104.;
        y += 4.;
        let queued = (0..8).filter_map(|i| self.pl.upcoming(i)).filter_map(|s| s.thumbnail);
        let mut shelf: Vec<String> = Vec::new();
        for more in queued.chain(self.pl.played.iter().filter_map(|s| s.thumbnail.clone())) {
            if url != Some(more.as_str()) && !shelf.contains(&more) {
                shelf.push(more);
            }
        }
        for i in 0..(area.width() / (TILE + 10.)).ceil() as usize {
            let r = Rect::from_min_size(pos2(x + i as f32 * (TILE + 10.), y), vec2(TILE, TILE));
            p.rect_filled(r, rad(12.), [t.ax.gamma_multiply(0.6), t.s3, t.ax.gamma_multiply(0.3)][i % 3]);
            if let Some(more) = shelf.get(i) {
                crate::gfx::paint_cover(&page, more, r, rad(12.), Color32::WHITE);
            }
        }
        // Scrolled to the end, the bar rests below the last row instead of on it.
        ctx.data_mut(|d| d.insert_temp(id.with("tall"), y + TILE + 80. + off - area.min.y));

        // Round the corners off whatever has scrolled into them.
        let mut corners = egui::Mesh::default();
        for (corner, sx, sy) in [(area.left_top(), 1., 1.), (area.right_top(), -1., 1.), (area.left_bottom(), 1., -1.), (area.right_bottom(), -1., -1.)] {
            let first = corners.vertices.len() as u32;
            corners.colored_vertex(corner, t.s0);
            for i in 0..=8 {
                let (sin, cos) = (i as f32 / 8. * std::f32::consts::FRAC_PI_2).sin_cos();
                corners.colored_vertex(corner + vec2(sx * ROUND * (1. - cos), sy * ROUND * (1. - sin)), t.s0);
                if i > 0 {
                    corners.add_triangle(first, first + i, first + i + 1);
                }
            }
        }
        p.add(corners);
        p.rect_stroke(area, rad(ROUND), egui::Stroke::new(1.5, t.s0), egui::StrokeKind::Outside);

        let liquid = crate::glass::liquid_on();
        if liquid {
            crate::glass::new_layer(&ctx);
        }
        let inner = area.shrink(12.);
        let dot = Rect::from_min_max(pos2(inner.max.x - 56., inner.max.y - 56.), inner.max);
        let pill = Rect::from_min_max(pos2(inner.min.x, dot.min.y), pos2(dot.min.x - 8., inner.max.y));
        let glass = |ui: &mut egui::Ui, name: &str, r: Rect, add: &dyn Fn(&mut egui::Ui, &crate::theme::Theme)| {
            if !liquid {
                let (p, rd) = (ui.painter().clone(), rad(r.height() / 2.));
                crate::gfx::shadow(&p, r, rd, 6, 24, 110);
                p.rect_filled(r, rd, t.s2);
                p.rect_stroke(r, rd, egui::Stroke::new(1., t.tx.gamma_multiply(0.09)), egui::StrokeKind::Inside);
                return add(ui, &t);
            }
            let pe = crate::liquid::bar_press(ui.ctx(), id.with(name), r);
            let ink = crate::liquid::surface_adaptive(ui.painter(), &t, id.with(name), pe.rect, crate::glass::capsule((pe.rect.width(), pe.rect.height())), pe.rect.height() * 0.5, crate::liquid::MaterialKind::Regular, 1., Some(&pe), None, true).ink_theme(&t);
            crate::liquid::scaled(ui, r.center(), pe.scale, |ui| add(ui, &ink));
        };
        glass(&mut page, "pill", pill, &|ui, ink| {
            let p = ui.painter().clone();
            let thumb = Rect::from_center_size(pos2(pill.min.x + 28., pill.center().y), vec2(40., 40.));
            p.rect_filled(thumb, rad(20.), t.s3);
            if let Some(url) = url {
                crate::gfx::paint_cover(ui, url, thumb, rad(20.), Color32::WHITE);
            }
            let (x, w) = (thumb.max.x + 10., (pill.max.x - thumb.max.x - 54.).max(0.));
            trunc(&p, pos2(x, pill.center().y - 9.), w, title, font_w(14., Weight::Semi), ink.tx);
            trunc(&p, pos2(x, pill.center().y + 10.), w, artist, font(12.), ink.tm);
            icon(ui, icon!("play"), pos2(pill.max.x - 28., pill.center().y), 20., ink.tx);
        });
        glass(&mut page, "dot", dot, &|ui, ink| icon(ui, icon!("search"), dot.center(), 24., ink.tx));
    }

    fn glass_sliders(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let off = (!self.opts.liquid_glass).then_some("Needs Liquid glass");
        for (key, name, how) in [("glass-tint", "Tint", "Clear to tinted"), ("glass-blur", "Blur", ""), ("glass-bend", "Refraction", "")] {
            let Some(cy) = self.row(ui, pg, name, how) else { continue };
            let of = |o: &Opts| match key {
                "glass-tint" => o.glass_tint,
                "glass-blur" => o.glass_blur,
                _ => o.glass_bend,
            };
            let put = |o: &mut Opts, v: u8| match key {
                "glass-tint" => o.glass_tint = v,
                "glass-blur" => o.glass_blur = v,
                _ => o.glass_bend = v,
            };
            self.revert(ui, pg, |o, d| put(o, of(d)));
            let mut v = of(&self.opts).min(12);
            slider(ui, &self.t, key, right - 160., right, cy, &mut v);
            if v != of(&self.opts) {
                put(&mut self.opts, v);
            }
            self.opts.apply_globals();
            self.gate(ui, pg, cy, key, off);
        }
    }
    #[allow(unused_variables)]
    fn appearance_visualizer(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Visualizer");
        if let Some(cy) = self.row(ui, pg, "Style", "") {
            self.revert(ui, pg, |o, d| o.viz_style = d.viz_style);
            // MilkDrop only appears when libprojectM is installed.
            let n = if crate::viz_pm::available() { crate::viz::STYLES.len() } else { crate::viz::STYLES.len() - 1 };
            self.opts.viz_style = dropdown(ui, &self.t, "viz-style", right, cy, &crate::viz::STYLES[..n], (self.opts.viz_style as usize).min(n - 1)) as u8;
        }
        if let Some(cy) = self.row(ui, pg, "Logo pulses with the bass", "") {
            self.revert(ui, pg, |o, d| o.viz_logo = d.viz_logo);
            toggle(ui, &self.t, "viz-logo", right, cy, &mut self.opts.viz_logo);
        }
        if let Some(cy) = self.row(ui, pg, "Visualizer frame rate", "") {
            self.revert(ui, pg, |o, d| o.viz_fps = d.viz_fps);
            let sel = segmented(ui, &self.t, "viz-fps", right, cy, &["30", "60", "Uncapped"], match self.opts.viz_fps { 0 => 2, 60.. => 1, _ => 0 });
            self.opts.viz_fps = [30, 60, 0][sel];
            crate::viz::set_fps(self.opts.viz_fps);
        }
        if let Some(cy) = self.row(ui, pg, "Waveform progress bar", "") {
            self.revert(ui, pg, |o, d| o.viz_wave = d.viz_wave);
            toggle(ui, &self.t, "viz-wave", right, cy, &mut self.opts.viz_wave);
        }
    }
    #[allow(unused_variables)]
    fn general_interface(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Interface");
        if let Some(cy) = self.row(ui, pg, "Interface scale", "") {
            self.revert(ui, pg, |o, d| o.ui_scale = d.ui_scale);
            let labels = SCALES.map(|v| format!("{v}%"));
            let cur = SCALES.iter().position(|v| *v == self.opts.ui_scale).unwrap_or(2);
            let sel = dropdown(ui, &self.t, "ui-scale", right, cy, &labels.each_ref().map(String::as_str), cur);
            if SCALES[sel] != self.opts.ui_scale {
                self.opts.ui_scale = SCALES[sel];
                set_scale(ui.ctx(), self.opts.ui_scale);
            }
        }
        if !cfg!(any(target_os = "android", target_os = "ios")) {
        if let Some(cy) = self.row(ui, pg, "Window opacity", "Needs a compositor") {
            self.revert(ui, pg, |o, d| o.opacity = d.opacity);
            let labels = OPACITIES.map(|v| format!("{v}%"));
            let cur = OPACITIES.iter().position(|v| *v == self.opts.opacity).unwrap_or(0);
            let sel = dropdown(ui, &self.t, "opacity", right, cy, &labels.each_ref().map(String::as_str), cur);
            self.opts.opacity = OPACITIES[sel];
        }
        if let Some(cy) = self.row(ui, pg, "Custom title bar", "") {
            self.revert(ui, pg, |o, d| o.custom_titlebar = d.custom_titlebar);
            if toggle(ui, &self.t, "custom-titlebar", right, cy, &mut self.opts.custom_titlebar) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Decorations(!self.opts.custom_titlebar));
            }
        }
        }
    }
    #[allow(unused_variables)]
    fn general_startup(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        // Tray and autostart mean nothing on Android: the activity owns the one window.
        if !cfg!(any(target_os = "android", target_os = "ios")) {
        self.sec(ui, pg, "Startup");
        if let Some(cy) = self.row(ui, pg, "Keep playing in the tray", "When the window closes") {
            self.revert(ui, pg, |o, d| o.close_tray = d.close_tray);
            toggle(ui, &self.t, "close-tray", right, cy, &mut self.opts.close_tray);
        }
        if let Some(cy) = self.row(ui, pg, "Start minimized", "Hidden in the tray") {
            self.revert(ui, pg, |o, d| o.start_minimized = d.start_minimized);
            toggle(ui, &self.t, "start-min", right, cy, &mut self.opts.start_minimized);
        }
        if cfg!(target_os = "linux") {
            if let Some(cy) = self.row(ui, pg, "Launch on login", "") {
                self.revert(ui, pg, |o, d| o.autostart = d.autostart);
                if toggle(ui, &self.t, "autostart", right, cy, &mut self.opts.autostart) {
                    crate::tray::set_autostart(self.opts.autostart);
                }
            }
        }
        }
    }
    #[allow(unused_variables)]
    /// System / light / dark as three small window previews in the current accent.
    fn mode_tiles(&mut self, ui: &egui::Ui, body: Rect) {
        let t = self.t;
        // Phone: three tiles share the card's width.
        let w = if phone() { (body.width() - 24.) / 3. } else { 120. };
        for (i, name) in ["System", "Light", "Dark"].into_iter().enumerate() {
            let w0 = w;
            let r = Rect::from_min_size(pos2(body.min.x + i as f32 * (w + 12.), body.min.y), vec2(w, 72.));
            let hit = press(ui, ("mode", i), r);
            let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("mode-on", i)), self.opts.mode as usize == i, 0.18, ease_out);
            let p = ui.painter();
            // The window in the colours that mode would really use: library with its selected row, page card, player card.
            let draw = |p: &egui::Painter, dark: bool| {
                let th = self.theme_for(dark);
                let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(r.min + vec2(x * w0 / 120., y), vec2(w * w0 / 120., h));
                p.rect_filled(r, rad(12.), th.s0);
                p.rect_filled(at(8., 12., 22., 8.), rad(4.), th.axc);
                p.rect_filled(at(36., 12., 44., 52.), rad(8.), th.s1);
                p.rect_filled(at(86., 12., 26., 52.), rad(8.), th.s1);
                p.circle_filled(r.min + vec2(99. * w0 / 120., 50.), 5., th.ax);
            };
            match i {
                0 => {
                    let (l, rt) = (Rect::from_min_max(r.min, pos2(r.center().x, r.max.y)), Rect::from_min_max(pos2(r.center().x, r.min.y), r.max));
                    draw(&p.with_clip_rect(l), true);
                    draw(&p.with_clip_rect(rt), false);
                }
                _ => draw(p, i == 2),
            }
            p.rect_stroke(r, rad(12.), egui::Stroke::new(2., t.tf.gamma_multiply(0.4).lerp_to_gamma(t.ax, k.max(if hit.hovered() { 0.5 } else { 0. }))), egui::StrokeKind::Outside);
            p.text(pos2(r.min.x + 2., r.max.y + 14.), Align2::LEFT_CENTER, name, font_w(12., Weight::Medium), t.tm.lerp_to_gamma(t.tx, k));
            if hit.clicked() {
                self.opts.mode = i as u8;
            }
        }
    }

    fn quality_row(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        if let Some(cy) = self.row(ui, pg, "Audio quality", "") {
            const Q: [&str; 3] = ["AUTO", "LOW", "HIGH"];
            let cur = d.as_ref().ok().and_then(|d| Q.iter().position(|q| *q == d.audio_quality)).unwrap_or(0);
            let sel = segmented(ui, &self.t, "aq", right, cy, &["Auto", "Low", "High"], cur);
            if let (Ok(_), true) = (&d, sel != cur) {
                self.put(ui, json!({ "audioQuality": Q[sel] }), |d| d.audio_quality = Q[sel].into());
            }
            self.gate(ui, pg, cy, "aq", offline);
        }
    }
    #[allow(unused_variables)]
    fn playback_sound(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Sound");
        if pg.narrow {
            if let Some(_) = self.row(ui, pg, "Equalizer", "") {
                if on_row(ui, &self.t, "eq-open", &self.opts.eq_name(), self.t.tm, true, false) == Some(true) {
                    crate::phone::eq_ui::open(ui.ctx());
                }
            }
        }
        if let Some(cy) = self.row(ui, pg, "Advanced equalizer", "Ten bands, presets, effects") {
            let mut on = !self.opts.eq_simple();
            if toggle(ui, &self.t, "eq-mode", right, cy, &mut on) {
                self.opts.set_eq_simple(!on);
                self.pl.engine.set_eq(self.opts.eq_now());
            }
        }
        if let Some(cy) = self.row(ui, pg, "Output device", "") {
            self.revert(ui, pg, |o, d| o.output = d.output.clone());
            let label = if self.opts.output.is_empty() { "Default" } else { &self.opts.output };
            if picker_pill(ui, &self.t, "output-device", right, cy, label) {
                self.out_menu = !self.out_menu;
            }
            let names = crate::audio::output_names();
            let mut items = vec![Item::Check(0, "Default", self.opts.output.is_empty())];
            items.extend(names.iter().enumerate().map(|(i, n)| Item::Check(i + 1, n, *n == self.opts.output)));
            let pill = Rect::from_min_size(pos2(right - 200., cy - 16.), vec2(200., 32.));
            if let Some(i) = crate::menu::show(ui.ctx(), &self.t, "output-menu", &mut self.out_menu, pos2(right - 232., pill.max.y + 6.), pill, &items) {
                self.opts.output = if i == 0 { String::new() } else { names[i - 1].clone() };
                self.out_menu = false;
                self.set_output(ui.ctx());
            }
        }
        self.quality_row(ui, pg);
        self.sec(ui, pg, "Loudness");
        if let Some(cy) = self.row(ui, pg, "Normalize volume", "") {
            self.revert(ui, pg, |o, d| o.normalize = d.normalize);
            if toggle(ui, &self.t, "normalize", right, cy, &mut self.opts.normalize) {
                self.pl.engine.set_normalize(self.opts.normalize);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Loudness target", "") {
            self.revert(ui, pg, |o, d| o.target_lufs = d.target_lufs);
            let cur = LOUD.iter().position(|v| *v == self.opts.target_lufs).unwrap_or(1);
            let sel = segmented(ui, &self.t, "loudness", right, cy, &["Quiet", "Balanced", "Loud"], cur);
            if LOUD[sel] != self.opts.target_lufs {
                self.opts.target_lufs = LOUD[sel];
                self.pl.engine.set_target(LOUD[sel]);
            }
            self.gate(ui, pg, cy, "loudness", (!self.opts.normalize).then_some("Needs Normalize volume"));
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if let Some(cy) = self.row(ui, pg, "Independent volume", "Slider leaves device volume alone") {
            self.revert(ui, pg, |o, d| o.independent_volume = d.independent_volume);
            if toggle(ui, &self.t, "independent-volume", right, cy, &mut self.opts.independent_volume) {
                self.apply_volume();
            }
        }
    }
    #[allow(unused_variables)]
    fn playback_transitions(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Transitions");
        if let Some((card, body)) = self.block(ui, pg, "Crossfade", "Blend one song into the next", 130.) {
            self.revert(ui, pg, |o, d| o.crossfade = d.crossfade);
            let label = if self.opts.crossfade == 0 { "Off".into() } else { format!("{} s", self.opts.crossfade) };
            pill(ui.painter(), &self.t, card.max.x - 20., card.min.y + 33., &label, self.opts.crossfade > 0);
            crossfade_graph(ui, &self.t, Rect::from_min_size(body.min, vec2(body.width(), 70.)), self.opts.crossfade);
            let cy = body.min.y + 90.;
            if slider(ui, &self.t, "crossfade", body.min.x, body.max.x, cy, &mut self.opts.crossfade) {
                self.pl.engine.set_crossfade(self.opts.crossfade as f32);
            }
            let pad = if pg.narrow { 13. } else { 8. };
            for s in (0..=12).step_by(3) {
                let (x, lbl) = (body.min.x + pad + (body.width() - 2. * pad) * s as f32 / 12., if s == 0 { "Off".into() } else { format!("{s} s") });
                ui.painter().text(pos2(x, cy + 26.), Align2::CENTER_CENTER, lbl, font(11.), self.t.tf);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Gapless playback", "") {
            self.revert(ui, pg, |o, d| o.gapless = d.gapless);
            if toggle(ui, &self.t, "gapless", right, cy, &mut self.opts.gapless) {
                self.pl.engine.set_gapless(self.opts.gapless);
            }
            self.gate(ui, pg, cy, "gapless", (self.opts.crossfade > 0).then_some("Needs Crossfade off, which already joins songs"));
        }
    }
    #[allow(unused_variables)]
    fn playback_queue(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Queue");
        if let Some(cy) = self.row(ui, pg, "Start with Endless on", "Similar songs after the queue") {
            self.revert(ui, pg, |o, d| o.endless = d.endless);
            toggle(ui, &self.t, "endless", right, cy, &mut self.opts.endless);
        }
        if let Some(cy) = self.row(ui, pg, "Prevent duplicate songs", "In the queue") {
            self.revert(ui, pg, |o, d| o.no_dupes = d.no_dupes);
            if toggle(ui, &self.t, "no-dupes", right, cy, &mut self.opts.no_dupes) {
                self.pl.no_dupes = self.opts.no_dupes;
            }
        }
        if let Some(cy) = self.row(ui, pg, "Remember shuffle and repeat", "") {
            self.revert(ui, pg, |o, d| o.remember_modes = d.remember_modes);
            toggle(ui, &self.t, "remember-modes", right, cy, &mut self.opts.remember_modes);
        }
        if let Some(cy) = self.row(ui, pg, "Restore last queue", "") {
            self.revert(ui, pg, |o, d| o.restore_queue = d.restore_queue);
            toggle(ui, &self.t, "restore-queue", right, cy, &mut self.opts.restore_queue);
        }
        if let Some(cy) = self.row(ui, pg, "Skip songs that fail", "") {
            self.revert(ui, pg, |o, d| o.skip_on_error = d.skip_on_error);
            if toggle(ui, &self.t, "skip-on-error", right, cy, &mut self.opts.skip_on_error) {
                self.pl.skip_on_error = self.opts.skip_on_error;
            }
        }
        if let Some(cy) = self.row(ui, pg, "Add songs to the top of playlists", "") {
            self.revert(ui, pg, |o, d| o.add_top = d.add_top);
            if toggle(ui, &self.t, "add-top", right, cy, &mut self.opts.add_top) {
                crate::data::ADD_TOP.store(self.opts.add_top, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    #[allow(unused_variables)]
    fn playback_video(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Video");
        if let Some(cy) = self.row(ui, pg, "Play music videos by default", "") {
            self.revert(ui, pg, |o, d| o.video = d.video);
            toggle(ui, &self.t, "video", right, cy, &mut self.opts.video);
        }
        if let Some(cy) = self.row(ui, pg, "Default video quality", "") {
            self.revert(ui, pg, |o, d| o.video_h = d.video_h);
            let labels = VIDEO_HEIGHTS.map(|h| format!("{h}p"));
            let cur = VIDEO_HEIGHTS.iter().position(|h| *h == self.opts.video_h).unwrap_or(0);
            let sel = segmented(ui, &self.t, "video-h", right, cy, &labels.each_ref().map(String::as_str), cur);
            self.opts.video_h = VIDEO_HEIGHTS[sel];
        }
        if crate::phone::is_phone() {
            if let Some(cy) = self.row(ui, pg, "Picture-in-picture", "") {
                self.revert(ui, pg, |o, d| o.pip = d.pip);
                toggle(ui, &self.t, "pip", right, cy, &mut self.opts.pip);
            }
        }
    }
    #[allow(unused_variables)]
    fn playback_controls(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Controls");
        if let Some(cy) = self.row(ui, pg, "Seek step", "Arrow keys") {
            self.revert(ui, pg, |o, d| o.seek_step = d.seek_step);
            let cur = SEEK.iter().position(|s| *s == self.opts.seek_step).unwrap_or(0);
            let d = stepper(ui, &self.t, "seek-step", right, cy, &format!("{} s", SEEK[cur]), cur > 0, cur + 1 < SEEK.len());
            self.opts.seek_step = SEEK[(cur as i32 + d) as usize];
        }
        if let Some(cy) = self.row(ui, pg, "Progressive seek", "Repeats jump further") {
            self.revert(ui, pg, |o, d| o.progressive_seek = d.progressive_seek);
            toggle(ui, &self.t, "progressive-seek", right, cy, &mut self.opts.progressive_seek);
        }
        if let Some(cy) = self.row(ui, pg, "Volume step", "Ctrl + up/down") {
            self.revert(ui, pg, |o, d| o.vol_step = d.vol_step);
            let cur = VOL.iter().position(|s| *s == self.opts.vol_step).unwrap_or(0);
            let d = stepper(ui, &self.t, "vol-step", right, cy, &format!("{}%", VOL[cur]), cur > 0, cur + 1 < VOL.len());
            self.opts.vol_step = VOL[(cur as i32 + d) as usize];
        }
    }
    fn sleep_row(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        if let Some(cy) = self.row(ui, pg, "Sleep timer", &self.sleep.describe()) {
            const SLEEP: [&str; 5] = ["Off", "15 min", "30 min", "60 min", "End of song"];
            let sel = segmented(ui, &self.t, "sleep", right, cy, &SLEEP, self.sleep.slot());
            if sel != self.sleep.slot() {
                let song = self.pl.song().map(|s| (s.title.as_str(), s.artist.as_str()));
                if let Some(n) = crate::sleep::Sleep::pick(sel, song) {
                    self.sleep = n;
                }
            }
        }
    }
    #[allow(unused_variables)]
    fn playback_sleep(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "Sleep timer");
        self.sleep_row(ui, pg);
        if let Some(cy) = self.row(ui, pg, "Fade out before sleep", "Over the last 30 s") {
            self.revert(ui, pg, |o, d| o.sleep_fade = d.sleep_fade);
            toggle(ui, &self.t, "sleep-fade", right, cy, &mut self.opts.sleep_fade);
        }
        if let Some(cy) = self.row(ui, pg, "Extend by using the app", "Using the player adds time") {
            self.revert(ui, pg, |o, d| o.sleep_extend = d.sleep_extend);
            toggle(ui, &self.t, "sleep-extend", right, cy, &mut self.opts.sleep_extend);
        }
        if let Some(cy) = self.row(ui, pg, "Auto sleep timer", "Pauses at bedtime") {
            self.revert(ui, pg, |o, d| o.sleep_auto = d.sleep_auto);
            toggle(ui, &self.t, "sleep-auto", right, cy, &mut self.opts.sleep_auto);
        }
        let wk = self.opts.sleep_wk;
        let auto_off = (!self.opts.sleep_auto).then_some("Needs Auto sleep timer");
        if let Some(cy) = self.row(ui, pg, if wk { "Bedtime, Sunday to Thursday" } else { "Bedtime" }, "") {
            self.revert(ui, pg, |o, d| o.sleep_at = d.sleep_at);
            let d = stepper(ui, &self.t, "sleep-at", right, cy, &crate::sleep::hhmm(self.opts.sleep_at), true, true);
            self.opts.sleep_at = (self.opts.sleep_at as i32 + d * 15).rem_euclid(1440) as u16;
            self.gate(ui, pg, cy, "sleep-at", auto_off);
        }
        if let Some(cy) = self.row(ui, pg, "Different time on weekends", "Fri and Sat nights") {
            self.revert(ui, pg, |o, d| o.sleep_wk = d.sleep_wk);
            toggle(ui, &self.t, "sleep-wk", right, cy, &mut self.opts.sleep_wk);
            self.gate(ui, pg, cy, "sleep-wk", auto_off);
        }
        if let Some(cy) = self.row(ui, pg, "Bedtime, Friday and Saturday", "") {
            self.revert(ui, pg, |o, d| o.sleep_at_wk = d.sleep_at_wk);
            let d = stepper(ui, &self.t, "sleep-at-wk", right, cy, &crate::sleep::hhmm(self.opts.sleep_at_wk), true, true);
            self.opts.sleep_at_wk = (self.opts.sleep_at_wk as i32 + d * 15).rem_euclid(1440) as u16;
            self.gate(ui, pg, cy, "sleep-at-wk", auto_off.or((!self.opts.sleep_wk).then_some("Needs Different time on weekends")));
        }
        if self.opts.sleep_auto {
            let today = crate::sleep::night(chrono::Local::now().naive_local());
            for w in [false, true] {
                let Some(by) = crate::sleep::suggest(&self.opts, today, w).filter(|_| w == wk || !w) else { continue };
                let cur = if w { self.opts.sleep_at_wk } else { self.opts.sleep_at };
                let to = (cur + by) % 1440;
                let when = match (wk, w) {
                    (false, _) => "",
                    (true, false) => " on weekdays",
                    (true, true) => " on weekends",
                };
                if let Some(cy) = self.row(ui, pg, "Move bedtime later?", &format!("You often listen about {by} min past {}{when}", crate::sleep::hhmm(cur))) {
                    if button(ui, &self.t, if w { "sleep-move-wk" } else { "sleep-move" }, right, cy, &format!("Move to {}", crate::sleep::hhmm(to))) {
                        if w { self.opts.sleep_at_wk = to } else { self.opts.sleep_at = to }
                        crate::sleep::forget(&mut self.opts, w);
                    } else if button(ui, &self.t, if w { "sleep-keep-wk" } else { "sleep-keep" }, right - 130., cy, "Keep") {
                        crate::sleep::forget(&mut self.opts, w);
                    }
                }
            }
        }
    }
    /// The app icon, picked in a dialog (a sheet on phones).
    fn app_icon_section(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let phone_os = cfg!(any(target_os = "android", target_os = "ios"));
        self.sec(ui, pg, "App");
        let Some(cy) = self.row(ui, pg, "App icon", "") else { return };
        self.revert(ui, pg, |o, d| o.logo = d.logo);
        let (t, sel, id) = (self.t, (self.opts.logo as usize).min(crate::logo3d::NAMES.len() - 1), egui::Id::NULL.with("app-icon-open"));
        let was = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let mut open = was | picker_pill(ui, &t, "app-icon", pg.right(), cy, crate::logo3d::NAMES[sel]);
        // The chosen icon, just before its name.
        let at = if phone() {
            let [_, right, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
            pos2(right - 18. - text_w(ui.painter(), crate::logo3d::NAMES[sel], font_w(15., Weight::Medium)) - 22., (top + b) / 2.)
        } else {
            let pad = if crate::glass::liquid_on() { 43. } else { 18. };
            pos2(pg.right() - text_w(ui.painter(), crate::logo3d::NAMES[sel], font_w(13., Weight::Medium)) - pad - 24., cy)
        };
        ui.painter().image(app_icon_texture(ui.ctx(), sel as u8).id(), Rect::from_center_size(at, vec2(28., 28.)), Rect::from_min_max(egui::Pos2::ZERO, pos2(1., 1.)), Color32::WHITE);
        let hint = if cfg!(target_os = "android") {
            "Serafin closes to change its icon."
        } else if cfg!(target_os = "ios") {
            "Glass follows light and dark mode."
        } else {
            "You can drag the metal logo to turn it."
        };
        let mut hit = None;
        if phone() {
            crate::phone::sheet::sheet(ui.ctx(), &t, "app-icon", &mut open, |ui| {
                crate::phone::sheet::title(ui, &t, "App icon");
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), icon_grid_h()), egui::Sense::hover());
                hit = icon_grid(ui, &t, r, sel);
                ui.add_space(8.);
                crate::phone::sheet::message(ui, &t, hint, 13.);
            });
        } else if was {
            let closed = crate::modal::show(ui.ctx(), &t, "app-icon", 400., |c| {
                c.title(icon!("serafin"), "App icon");
                hit = icon_grid(c.ui, &t, Rect::from_min_size(pos2(c.l, c.y), vec2(c.w, icon_grid_h())), sel);
                c.y += icon_grid_h() + 12.;
                c.text(hint, false);
            });
            open &= !closed;
        }
        ui.data_mut(|d| d.insert_temp(id, open && hit.is_none()));
        if let Some(i) = hit {
            self.opts.logo = i as u8;
            // Switching the alias stops this process (its task came from the alias being disabled), so the choice
            // has to be on disk before the switch; the next start would otherwise read the old one back.
            #[cfg(target_os = "android")]
            crate::prefs_file::save(self);
            // On a computer the title bar does this when it sees the new logo.
            if phone_os {
                crate::logo3d::install_launcher_icon(i as u8);
            }
        }
    }

    #[allow(unused_variables)]
    fn lib_home(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Home");
        let before = self.opts.clone();
        for (key, title, desc) in [
            ("hide-recents", "Hide recently played", ""),
            ("hide-moods", "Hide moods and genres", ""),
            ("hide-top-picks", "Hide quick picks", ""),
            ("hide-shorts", "Hide Shorts", ""),
        ] {
            if let Some(cy) = self.row(ui, pg, title, desc) {
                self.revert(ui, pg, |o, d| match key {
                    "hide-recents" => o.hide_recents = d.hide_recents,
                    "hide-moods" => o.hide_moods = d.hide_moods,
                    "hide-top-picks" => o.hide_top_picks = d.hide_top_picks,
                    _ => o.hide_shorts = d.hide_shorts,
                });
                let o = &mut self.opts;
                let v = match key { "hide-recents" => &mut o.hide_recents, "hide-moods" => &mut o.hide_moods, "hide-top-picks" => &mut o.hide_top_picks, _ => &mut o.hide_shorts };
                toggle(ui, &self.t, key, right, cy, v);
            }
        }
        if self.opts != before {
            self.opts.apply_globals();
            self.data.home.reset();
        }
        if let Some(cy) = self.row(ui, pg, "Notify when Wrapped is ready", "Once a year, without a sound") {
            self.revert(ui, pg, |o, d| o.notify_events = d.notify_events);
            toggle(ui, &self.t, "notify-events", right, cy, &mut self.opts.notify_events);
        }
        if let Some(cy) = self.row(ui, pg, "Home layout", "") {
            if self.revert(ui, pg, |o, d| o.home_layout = d.home_layout) {
                self.data.home.reset();
            }
            let cur = self.opts.home_layout as usize;
            let sel = segmented(ui, &self.t, "home-layout", right, cy, &["Mixed shelves", "One section per source"], cur);
            if sel != cur {
                self.opts.home_layout = sel as u8;
                self.data.home.reset();
            }
        }
    }
    #[allow(unused_variables)]
    fn lib_search(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Search page");
        const KEYS: [&str; 4] = ["search-chips", "search-recents", "search-browse", "search-top-played"];
        fn field(o: &mut Opts, i: usize) -> &mut bool {
            [&mut o.search_chips, &mut o.search_recents, &mut o.search_browse, &mut o.search_top_played].into_iter().nth(i).unwrap()
        }
        for (i, (title, desc)) in [
            ("Filter chips", ""),
            ("Recent searches", ""),
            ("Browse", "Moods, genres, charts"),
            ("Most played", ""),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(cy) = self.row(ui, pg, title, desc) {
                self.revert(ui, pg, |o, d| *field(o, i) = *field(&mut d.clone(), i));
                toggle(ui, &self.t, KEYS[i], right, cy, field(&mut self.opts, i));
                self.gate(ui, pg, cy, KEYS[i], (KEYS[i] == "search-recents" && !self.opts.keep_search).then_some("Needs Remember searches"));
            }
        }
    }

    fn lib_filters(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Filters");
        let mut changed = false;
        for (key, title, desc) in [
            ("hide-explicit", "Hide explicit content", ""),
            ("video-songs", "Video songs", "Auto plays the song version when there is one"),
            ("music-only", "Hide podcasts", "No shows or episodes on Home or in search"),
        ] {
            if let Some(cy) = self.row(ui, pg, title, desc) {
                changed |= self.revert(ui, pg, |o, d| match key {
                    "hide-explicit" => o.hide_explicit = d.hide_explicit,
                    "video-songs" => (o.hide_video, o.swap_videos) = (d.hide_video, d.swap_videos),
                    _ => o.music_only = d.music_only,
                });
                if key == "video-songs" {
                    let cur = if self.opts.hide_video { 2 } else { self.opts.swap_videos as usize };
                    let sel = segmented(ui, &self.t, key, right, cy, &["Always", "Auto", "Never"], cur);
                    if sel != cur {
                        (self.opts.hide_video, self.opts.swap_videos) = (sel == 2, sel == 1);
                        changed = true;
                    }
                    continue;
                }
                let o = &mut self.opts;
                let v = if key == "hide-explicit" { &mut o.hide_explicit } else { &mut o.music_only };
                changed |= toggle(ui, &self.t, key, right, cy, v);
            }
        }
        if changed {
            self.opts.apply_globals();
            crate::data::HIDE_EXPLICIT.store(self.opts.hide_explicit, std::sync::atomic::Ordering::Relaxed);
            crate::data::set_video_songs(self.opts.hide_video, self.opts.swap_videos);
            self.data.refilter();
        }
        if let Some(cy) = self.row(ui, pg, "Unavailable items", "From offline sources") {
            self.revert(ui, pg, |o, d| o.hide_off = d.hide_off);
            self.opts.hide_off = segmented(ui, &self.t, "hide-off", right, cy, &["Gray out", "Hide"], self.opts.hide_off as usize) == 1;
        }
    }
    #[allow(unused_variables)]
    fn lib_sidebar(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Sidebar");
        if let Some(d) = self.engine_settings(ui.ctx()) {
            if let Some(cy) = self.row(ui, pg, "Liked songs", "Combined puts every account's likes in one list") {
                let cur = d.combine_likes as usize;
                let sel = segmented(ui, &self.t, "combine-likes", right, cy, &["Separate", "Combined"], cur);
                if sel != cur {
                    self.put(ui, json!({ "combineLikes": sel == 1 }), |d| d.combine_likes = sel == 1);
                }
            }
        }
        if let Some(cy) = self.row(ui, pg, "Show auto playlists", "Liked, Downloads, History") {
            self.revert(ui, pg, |o, d| o.auto_playlists = d.auto_playlists);
            toggle(ui, &self.t, "auto-playlists", right, cy, &mut self.opts.auto_playlists);
        }
    }
    #[allow(unused_variables)]
    fn lib_artist(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Artist page");
        for (key, title, desc) in [
            ("artist-banner", "Artist banner", ""),
            ("show-bio", "Artist description", ""),
            ("show-subs", "Subscriber count", ""),
            ("show-monthly", "Monthly listeners", ""),
        ] {
            if let Some(cy) = self.row(ui, pg, title, desc) {
                self.revert(ui, pg, |o, d| match key {
                    "artist-banner" => o.artist_banner = d.artist_banner,
                    "show-bio" => o.show_bio = d.show_bio,
                    "show-subs" => o.show_subs = d.show_subs,
                    _ => o.show_monthly = d.show_monthly,
                });
                let v = match key { "artist-banner" => &mut self.opts.artist_banner, "show-bio" => &mut self.opts.show_bio, "show-subs" => &mut self.opts.show_subs, _ => &mut self.opts.show_monthly };
                toggle(ui, &self.t, key, right, cy, v);
            }
        }
    }
    /// Language and country, which live in the daemon's settings.
    #[allow(unused_variables)]
    fn net_region(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let Ok(d) = self.daemon(ui) else { return };
        self.sec(ui, pg, "Language & region");
        let name = |list: &[Named], code: &str| if code == SYSTEM { "System default".into() } else { list.iter().find(|n| n.code == code).map_or(code.to_string(), |n| n.name.clone()) };
        for (i, (which, title, desc, cur, list)) in [
            (Pick::Language, "Content language", "", &d.content_language, &d.languages),
            (Pick::Country, "Content country", "", &d.content_country, &d.countries),
        ].into_iter().enumerate() {
            let Some(cy) = self.row(ui, pg, title, desc) else { continue };
            if picker_pill(ui, &self.t, ("pick", i), right, cy, &name(list, cur)) {
                self.settings_pick = Some(which);
            }
        }
    }
    #[allow(unused_variables)]
    fn net_proxy(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let Ok(d) = self.daemon(ui) else { return };
        self.sec(ui, pg, "Proxy");
        if let Some(cy) = self.row(ui, pg, "Use a proxy", "YouTube only") {
            let mut on = d.proxy.enabled;
            if toggle(ui, &self.t, "proxy", right, cy, &mut on) {
                self.put(ui, json!({ "proxy": { "enabled": on } }), |d| d.proxy.enabled = on);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Proxy type", "") {
            const KINDS: [&str; 2] = ["HTTP", "SOCKS"];
            let cur = KINDS.iter().position(|k| *k == d.proxy.r#type).unwrap_or(0);
            let sel = segmented(ui, &self.t, "proxy-type", right, cy, &KINDS, cur);
            if sel != cur {
                self.put(ui, json!({ "proxy": { "type": KINDS[sel] } }), |d| d.proxy.r#type = KINDS[sel].into());
            }
        }
        let mut buf = self.proxy_buf.take().unwrap_or_else(|| [d.proxy.url.clone(), d.proxy.username.clone(), d.proxy.password.clone()]);
        for (i, (key, title, desc, field, pw)) in [("url", "Proxy server", "host:port", &d.proxy.url, false), ("username", "Proxy username", "Leave empty if not needed", &d.proxy.username, false), ("password", "Proxy password", "", &d.proxy.password, true)].into_iter().enumerate() {
            let Some(cy) = self.row(ui, pg, title, desc) else { continue };
            if text_field(ui, &self.t, key, right, cy, &mut buf[i], pw) && buf[i] != *field {
                let v = buf[i].clone();
                self.put(ui, json!({ "proxy": { key: v } }), |d| match i {
                    0 => d.proxy.url = v,
                    1 => d.proxy.username = v,
                    _ => d.proxy.password = v,
                });
            }
        }
        self.proxy_buf = Some(buf);
    }
    fn lyrics(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Lyrics");
        if let Some(cy) = self.row(ui, pg, "Romanize Japanese", "") {
            self.revert(ui, pg, |o, d| o.romaji = d.romaji);
            if toggle(ui, &self.t, "romaji", right, cy, &mut self.opts.romaji) {
                self.pl.set_romaji(self.opts.romaji);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Pick the richest lyrics", "Asks every provider") {
            self.revert(ui, pg, |o, d| o.lyrics_best = d.lyrics_best);
            if toggle(ui, &self.t, "lyrics-best", right, cy, &mut self.opts.lyrics_best) {
                self.pl.set_lyrics_best(self.opts.lyrics_best);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Lyrics size", "") {
            self.revert(ui, pg, |o, d| o.lyrics_size = d.lyrics_size);
            let cur = LYR_SIZES.iter().position(|v| *v == self.opts.lyrics_size).unwrap_or(1);
            let sel = segmented(ui, &self.t, "lyrics-size", right, cy, &["Small", "Medium", "Large"], cur);
            self.opts.lyrics_size = LYR_SIZES[sel];
            self.pl.lyr_size = self.opts.lyrics_size as f32 / 100.;
        }
        if let Some(cy) = self.row(ui, pg, "Center lyrics", "") {
            self.revert(ui, pg, |o, d| o.lyrics_center = d.lyrics_center);
            toggle(ui, &self.t, "lyrics-center", right, cy, &mut self.opts.lyrics_center);
        }
        if let Some(cy) = self.row(ui, pg, "Auto-scroll lyrics", "") {
            self.revert(ui, pg, |o, d| o.lyrics_follow = d.lyrics_follow);
            toggle(ui, &self.t, "lyrics-follow", right, cy, &mut self.opts.lyrics_follow);
        }
        if let Some(cy) = self.row(ui, pg, "Tap to seek", "") {
            self.revert(ui, pg, |o, d| o.lyrics_tap_seek = d.lyrics_tap_seek);
            toggle(ui, &self.t, "lyrics-tap-seek", right, cy, &mut self.opts.lyrics_tap_seek);
        }
        let ctx = ui.ctx().clone();
        if let Some(Ok(list)) = self.sources.list(&ctx).filter(|_| pg.only.is_none()) {
            self.lyric_providers(ui, pg, &list);
        }
    }

    /// Lyric providers in priority order; a connected Jellyfin or Navidrome server is always asked first, so its row is fixed and dimmed without one.
    fn lyric_providers(&mut self, ui: &mut egui::Ui, pg: &mut Page, list: &[crate::sources::Source]) {
        let Ok(d) = self.daemon(ui) else { return };
        self.sec(ui, pg, "Asked in this order");
        let servers: Vec<&str> = list.iter().filter(|s| s.enabled && !s.builtin && !s.singleton).map(|s| s.name.as_str()).collect();
        let desc = if servers.is_empty() { "Add a Jellyfin or Navidrome server to use its lyrics".to_string() } else { format!("{} · always asked first", servers.join(", ")) };
        if let Some(cy) = self.row(ui, pg, "Your servers", &desc) {
            self.gate(ui, pg, cy, "lyr-servers", servers.is_empty().then_some("No server is connected"));
        }
        let items: Vec<Rank> = d.lyrics.order.iter().map(|name| Rank { id: name, title: name, desc: if name == "Spotify" { "Spotify songs only".into() } else { String::new() }, icon: None, on: d.lyrics.enabled.get(name).copied().unwrap_or(true), fixed: always_asked(name) }).collect();
        let act = self.ranked(ui, pg, "lyr", &items, |_, _, _, _| {});
        if let Some((i, on)) = act.toggled {
            let name = &d.lyrics.order[i];
            self.put(ui, json!({ "lyrics": { "enabled": { name: on } } }), |d| {
                d.lyrics.enabled.insert(name.clone(), on);
            });
        }
        if let Some((from, to)) = act.moved {
            let mut order = d.lyrics.order.clone();
            let name = order.remove(from);
            order.insert(to, name);
            self.put(ui, json!({ "lyrics": { "order": order } }), |d| d.lyrics.order = order.clone());
        }
    }

    /// Private session and history.
    #[allow(unused_variables)]
    fn privacy_history(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let d = self.daemon(ui);
        let offline = d.as_ref().err().map(|_| "The daemon isn't connected");
        self.sec(ui, pg, "History");
        // The phone has it in the list itself.
        let listed = pg.narrow && pg.q.is_empty();
        if let Some(cy) = (!listed).then(|| self.row(ui, pg, "Private session", "Pauses history and sharing")).flatten() {
            let mut on = self.private.is_some();
            if toggle(ui, &self.t, "private", right, cy, &mut on) {
                self.private = on.then(std::time::Instant::now);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Send listening history to YouTube", "Off also stops stats and sync") {
            let mut on = d.as_ref().map_or(false, |d| d.report_history);
            if toggle(ui, &self.t, "report-history", right, cy, &mut on) && d.is_ok() {
                self.put(ui, json!({ "reportHistory": on }), |d| d.report_history = on);
            }
            self.gate(ui, pg, cy, "report-history", offline);
        }
        if let Some(cy) = self.row(ui, pg, "Clear listening history", "Deletes your plays and stats") {
            if danger_button(ui, &self.t, "clear-history", right, cy, "Clear") {
                self.history_ask = true;
            }
        }
    }

    /// What the search page remembers.
    fn search_history(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Your searches");
        if let Some(cy) = self.row(ui, pg, "Remember searches", "") {
            self.revert(ui, pg, |o, d| o.keep_search = d.keep_search);
            if toggle(ui, &self.t, "keep-search", right, cy, &mut self.opts.keep_search) && !self.opts.keep_search {
                self.recents.clear();
            }
        }
        if let Some(cy) = self.row(ui, pg, "Clear search history", &format!("{} recent search{} saved", self.recents.len(), if self.recents.len() == 1 { "" } else { "es" })) {
            if danger_button(ui, &self.t, "clear-search", right, cy, "Clear") {
                self.recents.clear();
                crate::toast::info("Search history cleared");
            }
        }
    }
    #[allow(unused_variables)]
    fn sync_devices(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let st = crate::sync::status();
        let ago = st.last_sync.and_then(|t| t.elapsed().ok()).map(|d| match d.as_secs() / 60 {
            0 => "Synced just now".to_string(),
            m @ 1..=59 => format!("Synced {m} min ago"),
            m => format!("Synced {} h ago", m / 60),
        });
        let status = if st.error.as_deref().is_some_and(|e| !e.is_empty()) {
            "Can't reach the server, retrying".to_string()
        } else if st.peers == 0 {
            ago.map_or("Waiting for your other device".into(), |a| format!("{a} · other device offline"))
        } else {
            format!("{} · {} other device{} online", ago.unwrap_or("Syncing".into()), st.peers, if st.peers == 1 { "" } else { "s" })
        };
        if st.linked {
            self.sync_what(ui, pg);
            self.info(ui, pg, &status);
        }
        self.sec(ui, pg, "Devices");
        let cards = self.dev_cards();
        for d in if st.linked { crate::sync::known() } else { vec![] } {
            self.device_row(ui, pg, &d, cards.iter().find(|c| c.dev == d.dev));
        }
        let (title, desc) = if st.linked { ("Link another device", "Shows a code for it") } else { ("Link your devices", "Syncs history, settings and playback") };
        if let Some(cy) = self.art_row(ui, pg, (icon!("b-plus"), Color32::from_rgb(0xb9, 0xa6, 0x9c)), title, desc) {
            if button(ui, &self.t, "sync-link", right, cy, if st.linked { "Show code" } else { "Link" }) {
                self.link = Some(crate::link::Link::Show(crate::sync::new_code()));
            }
        }
        self.enter_code(ui, pg);
        // The phone has them a page further in, behind the Settings row.
        if !pg.narrow && pg.q.is_empty() {
            self.sync_which(ui, pg);
        }
        if st.linked {
            self.sec(ui, pg, "This device");
            if let Some(cy) = self.row(ui, pg, "Unlink this device", "Your data stays here") {
                if danger_button(ui, &self.t, "sync-unlink", right, cy, "Unlink") {
                    self.link = Some(crate::link::Link::Unlink);
                }
            }
        }
    }

    /// The other way to link, for a computer: the phone's Link sheet has its own paste field.
    fn enter_code(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        if crate::phone::is_phone() {
            return;
        }
        if let Some(cy) = self.art_row(ui, pg, (icon!("b-link"), Color32::from_rgb(0xb9, 0xa6, 0x9c)), "Enter a code", "Paste a code or link from your other device") {
            if button(ui, &self.t, "sync-enter", right, cy, "Enter") {
                self.link = Some(crate::link::Link::Enter(String::new()));
            }
        }
    }
    /// A row led by its own icon.
    fn art_row(&self, ui: &egui::Ui, pg: &mut Page, art: (&'static str, Color32), title: &str, desc: &str) -> Option<f32> {
        let pad = pg.pad;
        pg.pad += 48.;
        let row = self.row(ui, pg, title, desc);
        pg.pad = pad;
        if let Some(cy) = row {
            badge(ui, &self.t, pos2(pg.x0 + if pg.narrow { 34. } else { 37. }, cy), 34., art);
        }
        row
    }

    /// A linked device: what it is, when it was last here, playing on it and unlinking it. `card` while it can be played on.
    fn device_row(&mut self, ui: &mut egui::Ui, pg: &mut Page, d: &crate::sync::Known, card: Option<&crate::remote::Card>) {
        let (t, pc) = (self.t, d.kind != "phone");
        let what = if pc { "Computer" } else { "Phone" };
        let sub = if !self.devs.peers.iter().any(|p| p.dev == d.dev && p.online()) {
            let day = crate::data::day_label(d.seen, chrono::Local::now());
            match day.as_str() {
                "Today" | "Yesterday" => format!("{what}, last seen {}", day.to_lowercase()),
                _ => format!("{what}, last seen on {day}"),
            }
        } else if card.is_some_and(|c| c.playing) {
            format!("{what}, playing now")
        } else {
            format!("{what}, online now")
        };
        let art = if pc { (icon!("b-desktop"), Color32::from_rgb(0x8b, 0x7b, 0xff)) } else { (icon!("b-phone"), Color32::from_rgb(0x48, 0xc7, 0xd6)) };
        let Some(cy) = self.art_row(ui, pg, art, &d.name, &sub) else { return };
        let right = pg.right();
        let cut = glyph_button(ui, ("dev-unlink", &d.dev), pos2(if pg.narrow { pg.x1 - 28. } else { right - 12. }, cy), if pg.narrow { 48. } else { 32. }, icon!("linkbrk"), if pg.narrow { 20. } else { 17. }, t.tm);
        let clicked = cut.clicked() || pg.narrow && crate::phone::scroll::touch_hold_tap(ui, cut.rect).1;
        crate::tip::Tip::tip(cut, &t, "Unlink");
        if clicked {
            self.link = Some(crate::link::Link::Remove(d.clone()));
        }
        let mut took = 48.;
        if card.is_some_and(|c| !c.playing && !c.off) && (self.has_song() || self.pl.remote.is_some()) {
            let go = if pg.narrow {
                let f = font_w(15., Weight::Semi);
                let w = text_w(ui.painter(), "Play there", f.clone());
                let r = Rect::from_center_size(pos2(pg.x1 - 52. - w / 2. - 6., cy), vec2(w + 12., 48.));
                took += w + 18.;
                let hit = press(ui, ("dev-play", &d.dev), r);
                let k = held(ui, &hit);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "Play there", f, t.ax.gamma_multiply(1. - 0.4 * k));
                hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, r).1
            } else {
                button(ui, &t, &format!("dev-play-{}", d.dev), right - 40., cy, "Play there")
            };
            if go {
                self.play_on(ui.ctx(), Some(d.dev.clone()));
            }
        }
        if pg.narrow {
            ui.data_mut(|m| m.insert_temp(row_id().with(("took", d.name.as_str())), took));
        }
    }

    /// What the linked devices share, each with its switch.
    fn sync_what(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        use crate::sync;
        let right = pg.right();
        let (mut history, mut searches, mut settings, mut playback) = (sync::history_on(), sync::searches_on(), sync::settings_on(), sync::playback_on());
        self.sec(ui, pg, "Shared between them");
        if let Some(cy) = self.row(ui, pg, "Playback", "See and control what plays on the others") {
            if toggle(ui, &self.t, "sync-playback", right, cy, &mut playback) {
                sync::set_playback(playback);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Listening history", "Plays and stats") {
            if toggle(ui, &self.t, "sync-history", right, cy, &mut history) {
                sync::set_history(history);
            }
        }
        let mut lists = sync::playlists_on();
        if let Some(cy) = self.row(ui, pg, "Serafin playlists", "Playlists made in Serafin, and changes to them") {
            if toggle(ui, &self.t, "sync-playlists", right, cy, &mut lists) {
                sync::set_playlists(lists);
            }
        }
        if let Some(cy) = self.row(ui, pg, "Search history", "Recent searches") {
            if toggle(ui, &self.t, "sync-searches", right, cy, &mut searches) {
                sync::set_searches(searches);
            }
            self.gate(ui, pg, cy, "sync-searches", (!self.opts.keep_search).then_some("Needs Remember searches"));
        }
        let (all, off) = (crate::settings_sync::CATEGORIES.len(), sync::settings_skipped().len());
        let kinds = if off == 0 { "All kinds".to_string() } else { format!("{} of {all} kinds", all - off.min(all)) };
        if pg.narrow {
            if let Some(v) = self.feature_row(ui, pg, Tab::SyncWhat, "Settings", &kinds, Some(settings)) {
                sync::set_settings(v);
            }
        } else if let Some(cy) = self.row(ui, pg, "Settings", &kinds) {
            if toggle(ui, &self.t, "sync-settings", right, cy, &mut settings) {
                sync::set_settings(settings);
            }
        }
    }

    /// Which kinds of settings this device shares.
    fn sync_which(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        if !crate::sync::status().linked {
            return;
        }
        let (right, settings, skipped) = (pg.right(), crate::sync::settings_on(), crate::sync::settings_skipped());
        self.sec(ui, pg, Tab::SyncWhat.title());
        for (name, covers, _) in crate::settings_sync::CATEGORIES {
            if let Some(cy) = self.row(ui, pg, name, covers) {
                let mut on = !skipped.iter().any(|s| s == name);
                if toggle(ui, &self.t, name, right, cy, &mut on) {
                    crate::sync::set_category(name, on);
                }
                self.gate(ui, pg, cy, name, (!settings).then_some("Needs Settings, under Your devices"));
            }
        }
    }

    /// A row for a page that is one whole feature: on the phone its switch sits right on the row, the rest of which opens the
    /// page. The new value when it was switched. `on` is none while there is nothing to switch yet.
    fn feature_row(&mut self, ui: &mut egui::Ui, pg: &mut Page, tab: Tab, title: &str, desc: &str, on: Option<bool>) -> Option<bool> {
        let Some(mut v) = on.filter(|_| pg.narrow) else {
            self.link_row(ui, pg, tab, title, desc, on.map_or("Not connected", |b| if b { "On" } else { "Off" }));
            return None;
        };
        let cy = self.row(ui, pg, title, desc)?;
        let (t, right) = (self.t, pg.right());
        let [_, _, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
        if split_row(ui, &t, title, Rect::from_min_max(pos2(pg.x0, top), pos2(pg.x1, b)), right) {
            self.settings_enter(tab);
        }
        ui.data_mut(|d| d.insert_temp(row_id().with(("took", title)), SPLIT + 10.));
        let r = Rect::from_min_max(pos2(right - SPLIT, top), pos2(pg.x1, b));
        crate::phone::controls::switch_in_rect(ui, &t, ("feature", title), r, right, cy, &mut v).0.then_some(v)
    }

    /// How the linked devices list this one.
    fn device_name(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "This device");
        if let Some(cy) = self.row(ui, pg, "This device's name", "") {
            let id = ui.scope_id().with("sync-device-name");
            let mut buf = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(crate::sync::device_name);
            if text_field(ui, &self.t, "sync-device-name", right, cy, &mut buf, false) && buf.trim() != crate::sync::device_name() {
                crate::sync::set_device_name(&buf);
            }
            ui.data_mut(|d| d.insert_temp(id, buf));
        }
    }

    /// The one limit of the disk cache, what goes in it, and emptying it.
    fn st_cache(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Cache");
        let before = (self.opts.cache_mb, self.opts.cache_audio);
        if let Some(cy) = self.row(ui, pg, "Cache limit", "Audio, covers, pages and lyrics together") {
            self.revert(ui, pg, |o, d| o.cache_mb = d.cache_mb);
            let labels = ["256 MB", "512 MB", "1 GB", "2 GB", "5 GB"];
            let sel = segmented(ui, &self.t, "cache-mb", right, cy, &labels, CACHE.iter().position(|m| *m == self.opts.cache_mb).unwrap_or(usize::MAX));
            if let Some(mb) = CACHE.get(sel) {
                self.opts.cache_mb = *mb;
            }
        }
        if let Some(cy) = self.row(ui, pg, "Keep played audio", "Replays without downloading again") {
            self.revert(ui, pg, |o, d| o.cache_audio = d.cache_audio);
            toggle(ui, &self.t, "cache-audio", right, cy, &mut self.opts.cache_audio);
        }
        if before != (self.opts.cache_mb, self.opts.cache_audio) {
            crate::cache::set_limit(self.opts.cache_mb, self.opts.cache_audio);
        }
        if crate::cache::full() {
            let over = crate::cache::breakdown(ui.ctx()).map_or(0, |s| s.caches()).saturating_sub((self.opts.cache_mb as u64) << 20);
            if let Some(cy) = self.row(ui, pg, "Over the limit", "Nothing new is saved until you free up space") {
                if danger_button(ui, &self.t, "cache-prune", right, cy, &format!("Free up {}", bytes(over))) {
                    crate::cache::prune();
                }
            }
        }
        if let Some(cy) = self.row(ui, pg, "Clear cache", "Everything in it loads again when needed") {
            if button(ui, &self.t, "clear-cache-open", right, cy, "Choose…") {
                self.clear_ask = Some(ClearPick::default());
            }
        }
    }
    #[allow(unused_variables)]
    fn st_local(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Local music");
        let mut gone = None;
        let songs = crate::local::list();
        for (i, d) in self.opts.local_dirs.iter().enumerate() {
            let name = std::path::Path::new(d).file_name().and_then(|n| n.to_str()).unwrap_or(d);
            let n = songs.iter().filter(|t| std::path::Path::new(&t.id).starts_with(d)).count();
            let sub = if cfg!(any(target_os = "android", target_os = "ios")) { format!("{n} songs") } else { format!("{d} · {n} songs · read only") };
            if let Some(cy) = self.row(ui, pg, name, &sub) {
                if danger_button(ui, &self.t, &format!("local-remove-{i}"), right, cy, "Remove") {
                    gone = Some(i);
                }
            }
        }
        if let Some(i) = gone {
            self.opts.local_dirs.remove(i);
            crate::local::set_dirs(&self.opts.local_dirs);
        }
        let sub = if crate::local::scanning() { "Looking for music…" } else if cfg!(target_os = "ios") { "Serafin › Music in Files" } else { "Its songs join Local Music" };
        let mut picked = None;
        if let Some(cy) = self.row(ui, pg, "Add a folder", sub) {
            if button(ui, &self.t, "local-add", right, cy, "Add…") {
                // Android pauses the app under its picker and waits for the UI thread to say so: waiting here for the answer hangs both.
                #[cfg(target_os = "android")]
                {
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        *PICKED_DIR.lock().unwrap() = crate::android::pick("folder");
                        ctx.request_repaint();
                    });
                }
                #[cfg(not(target_os = "android"))]
                {
                    picked = rfd::FileDialog::new().set_title("Choose a music folder").pick_folder();
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            picked = PICKED_DIR.lock().unwrap().take();
        }
        if let Some(dir) = picked.and_then(|d| d.to_str().map(String::from)) {
            if !self.opts.local_dirs.contains(&dir) {
                self.opts.local_dirs.push(dir);
                crate::local::set_dirs(&self.opts.local_dirs);
            }
        }
        let none = self.opts.local_dirs.is_empty().then_some("Add a folder first");
        if let Some(cy) = self.row(ui, pg, "Include in library shuffle", "") {
            self.revert(ui, pg, |o, d| o.shuffle_local = d.shuffle_local);
            toggle(ui, &self.t, "local-shuffle", right, cy, &mut self.opts.shuffle_local);
            self.gate(ui, pg, cy, "local-shuffle", none);
        }
        if let Some(cy) = self.row(ui, pg, "Rescan", "") {
            if button(ui, &self.t, "local-rescan", right, cy, "Rescan") {
                crate::local::rescan();
            }
            self.gate(ui, pg, cy, "local-rescan", none);
        }
    }
    #[allow(unused_variables)]
    fn st_cover(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Memory");
        let (n, bytes) = crate::gfx::cover_usage(ui.ctx());
        if let Some(cy) = self.row(ui, pg, "Covers kept ready", &format!("{n} loaded now, {:.0} MB of memory", bytes as f64 / (1 << 20) as f64)) {
            self.revert(ui, pg, |o, d| o.image_cache = d.image_cache);
            let labels = ["48", "96", "192", "384"];
            let sel = segmented(ui, &self.t, "image-cache", right, cy, &labels, IMAGE_CACHE.iter().position(|m| *m == self.opts.image_cache).unwrap_or(usize::MAX));
            if let Some(v) = IMAGE_CACHE.get(sel).filter(|v| **v != self.opts.image_cache) {
                self.opts.image_cache = *v;
                crate::gfx::set_cover_limit(*v);
            }
        }
    }

    /// The "Clear cache" dialog: tick what to remove, then Clear or Cancel. A sheet on the phone.
    pub(crate) fn clear_modal(&mut self, ctx: &egui::Context) {
        use crate::phone::sheet;
        const ID: &str = "clear-cache";
        let phone = crate::phone::is_phone();
        let shown = if phone { crate::modal::kept(ctx, ID, self.clear_ask) } else { self.clear_ask };
        let Some(mut pick) = shown else { return };
        let b = crate::cache::breakdown(ctx);
        let s = b.unwrap_or_default();
        let size = |n: u64| if b.is_some() { bytes(n) } else { "…".into() };
        let info = [size(s.audio), size(s.covers), size(s.pages)];
        let t = self.t;
        let mut answer = None;
        let closed = if phone {
            let mut open = self.clear_ask.is_some();
            sheet::sheet(ctx, &t, ID, &mut open, |ui| {
                sheet::title(ui, &t, "Clear cache");
                sheet::message(ui, &t, "Choose what to remove.", 15.);
                for i in 0..3 {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
                    pick_row(ui, &t, i, r, CACHED[i], &info[i], &mut pick.0[i]);
                }
                answer = crate::modal::sheet_actions(ui, &t, "Clear", crate::modal::Kind::Danger, pick.0.iter().any(|b| *b));
            });
            !open
        } else {
            crate::modal::show(ctx, &t, ID, 380., |c| {
                c.title(icon!("mtrash"), "Clear cache");
                c.text("Choose what to remove.", true);
                for i in 0..3 {
                    let r = Rect::from_min_size(pos2(c.l - 8., c.y), vec2(c.w + 16., 44.));
                    pick_row(c.ui, &t, i, r, CACHED[i], &info[i], &mut pick.0[i]);
                    c.y += 44.;
                }
                c.y += 4.;
                answer = c.actions("Clear", crate::modal::Kind::Danger, pick.0.iter().any(|b| *b));
            })
        };
        // Already answered and only sliding away.
        if self.clear_ask.is_none() {
            return;
        }
        if answer == Some(true) {
            self.clear_picked(ctx, pick);
        }
        if answer.is_some() || closed {
            self.clear_ask = None;
        } else {
            self.clear_ask = Some(pick);
        }
    }

    fn clear_picked(&mut self, ctx: &egui::Context, pick: ClearPick) {
        let [audio, covers, pages] = pick.0;
        if audio {
            crate::cache::clear();
        }
        if covers {
            crate::gfx::clear_covers(ctx);
            crate::covers::clear_disk();
        }
        if pages {
            crate::cache::clear_pages_and_metadata();
            self.data.trim_caches();
            self.data.home.reset();
            self.data.explore.reset();
        }
        crate::cache::remeasure();
        crate::toast::info("Cache cleared");
    }

    /// Asks before the listening history goes: it is the user's own and can't be loaded again, unlike a cache.
    pub(crate) fn history_modal(&mut self, ctx: &egui::Context) {
        use crate::phone::sheet;
        const ID: &str = "clear-history";
        const TITLE: &str = "Clear listening history?";
        let phone = crate::phone::is_phone();
        if !self.history_ask && !(phone && sheet::visible(ctx, ID)) {
            return;
        }
        let text = if crate::sync::linked() && crate::sync::history_on() {
            "Your plays and stats will be deleted on all your linked devices. This can't be undone."
        } else {
            "Your plays and stats will be deleted from this device. This can't be undone."
        };
        let (t, mut open, mut answer) = (self.t, self.history_ask, None);
        if phone {
            sheet::sheet(ctx, &t, ID, &mut open, |ui| {
                sheet::title(ui, &t, TITLE);
                sheet::message(ui, &t, text, 15.);
                answer = crate::modal::sheet_actions(ui, &t, "Clear", crate::modal::Kind::Danger, true);
            });
        } else {
            open = !crate::modal::show(ctx, &t, ID, 340., |c| {
                c.title(icon!("mtrash"), TITLE);
                c.text(text, true);
                answer = c.actions("Clear", crate::modal::Kind::Danger, true);
            });
        }
        if self.history_ask && answer == Some(true) {
            match crate::sync::clear_plays() {
                Ok(()) => {
                    let _ = std::fs::remove_file(crate::backend::data_dir().join("pending-plays.tsv"));
                    self.data.history.reset();
                    crate::cache::invalidate_breakdown();
                    crate::toast::info("Listening history cleared");
                }
                Err(e) => crate::toast::error(e),
            }
        }
        self.history_ask = open && answer.is_none();
    }
    #[allow(unused_variables)]
    fn st_files(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        self.sec(ui, pg, "Files");
        #[cfg(target_os = "ios")]
        {
            if let Some(cy) = self.row(ui, pg, "Log file", "serafin.log, in the Files app") {
                if button(ui, &self.t, "open-log", right, cy, "Open") {
                    ui.ctx().open_url(egui::OpenUrl::same_tab(crate::ios::documents_url()));
                }
            }
        }
        #[cfg(not(target_os = "ios"))]
        for (key, title, path) in [("open-data", "Data folder", crate::backend::data_dir()), ("open-log", "Log file", crate::backend::log_path())] {
            if let Some(cy) = self.row(ui, pg, title, &path.display().to_string()) {
                if button(ui, &self.t, key, right, cy, "Open") {
                    ui.ctx().open_url(egui::OpenUrl::same_tab(format!("file://{}", path.display())));
                }
            }
        }
    }
    /// Storage at a glance: how full the cache is against its limit, split into its parts, then what no limit applies to.
    fn space(&self, ui: &egui::Ui, pg: &mut Page) {
        const ROW: f32 = 30.;
        if !Self::visible(pg, "Storage overview", "space used available free music audio cache limit album covers pages lyrics local downloads") {
            return;
        }
        let b = crate::cache::breakdown(ui.ctx());
        let s = b.unwrap_or_default();
        let sizes = [s.audio, s.covers, s.pages];
        let limit = (self.opts.cache_mb as u64) << 20;
        self.sec(ui, pg, "Storage");
        self.close(ui, pg);
        self.head(ui, pg);
        let (p, t) = (ui.painter(), self.t);
        let card = Rect::from_min_size(pos2(pg.x0, pg.y), vec2(pg.x1 - pg.x0, 20. + 34. + 18. + 12. + 16. + ROW * 6. + 22.));
        pg.rows += 1;
        pg.y = card.max.y + 22.;
        p.rect_filled(card, self.card_style(pg).0, self.card_style(pg).1);
        let inset = if pg.narrow { 16. } else { 20. };
        let (x0, x1) = (card.min.x + inset, card.max.x - inset);
        let (name, small) = if pg.narrow { (15., 13.) } else { (13., 13.) };
        let top = card.min.y + 20.;
        let big = p.text(pos2(x0, top), Align2::LEFT_TOP, if b.is_some() { bytes(s.caches()) } else { "…".into() }, font_w(28., Weight::Semi), t.tx);
        p.text(pos2(big.max.x + 8., big.max.y - 5.), Align2::LEFT_BOTTOM, format!("of {} cache limit", bytes(limit)), font(small), t.tm);
        let cols: [egui::Color32; 3] = std::array::from_fn(|i| crate::theme::oklch(if t.dark { 0.74 } else { 0.62 }, 0.14, t.hue + 64. * i as f32));
        let bar = Rect::from_min_max(pos2(x0, top + 34. + 18.), pos2(x1, top + 34. + 18. + 12.));
        p.rect_filled(bar, rad(6.), t.s3);
        for (i, (l, r)) in bar_parts(sizes, limit, bar.width()).into_iter().enumerate().filter(|(_, (l, r))| r > l) {
            let (cl, cr) = (6 * (l <= 0.) as u8, 6 * (r >= bar.width() - 0.5) as u8);
            p.rect_filled(Rect::from_min_max(pos2(bar.min.x + l, bar.min.y), pos2(bar.min.x + r, bar.max.y)), egui::CornerRadius { nw: cl, sw: cl, ne: cr, se: cr }, cols[i]);
            p.rect_filled(Rect::from_min_max(pos2(bar.min.x + r - 1., bar.min.y), pos2(bar.min.x + r + 1. - 2. * (cr > 0) as u8 as f32, bar.max.y)), 0., self.card_style(pg).1);
        }
        let size = |n: u64| if b.is_some() { bytes(n) } else { "–".into() };
        let mut cy = bar.max.y + 16. + ROW / 2.;
        for i in 0..3 {
            p.circle_filled(pos2(x0 + 5., cy), 5., cols[i]);
            p.text(pos2(x0 + 20., cy), Align2::LEFT_CENTER, CACHED[i], font(name), t.tx);
            p.text(pos2(x1, cy), Align2::RIGHT_CENTER, size(sizes[i]), font_w(name, Weight::Semi), t.tx);
            cy += ROW;
        }
        p.hline(x0..=x1, cy - ROW / 2. + 4., egui::Stroke::new(1., t.s3.gamma_multiply(0.6)));
        cy += 8.;
        for (what, n) in [("Downloads, not limited", s.downloads), ("Local music, not limited", s.local), ("Free on this drive", s.free)] {
            p.text(pos2(x0, cy), Align2::LEFT_CENTER, what, font(name), t.tm);
            p.text(pos2(x1, cy), Align2::RIGHT_CENTER, size(n), font_w(name, Weight::Semi), t.tm);
            cy += ROW;
        }
    }

    fn backup_path() -> std::path::PathBuf {
        crate::backend::data_dir().join("serafin-preferences.json")
    }

    /// Writes `opts` to the data folder, or reads them back and applies them like startup does.
    fn backup(&mut self, ui: &egui::Ui, pg: &mut Page) {
        let right = pg.right();
        let path = Self::backup_path();
        if let Some(cy) = self.row(ui, pg, "Export preferences", "To the data folder") {
            if button(ui, &self.t, "export-opts", right, cy, "Export") {
                match serde_json::to_string_pretty(&self.opts).map_err(|e| e.to_string()).and_then(|j| std::fs::write(&path, j).map_err(|e| e.to_string())) {
                    Ok(()) => crate::toast::info(format!("Preferences saved to {}", path.display())),
                    Err(e) => crate::toast::error(format!("Can't export preferences: {e}")),
                }
            }
        }
        if let Some(cy) = self.row(ui, pg, "Import preferences", "Replaces your settings") {
            if button(ui, &self.t, "import-opts", right, cy, "Import") {
                match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|j| serde_json::from_str::<Opts>(&j).map_err(|e| e.to_string())) {
                    Ok(o) => {
                        self.apply_opts(ui.ctx(), o);
                        crate::toast::info("Preferences imported");
                    }
                    Err(e) => crate::toast::error(format!("Can't import preferences: {e}")),
                }
            }
        }
    }

    /// Full-panel list for the Library tab's language or country; a pick closes it.
    pub(crate) fn picker(&mut self, ui: &mut egui::Ui, panel: Rect, which: Pick) {
        let Ok(d) = self.daemon(ui) else { return self.settings_pick = None };
        let (t, title, list, cur) = match which {
            Pick::Language => (self.t, "Content language", &d.languages, &d.content_language),
            Pick::Country => (self.t, "Content country", &d.countries, &d.content_country),
        };
        let b = Rect::from_center_size(pos2(panel.min.x + 36., panel.min.y + 28.), vec2(32., 32.));
        let hit = bar_button(ui, &t, "pick-back", b, icon!("back"), 18., Color32::TRANSPARENT);
        trunc(ui.painter(), pos2(b.max.x + 8., panel.min.y + 28.), panel.width() - 100., title, font_w(15., Weight::Semi), t.tx);
        if hit.clicked() {
            return self.settings_pick = None;
        }
        let sys = Named { code: SYSTEM.into(), name: "System default".into() };
        let rows = std::iter::once(&sys).chain(list.iter().filter(|n| n.code != SYSTEM)).collect::<Vec<_>>();
        let area = Rect::from_min_max(pos2(panel.min.x + 12., panel.min.y + 56.), pos2(panel.max.x - 12., panel.max.y - 8.));
        let mut lui = App::region(ui, area);
        lui.spacing_mut().item_spacing = vec2(0., 0.);
        let mut picked = None;
        ScrollArea::vertical().id_salt("settings-pick").auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show_rows(&mut lui, 36., rows.len(), |ui, range| {
            for n in &rows[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(area.width(), 36.), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(r, rad(8.), t.s3);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let on = n.code == *cur;
                trunc(ui.painter(), pos2(r.min.x + 12., r.center().y), r.width() - 56., &n.name, font_w(13., if on { Weight::Semi } else { Weight::Medium }), t.tx);
                if on {
                    icon(ui, icon!("check"), pos2(r.max.x - 20., r.center().y), 16., t.tx);
                }
                if resp.clicked() {
                    picked = Some(n.code.clone());
                }
            }
        });
        if let Some(code) = picked {
            self.settings_pick = None;
            match which {
                Pick::Language => self.put(ui, json!({ "contentLanguage": code }), |d| d.content_language = code.clone()),
                Pick::Country => self.put(ui, json!({ "contentCountry": code }), |d| d.content_country = code.clone()),
            }
        }
    }

    /// Music sources in priority order (drag the grip to reorder), their details when expanded, and the add form.
    fn accounts_page(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let list = match self.sources.list(&ctx) {
            None => return self.info(ui, pg, "Loading sources…"),
            Some(Err(e)) => return self.info(ui, pg, &format!("Couldn't load sources: {e}")),
            Some(Ok(l)) => l,
        };
        self.data.status.ensure(&ctx, crate::backend::status);
        let signed_in = match &*self.data.status.lock() {
            State::Ready(s) if s.youtube.logged_in => format!("Signed in as {}", s.youtube.user.as_ref().map_or("you", |u| u.name.as_str())),
            State::Ready(_) => "Not signed in".into(),
            _ => String::new(),
        };
        self.sec(ui, pg, "Sources");
        let items: Vec<Rank> = list.iter().map(|s| {
            // YouTube's connection detail is the account name, which the signed-in note already says.
            let mut shown = s.clone();
            if s.id == "yt" && !signed_in.is_empty() {
                shown.detail = None;
            }
            let mut desc = shown.line(self.sources.checking(&s.id));
            if s.id == "yt" && s.enabled && !signed_in.is_empty() {
                desc = if desc == "Connected" { signed_in.clone() } else { format!("{desc} · {signed_in}") };
            }
            let (mono, colour) = source_icons(&s.r#type);
            let icon = match (s.enabled, colour) {
                (true, Some(uri)) => (uri, egui::Color32::WHITE),
                (true, None) => (mono, t.tx),
                (false, _) => (mono, t.tm),
            };
            Rank { id: &s.id, title: &s.name, desc, icon: Some(icon), on: s.enabled, fixed: false }
        }).collect();
        let shown = (!pg.narrow && self.settings_tab == Tab::Source).then(|| self.sources.open.clone()).flatten();
        let act = self.ranked(ui, pg, "src", &items, |app, ui, pg, i| {
            if shown.as_deref() == Some(list[i].id.as_str()) {
                pg.pad += 34.;
                app.source_details(ui, pg, &list[i]);
                pg.pad -= 34.;
            }
        });
        // Rows change places by their height, which an open one does not have.
        if shown.is_some() && (act.dragging || act.clicked.is_some_and(|i| shown.as_deref() == Some(list[i].id.as_str()))) {
            self.settings_leave();
        } else if let Some(i) = act.clicked {
            let s = &list[i];
            self.sources.confirm = None;
            self.sources.open = Some(s.id.clone());
            self.settings_enter(Tab::Source);
            self.sources.edit = crate::sources::Edit { name: s.name.clone(), url: s.url.clone().unwrap_or_default(), user: s.username.clone().unwrap_or_default(), secret: String::new() };
        }
        if let Some((i, on)) = act.toggled {
            self.sources.patch(&ctx, &list[i].id, json!({ "enabled": on }), on, |s| s.enabled = on);
        }
        if let Some((from, to)) = act.moved {
            self.sources.reorder(&ctx, from, to);
        }
        self.info(ui, pg, "A song that is on several plays from the highest one.");
        self.sec(ui, pg, "Your own server");
        self.link_row(ui, pg, Tab::AddSource, "Add a server", "Navidrome or Jellyfin", "");
        if !pg.narrow && self.settings_tab == Tab::AddSource {
            self.add_source(ui, pg);
        }
        // The sign-in cards are laid out by `accounts_panel` with 16px of inset, so give it a rect 16px wider each side.
        if pg.q.is_empty() {
            self.close(ui, pg);
            let wide = Rect::from_min_max(pos2(pg.x0 - 16., pg.y), pos2(pg.x1 + 16., pg.y + 300.));
            pg.y += self.accounts_panel(ui, wide, pg.y - 16.);
        }
    }

    /// Which of the Google account's channels YouTube Music is used as.
    fn channel_row(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right, ctx) = (self.t, pg.right(), ui.ctx().clone());
        self.data.status.ensure(&ctx, crate::backend::status);
        let signed_in = matches!(&*self.data.status.lock(), State::Ready(s) if s.youtube.logged_in);
        if signed_in {
            self.data.channels.ensure(&ctx, || crate::backend::get("/youtube/channels"));
        }
        let Some(cy) = self.row(ui, pg, "Channel", "Whose library and history to use") else { return };
        let (list, why) = match &*self.data.channels.lock() {
            _ if !signed_in => (None, Some("Sign in first")),
            State::Ready(v) if v.len() > 1 => (Some(v.clone()), None),
            State::Ready(v) => (Some(v.clone()), Some("This account has one channel")),
            State::Failed(_) => (None, Some("Couldn't load your channels")),
            _ => (None, Some("Loading your channels")),
        };
        let list = list.as_deref().map_or(&[][..], |v| v.as_slice());
        let cur = list.iter().position(|c| c.selected).unwrap_or(0);
        let sel = channel_pick(ui, &t, right, cy, list, cur);
        if sel != cur && why.is_none() {
            self.data.pick_channel(&ctx, list[sel].id.clone());
        }
        self.gate(ui, pg, cy, "yt-channel", why);
    }

    /// The page of the source in `sources.open`.
    fn source_page(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let ctx = ui.ctx().clone();
        let Some(Ok(list)) = self.sources.list(&ctx) else { return };
        let Some(s) = list.iter().find(|s| self.sources.open.as_deref() == Some(s.id.as_str())) else {
            return self.info(ui, pg, "This source is gone.");
        };
        self.sec(ui, pg, "Source");
        self.source_details(ui, pg, s);
    }

    fn source_details(&mut self, ui: &mut egui::Ui, pg: &mut Page, s: &crate::sources::Source) {
        let (t, right, ctx) = (self.t, pg.right(), ui.ctx().clone());
        let server = !s.builtin && !s.singleton;
        let has = |c: &str| s.caps.iter().any(|x| x == c);
        let mut patch = None;
        if server {
            if let Some(cy) = self.row(ui, pg, "Name", "") {
                if text_field(ui, &t, "src-name", right, cy, &mut self.sources.edit.name, false) && !self.sources.edit.name.trim().is_empty() && self.sources.edit.name.trim() != s.name {
                    patch = Some(("name", self.sources.edit.name.trim().to_string(), false));
                }
            }
            for (key, title, pw) in [("url", "Server URL", false), ("username", "Username", false), ("secret", "Change password", true)] {
                let desc = if pw { "Leave empty to keep the current password" } else { "" };
                let Some(cy) = self.row(ui, pg, title, desc) else { continue };
                let buf = match key { "url" => &mut self.sources.edit.url, "username" => &mut self.sources.edit.user, _ => &mut self.sources.edit.secret };
                if text_field(ui, &t, key, right, cy, buf, pw) {
                    let v = buf.trim().to_string();
                    let old = if key == "url" { s.url.as_deref() } else { s.username.as_deref() }.unwrap_or_default();
                    if !v.is_empty() && (pw || v != old) {
                        patch = Some((key, v, true));
                        if pw {
                            buf.clear();
                        }
                    }
                }
            }
        }
        if let Some((key, v, retest)) = patch {
            self.sources.patch(&ctx, &s.id, json!({ key: v }), retest, |s| if key == "name" { s.name = v.clone() });
        }
        if s.id == "spotify" {
            let free = (!crate::spotify::premium()).then_some("Needs Spotify Premium");
            if let Some(cy) = self.row(ui, pg, "Spotify songs play from", "Spotify needs Premium") {
                if self.revert(ui, pg, |o, d| o.spotify_direct = d.spotify_direct) {
                    crate::spotify::set_direct(self.opts.spotify_direct);
                    self.data.reset_content();
                    self.pl.restream(ui.ctx());
                }
                let cur = (self.opts.spotify_direct && crate::spotify::premium()) as usize;
                let sel = segmented(ui, &self.t, "spsrc", right, cy, &["YouTube Music", "Spotify"], cur);
                if sel != cur {
                    self.opts.spotify_direct = sel == 1;
                    crate::spotify::set_direct(sel == 1);
                    self.data.reset_content();
                    self.pl.restream(ui.ctx());
                }
                self.gate(ui, pg, cy, "spsrc", free);
            }
            if let Some(cy) = self.row(ui, pg, "Spotify Connect", "Sends song titles to Spotify") {
                self.revert(ui, pg, |o, d| o.spotify_connect = d.spotify_connect);
                toggle(ui, &self.t, "spconnect", right, cy, &mut self.opts.spotify_connect);
                self.gate(ui, pg, cy, "spconnect", free);
            }
        }
        if s.id == "yt" {
            self.channel_row(ui, pg);
        }
        let src_off = (!s.enabled).then_some("Needs this source turned on");
        // Bandcamp has no likes to write to.
        if s.r#type != "bandcamp" {
            if let Some(cy) = self.row(ui, pg, "Likes", "Read only never changes the account") {
                let cur = s.likes_read_only as usize;
                let sel = segmented(ui, &t, "src-likes", right, cy, &["Sync", "Read only"], cur);
                if sel != cur {
                    let on = sel == 1;
                    self.sources.patch(&ctx, &s.id, json!({ "likesReadOnly": on }), false, |s| s.likes_read_only = on);
                }
                self.gate(ui, pg, cy, "src-likes", src_off);
            }
        }
        if has("home") {
            if let Some(cy) = self.row(ui, pg, "Show on Home", "") {
                let mut on = s.home;
                if toggle(ui, &t, &format!("src-home-{}", s.id), right, cy, &mut on) {
                    self.sources.patch(&ctx, &s.id, json!({ "home": on }), false, |s| s.home = on);
                }
                self.gate(ui, pg, cy, "src-home", src_off);
            }
        }
        if has("search") {
            if let Some(cy) = self.row(ui, pg, "Include in search", "") {
                let mut on = s.search;
                if toggle(ui, &t, &format!("src-search-{}", s.id), right, cy, &mut on) {
                    self.sources.patch(&ctx, &s.id, json!({ "search": on }), false, |s| s.search = on);
                }
                self.gate(ui, pg, cy, "src-search", src_off);
            }
        }
        if has("library") {
            if let Some(cy) = self.row(ui, pg, "Include in library shuffle", "") {
                let mut on = s.shuffle;
                if toggle(ui, &t, &format!("src-shuffle-{}", s.id), right, cy, &mut on) {
                    self.sources.patch(&ctx, &s.id, json!({ "shuffle": on }), false, |s| s.shuffle = on);
                }
                self.gate(ui, pg, cy, "src-shuffle", src_off);
            }
        }
        if server {
            if let Some(cy) = self.row(ui, pg, "Scrobble to Last.fm via", "") {
                let cur = (s.scrobble_via == "server") as usize;
                let sel = segmented(ui, &t, "src-via", right, cy, &["Serafin", "This server"], cur);
                if sel != cur {
                    let via = ["serafin", "server"][sel];
                    self.sources.patch(&ctx, &s.id, json!({ "scrobbleVia": via }), false, |s| s.scrobble_via = via.into());
                }
            }
        }
        if !s.builtin {
            if let Some(cy) = self.row(ui, pg, "Test connection", "") {
                if button(ui, &t, "src-test", right, cy, "Test") {
                    self.sources.test(&ctx, &s.id);
                }
            }
        }
        if server {
            if let Some(cy) = self.row(ui, pg, "Remove source", "") {
                let sure = self.sources.confirm.as_deref() == Some(s.id.as_str());
                if danger_button(ui, &t, "src-remove", right, cy, if sure { "Click again to remove" } else { "Remove" }) {
                    if sure {
                        self.sources.remove(&ctx, &s.id);
                        (self.sources.open, self.sources.confirm) = (None, None);
                    } else {
                        self.sources.confirm = Some(s.id.clone());
                    }
                }
            }
        }
    }

    /// The "Add a source" row and, once opened, its form.
    fn add_source(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right, ctx) = (self.t, pg.right(), ui.ctx().clone());
        if self.sources.take_added() {
            self.sources.form = Default::default();
            return self.settings_leave();
        }
        self.sec(ui, pg, "Server");
        let kind = self.sources.form.kind;
        if let Some(cy) = self.row(ui, pg, "Type", "") {
            let sel = segmented(ui, &t, "src-kind", right, cy, &["Navidrome", "Jellyfin"], kind);
            if sel != kind {
                self.sources.form.kind = sel;
                self.sources.clear_msg();
            }
        }
        let server = true;
        let fields: &[(&str, &str, bool)] = &[("src-f-url", "Server URL", false), ("src-f-user", "Username", false), ("src-f-pw", "Password", true)];
        for (key, title, pw) in fields {
            let Some(cy) = self.row(ui, pg, title, if !server { "Optional" } else { "" }) else { continue };
            let f = &mut self.sources.form;
            let buf = match *key { "src-f-url" => &mut f.url, "src-f-user" => &mut f.user, _ => &mut f.secret };
            text_field(ui, &t, key, right, cy, buf, *pw);
        }
        if let Some(cy) = self.row(ui, pg, "Name", "Optional") {
            text_field(ui, &t, "src-f-name", right, cy, &mut self.sources.form.name, false);
        }
        if server {
            if let Some(cy) = self.row(ui, pg, "Does this server already scrobble?", "") {
                self.sources.form.via = segmented(ui, &t, "src-f-via", right, cy, &["Serafin", "This server"], self.sources.form.via);
            }
        }
        let f = &self.sources.form;
        let ready = !server || [&f.url, &f.user, &f.secret].iter().all(|v| !v.trim().is_empty());
        let (busy, msg) = self.sources.form_state();
        let desc = if busy { "Testing…".to_string() } else { msg.as_ref().map(|m| m.1.clone()).unwrap_or_default() };
        if let Some(cy) = self.row(ui, pg, "Test connection", &desc) {
            let add_w = text_w(ui.painter(), "Add", font_w(13., Weight::Semi)) + 32.;
            if button(ui, &t, "src-f-test", right - add_w - 8., cy, "Test") && ready {
                self.sources.submit(&ctx, false);
            }
            if button(ui, &t, "src-f-add", right, cy, "Add") && ready {
                self.sources.submit(&ctx, true);
            }
        }
    }

    /// The sign-in row; returns why the rest can't be used while signed out.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn discord_account(&mut self, ui: &mut egui::Ui, pg: &mut Page) -> Option<&'static str> {
        let (t, right) = (self.t, pg.right());
        if self.discord.signed_in() {
            let name = self.discord.profile().map_or_else(|| "Signed in".into(), |p| format!("Signed in as {}", p.name));
            if let Some(cy) = self.row(ui, pg, "Discord account", &name) {
                if button(ui, &t, "dc-out", right, cy, "Sign out") {
                    self.discord.sign_out();
                }
            }
            return None;
        }
        let desc = self.discord.error().unwrap_or_else(|| "".into());
        if let Some(cy) = self.row(ui, pg, "Discord account", &desc) {
            if button(ui, &t, "dc-in", right, cy, "Sign in") {
                self.opts.discord = true;
                self.discord.sign_in(ui.ctx());
            }
        }
        Some("Sign in to Discord first")
    }

    fn discord_settings(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let t = self.t;
        let phone = cfg!(any(target_os = "android", target_os = "ios"));
        let off = (!self.opts.discord).then_some("Discord activity is off");
        self.sec(ui, pg, "Discord");
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let off = self.discord_account(ui, pg).or(off);
        // On the desktop page the switch is in the list of services at the top.
        if pg.narrow || !pg.q.is_empty() {
            if let Some(cy) = self.row(ui, pg, "Discord activity", "") {
                self.revert(ui, pg, |o, d| o.discord = d.discord);
                toggle(ui, &t, "discord", pg.right(), cy, &mut self.opts.discord);
            }
        }
        self.discord_preview(ui, pg);
        self.sec(ui, pg, "What it shows");
        if let Some(cy) = self.row(ui, pg, "Activity type", "") {
            self.revert(ui, pg, |o, d| o.discord_type = d.discord_type);
            self.opts.discord_type = segmented(ui, &t, "discord-type", pg.right(), cy, &["Listening", "Playing"], (self.opts.discord_type as usize).min(1)) as u8;
            self.gate(ui, pg, cy, "dc-type", off);
        }
        if let Some(cy) = self.row(ui, pg, "Status text", "In the member list") {
            self.revert(ui, pg, |o, d| o.discord_status = d.discord_status);
            self.opts.discord_status = segmented(ui, &t, "discord-status", pg.right(), cy, &["Track", "Artist", "Album", "Serafin"], (self.opts.discord_status as usize).min(3)) as u8;
            self.gate(ui, pg, cy, "dc-status", off);
        }
        if let Some(cy) = self.row(ui, pg, "Keep activity when paused", "") {
            self.revert(ui, pg, |o, d| o.discord_paused = d.discord_paused);
            toggle(ui, &t, "discord-paused", pg.right(), cy, &mut self.opts.discord_paused);
            self.gate(ui, pg, cy, "dc-paused", off.or(phone.then_some("On phones and tablets the song always clears when you pause")));
        }
        // Same list for both; the stored value is the index into `KINDS`, the screen order puts the song links first.
        const SHOW: [usize; 5] = [0, 3, 1, 2, 4];
        let names: Vec<&str> = SHOW.iter().map(|&k| crate::discord::KINDS[k]).collect();
        if let Some(cy) = self.row(ui, pg, "First button", "") {
            self.revert(ui, pg, |o, d| o.discord_link = d.discord_link);
            let sel = SHOW.iter().position(|&k| k == self.opts.discord_link as usize).unwrap_or(0);
            self.opts.discord_link = SHOW[dropdown(ui, &t, "discord-link", pg.right(), cy, &names, sel)] as u8;
            self.gate(ui, pg, cy, "dc-link", off);
        }
        if let Some(cy) = self.row(ui, pg, "Second button", "") {
            self.revert(ui, pg, |o, d| o.discord_link2 = d.discord_link2);
            let sel = SHOW.iter().position(|&k| k == self.opts.discord_link2 as usize).unwrap_or(0);
            self.opts.discord_link2 = SHOW[dropdown(ui, &t, "discord-link2", pg.right(), cy, &names, sel)] as u8;
            self.gate(ui, pg, cy, "dc-link2", off);
        }
    }

    /// What the page is about, at its top: each service with its switch, or the way to sign in to it.
    fn share_services(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right, ctx) = (self.t, pg.right(), ui.ctx().clone());
        self.sec(ui, pg, "Show what you play on");
        if let Some(cy) = self.row(ui, pg, "Discord", "Your song on your profile") {
            self.revert(ui, pg, |o, d| o.discord = d.discord);
            toggle(ui, &t, "discord", right, cy, &mut self.opts.discord);
        }
        if let (Some(c), Some(cy)) = (self.scrobbler.cfg(), self.row(ui, pg, "Last.fm", "Scrobbles what you play")) {
            let mut on = c.enabled;
            if self.scrobbler.waiting() {
                ui.painter().text(pos2(right, cy), Align2::RIGHT_CENTER, "Approve in your browser", font(12.), t.tm);
            } else if !c.logged_in {
                if button(ui, &t, "share-lfm", right, cy, "Sign in") {
                    if c.configured {
                        self.scrobbler.start_login(&ctx);
                    } else {
                        crate::toast::info("Add a Last.fm API key below first");
                    }
                }
            } else if toggle(ui, &t, "share-lfm-on", right, cy, &mut on) {
                self.scrobbler.set(&ctx, json!({ "enabled": on }), |c| c.enabled = on);
            }
        }
        if let (Some(c), Some(cy)) = (self.scrobbler.lb(), self.row(ui, pg, "ListenBrainz", "Submits what you play")) {
            let mut on = c.enabled;
            if self.scrobbler.lb_waiting() {
                ui.painter().text(pos2(right, cy), Align2::RIGHT_CENTER, "Approve in your browser", font(12.), t.tm);
            } else if !c.logged_in {
                if button(ui, &t, "share-lb", right, cy, "Sign in") {
                    if c.configured {
                        self.scrobbler.start_lb_login(&ctx);
                    } else {
                        crate::toast::info("No ListenBrainz client id: see listenbrainz.properties in the data folder");
                    }
                }
            } else if toggle(ui, &t, "share-lb-on", right, cy, &mut on) {
                self.scrobbler.lb_call(&ctx, "PUT", "/listenbrainz", json!({ "enabled": on }));
            }
        }
    }

    /// The activity as Discord draws it (its dark theme, whatever Serafin's): the member-list line, and the profile card with
    /// its header, cover, text lines, party size or progress bar, and buttons. Plays the current song, or a sample.
    fn discord_preview(&self, ui: &egui::Ui, pg: &mut Page) {
        let o = &self.opts;
        let song = self.pl.song();
        let (title, artist, album, thumb) = match song {
            Some(s) => (s.title.as_str(), s.artist.as_str(), s.album.as_str(), s.thumbnail.as_deref()),
            None => ("Midnight City", "M83", "Hurry Up, We're Dreaming", None),
        };
        let links = match song {
            Some(s) => crate::discord::buttons(o, s.source(), s.id(), s.vid(), artist, title),
            None => crate::discord::buttons(o, "yt", "", "x", artist, title),
        };
        let party = o.discord_party && self.party.room.is_some();
        let playing = o.discord_type == 1;
        let name = if o.discord_status == 2 && !album.is_empty() { album } else { "Serafin" };
        let card_h = 106. + if links.is_empty() { 0. } else { 4. + links.len() as f32 * 40. };
        let h = 8. + 64. + card_h + 14.;
        let Some((_, body)) = self.block(ui, pg, "Preview", "How friends see it", h) else { return };
        let (p, on) = (ui.painter(), if self.opts.discord { 1. } else { 0.45 });
        let a = |c: Color32| c.gamma_multiply(on);
        let (panel_bg, card_bg, white, muted, btn) = (a(Color32::from_rgb(43, 45, 49)), a(Color32::from_rgb(30, 31, 34)), a(Color32::from_rgb(242, 243, 245)), a(Color32::from_rgb(181, 186, 193)), a(Color32::from_rgb(78, 80, 88)));
        let w = body.width();
        let panel = Rect::from_min_size(body.min + vec2(0., 8.), vec2(w, h - 8.));
        p.rect_filled(panel, rad(10.), panel_bg);
        // Member list row: avatar, name, and the status line the setting picks.
        let m = panel.min + vec2(14., 14.);
        let me = self.discord.profile();
        let (uname, avatar) = me.as_ref().map_or(("You", None), |m| (m.name.as_str(), Some(m.avatar.as_str())));
        let ac = m + vec2(16., 16.);
        p.circle_filled(ac, 16., a(self.t.ax));
        p.text(ac, Align2::CENTER_CENTER, uname.chars().next().unwrap_or('Y').to_uppercase().to_string(), font_w(14., Weight::Bold), a(self.t.on_ax));
        if let Some(u) = avatar.filter(|_| on == 1.) {
            paint_cover(ui, u, Rect::from_center_size(ac, vec2(32., 32.)), rad(16.), Color32::WHITE);
        }
        let verb = if playing { "Playing" } else { "Listening to" };
        p.text(m + vec2(44., 8.), Align2::LEFT_CENTER, uname, font_w(14., Weight::Semi), white);
        trunc(p, m + vec2(44., 26.), w - 100., &format!("{verb} {}", crate::discord::status_text(o.discord_status, title, artist, album)), font(12.), muted);
        // The card.
        let card = Rect::from_min_size(pos2(panel.min.x + 12., panel.min.y + 64.), vec2(w - 24., card_h));
        p.rect_filled(card, rad(8.), card_bg);
        let c = card.min + vec2(12., 14.);
        p.text(c + vec2(0., 6.), Align2::LEFT_CENTER, format!("{verb} {name}"), font_w(12., Weight::Bold), muted);
        let img = Rect::from_min_size(c + vec2(0., 20.), vec2(60., 60.));
        p.rect_filled(img, rad(8.), a(self.t.axc));
        if thumb.is_none() || on < 1. {
            icon(ui, icon!("song"), img.center(), 26., a(self.t.ax));
        }
        if let Some(u) = thumb.filter(|_| on == 1.) {
            paint_cover(ui, u, img, rad(8.), Color32::WHITE);
        }
        let tx = img.max.x + 12.;
        let tw = card.max.x - 12. - tx;
        let n_party = self.party.room.as_ref().map_or(1, |r| r.members.iter().filter(|m| m.connected).count());
        let mut y = img.min.y + 9.;
        trunc(p, pos2(tx, y), tw, title, font_w(14., Weight::Bold), white);
        y += 17.;
        let who = if party && playing { format!("{artist} ({n_party} of {})", crate::party::MAX) } else { artist.to_string() };
        trunc(p, pos2(tx, y), tw, &who, font(13.), muted);
        y += 17.;
        if party {
            // In a party the playheads differ, so we send no end time and Discord shows elapsed time instead of a bar. A listening card has no room for the size, so it rides on the cover's text.
            let line = if playing { "0:42 elapsed".to_string() } else { format!("In a party ({n_party} of {})  ·  0:42 elapsed", crate::party::MAX) };
            trunc(p, pos2(tx, y), tw, &line, font(12.), muted);
        } else {
            p.text(pos2(tx, y), Align2::LEFT_CENTER, "0:42", font(11.), muted);
            let bar = Rect::from_min_max(pos2(tx + 28., y - 2.), pos2(tx + tw - 28., y + 2.));
            p.rect_filled(bar, rad(2.), btn);
            p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.min.x + bar.width() * 0.2, bar.max.y)), rad(2.), white);
            p.text(pos2(tx + tw, y), Align2::RIGHT_CENTER, "3:44", font(11.), muted);
        }
        let mut by = card.min.y + 20. + 60. + 14. + 12.;
        for (label, _) in &links {
            let r = Rect::from_min_size(pos2(card.min.x + 12., by), vec2(card.width() - 24., 32.));
            p.rect_filled(r, rad(4.), btn);
            p.text(r.center(), Align2::CENTER_CENTER, label, font_w(13., Weight::Semi), white);
            by += 40.;
        }
    }

    /// Desktop Accounts & sharing: who you are, what you sign in to, and who you listen with.
    fn tab_body(&mut self, ui: &mut egui::Ui, pg: &mut Page, tab: Tab) {
        // The window has no pages behind pages: their settings follow the page's own. A search lists each by itself.
        let flat = !pg.narrow && pg.q.is_empty();
        match tab {
            Tab::Me => {
                self.profile_settings(ui, pg);
                // Listed a second time, where there is room for it; a search finds them on their own pages.
                if flat {
                    self.sec(ui, pg, "Often changed");
                    self.often_rows(ui, pg);
                }
                self.privacy_history(ui, pg);
                self.device_name(ui, pg);
                if !pg.narrow {
                    return;
                }
                self.sec(ui, pg, "Show what you play on");
                if let Some(v) = self.feature_row(ui, pg, Tab::Discord, "Discord", "Your song on your profile", Some(self.opts.discord)) {
                    self.opts.discord = v;
                }
                let (fm, lb, ctx) = (self.scrobbler.cfg().filter(|c| c.logged_in).map(|c| c.enabled), self.scrobbler.lb().filter(|c| c.logged_in).map(|c| c.enabled), ui.ctx().clone());
                if let Some(v) = self.feature_row(ui, pg, Tab::LastFm, "Last.fm", "Scrobbles what you play", fm) {
                    self.scrobbler.set(&ctx, json!({ "enabled": v }), |c| c.enabled = v);
                }
                if let Some(v) = self.feature_row(ui, pg, Tab::ListenBrainz, "ListenBrainz", "Submits what you play", lb) {
                    self.scrobbler.lb_call(&ctx, "PUT", "/listenbrainz", json!({ "enabled": v }));
                }
            }
            Tab::Discord => {
                if flat {
                    self.share_services(ui, pg);
                }
                self.discord_settings(ui, pg);
                if flat {
                    self.lastfm(ui, pg);
                    self.listenbrainz(ui, pg);
                }
            }
            Tab::LastFm => self.lastfm(ui, pg),
            Tab::ListenBrainz => self.listenbrainz(ui, pg),
            Tab::Sound => self.playback_sound(ui, pg),
            Tab::Look => {
                self.appearance_theme(ui, pg);
                self.appearance_colour(ui, pg);
                self.appearance_glass(ui, pg);
                if !pg.narrow {
                    if flat {
                        self.appearance_density(ui, pg);
                    }
                    self.app_icon_section(ui, pg);
                    self.general_interface(ui, pg);
                    return self.theme_file(ui, pg);
                }
                self.sec(ui, pg, "More");
                self.link_row(ui, pg, Tab::Player, "Player", "Artwork, fullscreen", "");
                self.link_row(ui, pg, Tab::Visualizer, "Visualizer", "", crate::viz::STYLES[(self.opts.viz_style as usize).min(crate::viz::STYLES.len() - 1)]);
                self.link_row(ui, pg, Tab::Lists, "Lists & motion", "Row density, reduce motion", "");
                self.app_icon_section(ui, pg);
                self.general_interface(ui, pg);
                self.theme_file(ui, pg);
            }
            Tab::Player => {
                self.appearance_player(ui, pg);
                if flat {
                    self.appearance_visualizer(ui, pg);
                }
            }
            Tab::Visualizer => self.appearance_visualizer(ui, pg),
            Tab::Glass => self.glass_look(ui, pg),
            Tab::Lists => self.appearance_density(ui, pg),
            Tab::Playback => {
                if pg.narrow && pg.q.is_empty() {
                    let left = self.sleep.describe();
                    self.link_row(ui, pg, Tab::Sleep, "Sleep timer", &left, "");
                }
                self.playback_queue(ui, pg);
                self.playback_transitions(ui, pg);
                self.playback_video(ui, pg);
                self.playback_controls(ui, pg);
                // Last, being the longest; the overview has the timer itself.
                if flat {
                    self.playback_sleep(ui, pg);
                }
            }
            Tab::Sleep => self.playback_sleep(ui, pg),
            Tab::Lyrics => self.lyrics(ui, pg),
            Tab::Library => {
                self.lib_home(ui, pg);
                self.lib_filters(ui, pg);
                self.lib_sidebar(ui, pg);
                if flat {
                    self.lib_search(ui, pg);
                    self.search_history(ui, pg);
                    return self.lib_artist(ui, pg);
                } else if !pg.narrow {
                    return;
                }
                self.sec(ui, pg, "Pages");
                self.link_row(ui, pg, Tab::Search, "Search page", "", "");
                self.link_row(ui, pg, Tab::Artist, "Artist page", "", "");
            }
            Tab::Search => {
                self.lib_search(ui, pg);
                self.search_history(ui, pg);
            }
            Tab::Artist => self.lib_artist(ui, pg),
            Tab::Accounts => self.accounts_page(ui, pg),
            Tab::Source => self.source_page(ui, pg),
            Tab::AddSource => self.add_source(ui, pg),
            Tab::Devices => self.sync_devices(ui, pg),
            Tab::SyncWhat => self.sync_which(ui, pg),
            Tab::Party => self.party_page(ui, pg),
            Tab::Storage => {
                self.space(ui, pg);
                self.st_cache(ui, pg);
                self.st_cover(ui, pg);
                self.st_local(ui, pg);
                self.st_files(ui, pg);
            }
            Tab::General => {
                self.net_region(ui, pg);
                if let Err(e) = self.daemon(ui) {
                    self.info(ui, pg, &e);
                }
                self.general_startup(ui, pg);
                self.net_proxy(ui, pg);
                self.sec(ui, pg, "Backup & reset");
                self.backup(ui, pg);
                self.about_reset(ui, pg);
                if flat {
                    self.help(ui, pg);
                }
            }
            Tab::About => self.about(ui, pg),
            Tab::Keys => self.help(ui, pg),
            Tab::Import => {}
        }
    }

    /// Pictures of the services you are signed in to, which the profile picture can copy: (service, label, url).
    fn provider_pictures() -> Vec<(&'static str, &'static str, String)> {
        [("youtube", "YouTube Music"), ("spotify", "Spotify"), ("soundcloud", "SoundCloud"), ("lastfm", "Last.fm")]
            .into_iter()
            .filter_map(|(k, l)| Some((k, l, crate::backend::avatar_for(k, None)?)))
            .collect()
    }

    /// The name and picture friends see in parties. Tapping the picture opens a row of choices: a file, each signed-in
    /// service's own picture, and a red bin to remove it (a popover on desktop, a bottom sheet on phone).
    fn profile_settings(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        const DESC: &str = "Shown to friends in parties and on your other devices";
        if !Self::visible(pg, "Profile", "name picture avatar") && !Self::visible(pg, "Name", DESC) {
            return;
        }
        self.sec(ui, pg, "Profile");
        self.close(ui, pg);
        self.head(ui, pg);
        let (t, phone) = (self.t, pg.narrow);
        let (pad, r) = if phone { (16., 32.) } else { (20., 32.) };
        let pic = crate::profile::picture_uri();
        let card = Rect::from_min_size(pos2(pg.x0, pg.y), vec2(pg.x1 - pg.x0, pad * 2. + r * 2.));
        let (cr, fill) = self.card_style(pg);
        ui.painter().rect_filled(card, cr, fill);
        pg.rows += 1;
        pg.y = card.max.y + 22.;

        let c = pos2(card.min.x + pad + r, card.center().y);
        let name = Some(crate::profile::name()).filter(|n| !n.is_empty()).or_else(|| self.user_name());
        self.avatar(ui, pic.as_deref(), c, r, name.as_deref());
        let av = Rect::from_center_size(c, vec2(r * 2., r * 2.));
        let hit = press(ui, "profile-avatar", av);

        let x = c.x + r + 16.;
        let right = card.max.x - pad;
        let field = Rect::from_min_size(pos2(x, c.y - 26.), vec2((right - x).max(80.), 40.));
        let id = ui.scope_id().with("profile-name");
        ui.painter().rect_filled(field, round(12., 20.), t.s1);
        if ui.memory(|m| m.has_focus(id)) {
            focus_edge(ui.painter(), field, round(12., 20.), &t);
        }
        // Held only while typing and shared by both tabs that show the field, so neither goes stale nor loses an edit to a tab switch.
        let buf_id = egui::Id::unique("profile-name-buf");
        let typed = ui.data(|d| d.get_temp::<String>(buf_id));
        let typing = typed.is_some();
        let mut buf = typed.unwrap_or_else(crate::profile::name);
        let edit = field.shrink2(vec2(12., 0.));
        let te = ui.put(edit, egui::TextEdit::singleline(&mut buf).id(id).frame(egui::Frame::NONE).font(font_w(if phone { 17. } else { 16. }, Weight::Semi)).hint_text("Your name").align(Align2::LEFT_CENTER).desired_width(edit.width()));
        crate::phone::ime::bind(ui.ctx(), &te, &mut buf);
        if ui.memory(|m| m.has_focus(id)) {
            ui.data_mut(|d| d.insert_temp(buf_id, buf));
        } else if typing {
            crate::profile::save_name(&buf);
            ui.data_mut(|d| d.remove::<String>(buf_id));
        }
        trunc(ui.painter(), pos2(x + 2., field.max.y + 16.), (right - x).max(80.), "Friends see this in parties", font(12.), t.tm);

        enum Act {
            File,
            Copy(String),
            Remove,
        }
        let providers = Self::provider_pictures();
        let (sz, rose) = (if phone { 48. } else { 40. }, Color32::from_rgb(0xff, 0x9f, 0xb4));
        let strip = |ui: &mut egui::Ui| -> Option<Act> {
            let mut out = None;
            ui.spacing_mut().item_spacing.x = 10.;
            let chip = |ui: &mut egui::Ui, tip: &str, bg: Color32, draw: &dyn Fn(&egui::Ui, egui::Pos2)| {
                let (rc, resp) = ui.allocate_exact_size(vec2(sz, sz), Sense::click());
                let resp = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
                ui.painter().circle_filled(rc.center(), sz / 2., if resp.hovered() { bg.lerp_to_gamma(t.tx, 0.12) } else { bg });
                draw(ui, rc.center());
                resp.clicked()
            };
            if chip(ui, "Choose from files", t.s3, &|ui, ce| icon(ui, icon!("dir"), ce, 20., t.tx)) {
                out = Some(Act::File);
            }
            for (_, label, url) in &providers {
                if chip(ui, &format!("Use your {label} picture"), t.s3, &|ui, ce| self.avatar(ui, Some(url), ce, sz / 2., name.as_deref())) {
                    out = Some(Act::Copy(url.clone()));
                }
            }
            if pic.is_some() {
                let (rc, _) = ui.allocate_exact_size(vec2(1., sz * 0.6), Sense::hover());
                ui.painter().vline(rc.center().x, rc.y_range(), egui::Stroke::new(1., t.s3));
                if chip(ui, "Remove picture", t.s3.lerp_to_gamma(rose, 0.16), &|ui, ce| icon(ui, icon!("mtrash"), ce, 20., rose)) {
                    out = Some(Act::Remove);
                }
            }
            out
        };
        // Tells the avatar opens something.
        let badge = c + vec2(r * 0.74, r * 0.74);
        let p = ui.painter();
        p.circle_filled(badge, 12., fill);
        let base = if phone { t.s3 } else { t.s1 };
        p.circle_filled(badge, 10., if hit.hovered() { base.lerp_to_gamma(t.tx, 0.1) } else { base });
        let ink = if hit.hovered() { t.tx } else { t.tm };
        let (bx, by) = (badge.x, badge.y - 1.);
        p.line_segment([pos2(bx - 3.5, by - 1.5), pos2(bx, by + 2.)], egui::Stroke::new(1.8, ink));
        p.line_segment([pos2(bx, by + 2.), pos2(bx + 3.5, by - 1.5)], egui::Stroke::new(1.8, ink));

        let open_id = ui.scope_id().with("profile-pic-open");
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        let mut chosen = None;
        let ctx = ui.ctx().clone();
        if phone {
            if hit.clicked() {
                open = true;
            }
            crate::phone::sheet::sheet(&ctx, &t, "profile-pic", &mut open, |ui| {
                crate::phone::sheet::title(ui, &t, "Profile picture");
                ui.horizontal_wrapped(|ui| chosen = strip(ui));
                ui.add_space(8.);
            });
        } else {
            if hit.clicked() {
                open = !open;
            }
            let mut chips = vec![(0, None, icon!("dir"), "Choose from files".to_string(), false)];
            chips.extend(providers.iter().enumerate().map(|(i, (_, label, url))| (1 + i, Some(url.clone()), icon!("macct"), format!("Use your {label} picture"), false)));
            if pic.is_some() {
                chips.push((100, None, icon!("mtrash"), "Remove picture".into(), true));
            }
            let width = 12. + chips.len() as f32 * 48. + 4. + if pic.is_some() { 7. } else { 0. };
            let n = providers.len();
            chosen = crate::menu::show_sized(&ctx, &t, "profile-pic", &mut open, pos2(av.min.x, av.max.y + 8.), av, &[Item::Strip(chips)], width).map(|i| match i {
                0 => Act::File,
                100 => Act::Remove,
                i if i <= n => Act::Copy(providers[i - 1].2.clone()),
                _ => Act::Remove,
            });
        }
        if chosen.is_some() {
            open = false;
        }
        ui.data_mut(|d| d.insert_temp(open_id, open));
        match chosen {
            Some(Act::File) => {
                crate::profile::pick(&ctx);
            }
            Some(Act::Copy(url)) => {
                crate::profile::copy_from(&ctx, url);
            }
            Some(Act::Remove) => crate::profile::clear_avatar(),
            None => {}
        }
    }

    /// Listening party behaviour and its notifications.
    /// The party itself first, then what happens in yours, in anyone's, and when to be told.
    fn party_page(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right) = (self.t, pg.right());
        self.sec(ui, pg, "Listening party");
        let (title, desc, open) = match &self.party.room {
            Some(r) => {
                let n = r.members.iter().filter(|m| m.connected).count();
                let host = r.members.iter().find(|m| m.host).map_or("Someone", |m| m.name.as_str());
                let whose = if r.is_host() { "Your party".to_string() } else { format!("{host}'s party") };
                (whose, format!("{n} of {} listening", crate::party::MAX), "Open")
            }
            None => ("Listen together".to_string(), "Same song, same time, with friends".to_string(), "Start or join"),
        };
        if let Some(cy) = self.art_row(ui, pg, (icon!("b-party"), Color32::from_rgb(0xff, 0x6f, 0xae)), &title, &desc) {
            if button(ui, &t, "party-open", right, cy, open) {
                if crate::phone::is_phone() {
                    crate::phone::party_ui::open_room_sheet(self);
                } else {
                    self.settings_at = None;
                    self.party_open = Some(ui.input(|i| i.time));
                }
            }
        }
        self.sec(ui, pg, "Your parties");
        if let Some(cy) = self.row(ui, pg, "Let people in automatically", "Anyone with the link, without asking") {
            self.revert(ui, pg, |o, d| o.party_auto_accept = d.party_auto_accept);
            toggle(ui, &t, "party-auto", right, cy, &mut self.opts.party_auto_accept);
        }
        let phone = cfg!(any(target_os = "android", target_os = "ios"));
        let off = (!self.opts.discord).then_some("Discord activity is off");
        if let Some(cy) = self.row(ui, pg, "Show on Discord", "That you're in a party") {
            self.revert(ui, pg, |o, d| o.discord_party = d.discord_party);
            toggle(ui, &t, "discord-party", right, cy, &mut self.opts.discord_party);
            self.gate(ui, pg, cy, "dc-party", off);
        }
        if let Some(cy) = self.row(ui, pg, "Join from Discord", "Friends can ask to join there") {
            self.revert(ui, pg, |o, d| o.discord_join = d.discord_join);
            toggle(ui, &t, "discord-join", right, cy, &mut self.opts.discord_join);
            self.gate(ui, pg, cy, "dc-join", off.or(phone.then_some("Discord only offers joining from Serafin on a computer")).or((!self.opts.discord_party).then_some("Needs Show on Discord")).or((self.opts.discord_type == 0).then_some("Needs the Playing activity type, in the Discord settings")));
        }
        self.sec(ui, pg, "While you listen");
        if let Some(cy) = self.row(ui, pg, "Stay in sync automatically", "Catches up when you drift") {
            self.revert(ui, pg, |o, d| o.party_auto_sync = d.party_auto_sync);
            toggle(ui, &t, "party-sync", right, cy, &mut self.opts.party_auto_sync);
        }
        if let Some(cy) = self.row(ui, pg, "Fill in unavailable songs", "From your other sources") {
            self.revert(ui, pg, |o, d| o.party_fallback = d.party_fallback);
            toggle(ui, &t, "party-fallback", right, cy, &mut self.opts.party_fallback);
        }
        self.sec(ui, pg, "Notifications");
        if let Some(cy) = self.row(ui, pg, "Join requests", "") {
            self.revert(ui, pg, |o, d| o.notify_requests = d.notify_requests);
            toggle(ui, &t, "notify-requests", right, cy, &mut self.opts.notify_requests);
            self.gate(ui, pg, cy, "notify-requests", self.opts.party_auto_accept.then_some("People are let in automatically"));
        }
        if let Some(cy) = self.row(ui, pg, "People joining or leaving", "") {
            self.revert(ui, pg, |o, d| o.notify_people = d.notify_people);
            toggle(ui, &t, "notify-people", right, cy, &mut self.opts.notify_people);
        }
        if let Some(cy) = self.row(ui, pg, "The party ending", "") {
            self.revert(ui, pg, |o, d| o.notify_ended = d.notify_ended);
            toggle(ui, &t, "notify-ended", right, cy, &mut self.opts.notify_ended);
        }
        let silent = !(self.opts.notify_requests || self.opts.notify_people || self.opts.notify_ended);
        if let Some(cy) = self.row(ui, pg, "When to notify", "") {
            self.revert(ui, pg, |o, d| o.notify_background = d.notify_background);
            self.opts.notify_background = segmented(ui, &t, "notify-when", right, cy, &["Always", "In the background"], self.opts.notify_background as usize) == 1;
            self.gate(ui, pg, cy, "notify-when", silent.then_some("Needs a party notification turned on"));
        }
    }

    /// Under a sign-in waiting on the browser: the way in when no page opened.
    fn copy_link_row(&mut self, ui: &mut egui::Ui, pg: &mut Page, key: &str, url: &str) {
        let (t, right) = (self.t, pg.right());
        if let Some(cy) = self.row(ui, pg, "Page didn't open?", "Copy the link and open it in a browser") {
            if button(ui, &t, key, right, cy, "Copy link") {
                ui.ctx().copy_text(url.into());
                crate::toast::info("Link copied");
            }
        }
    }

    /// Last.fm: browser sign-in (the daemon keeps only the session key) and the scrobbling options.
    fn lastfm(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right) = (self.t, pg.right());
        let Some(c) = self.scrobbler.cfg() else {
            return self.info(ui, pg, "Connecting to the daemon…");
        };
        let ctx = ui.ctx().clone();
        self.sec(ui, pg, "Last.fm");
        if !c.logged_in {
            if self.scrobbler.waiting() {
                self.scrobbler.poll_login(&ctx, false);
                if let Some(cy) = self.row(ui, pg, "Waiting for approval", "Approve on Last.fm") {
                    if button(ui, &t, "lfm-done", right, cy, "I've approved it") {
                        self.scrobbler.poll_login(&ctx, true);
                    }
                }
                if let Some(url) = self.scrobbler.link() {
                    self.copy_link_row(ui, pg, "lfm-link", &url);
                }
                if let Some(cy) = self.row(ui, pg, "Cancel sign-in", "") {
                    if button(ui, &t, "lfm-cancel", right, cy, "Cancel") {
                        self.scrobbler.cancel_login();
                    }
                }
            } else {
                let listed = !pg.narrow && pg.q.is_empty();
                if let Some(cy) = (!listed).then(|| self.row(ui, pg, "Sign in", "")).flatten() {
                    if button(ui, &t, "lfm-sign-in", right, cy, "Sign in") {
                        if c.configured {
                            self.scrobbler.start_login(&ctx);
                        } else {
                            crate::toast::info("Add a Last.fm API key below first");
                        }
                    }
                }
                let mut buf = self.lfm_buf.take().unwrap_or_default();
                for (i, (key, title, pw)) in [("lfm-key", "API key", false), ("lfm-secret", "API secret", true)].into_iter().enumerate() {
                    if let Some(cy) = self.row(ui, pg, title, if i == 0 { "Your own Last.fm API account" } else { "" }) {
                        text_field(ui, &t, key, right, cy, &mut buf[i], pw);
                    }
                }
                let desc = if c.custom_key { "Using your own key" } else { "Using the built-in key" };
                if let Some(cy) = self.row(ui, pg, "Custom key", desc) {
                    let ready = !buf[0].trim().is_empty() && !buf[1].trim().is_empty();
                    let rm = c.custom_key && danger_button(ui, &t, "lfm-key-rm", right - 90., cy, "Remove");
                    if button(ui, &t, "lfm-key-save", right, cy, "Save") && ready {
                        self.scrobbler.set_key(&ctx, &buf[0], &buf[1]);
                        buf = Default::default();
                    }
                    if rm {
                        self.scrobbler.set_key(&ctx, "", "");
                    }
                }
                self.lfm_buf = Some(buf);
            }
            return;
        }
        let (pad, who) = (pg.pad, c.username.as_deref());
        pg.pad += 36.;
        let row = self.row(ui, pg, who.unwrap_or("Signed in"), "");
        pg.pad = pad;
        if let Some(cy) = row {
            let pic = crate::backend::avatar_for("lastfm", c.avatar_url.as_deref());
            self.avatar(ui, pic.as_deref(), pos2(pg.x0 + 20. + pad + 14., cy), 14., who);
            if danger_button(ui, &t, "lfm-sign-out", right, cy, "Sign out") {
                self.scrobbler.logout(&ctx);
            }
        }
        let toggles: [(&str, &str, &str, bool); 3] = [
            ("enabled", "Scrobble songs", "", c.enabled),
            ("nowPlaying", "Send now playing", "", c.now_playing),
            ("sendLikes", "Send likes", "", c.send_likes),
        ];
        for (i, (key, title, d, on)) in toggles.into_iter().enumerate() {
            // On the desktop page it is in the list at the top.
            if i == 0 && !pg.narrow && pg.q.is_empty() {
                continue;
            }
            let Some(cy) = self.row(ui, pg, title, d) else { continue };
            let mut v = on;
            if toggle(ui, &t, key, right, cy, &mut v) {
                self.scrobbler.set(&ctx, json!({ key: v }), |c| match i {
                    0 => c.enabled = v,
                    1 => c.now_playing = v,
                    _ => c.send_likes = v,
                });
            }
            self.gate(ui, pg, cy, key, (i > 0 && !c.enabled).then_some("Needs scrobbling turned on"));
        }
        // The play timer is shared with ListenBrainz.
        let idle = (!c.enabled && !self.scrobbler.lb().is_some_and(|l| l.logged_in && l.enabled)).then_some("Needs scrobbling turned on");
        if let Some(cy) = self.row(ui, pg, "Scrobble after", "") {
            const PCT: [f32; 4] = [0.3, 0.5, 0.7, 0.9];
            let cur = PCT.iter().position(|p| (p - c.delay_percent).abs() < 0.01).unwrap_or(usize::MAX);
            let sel = segmented(ui, &t, "lfm-pct", right, cy, &["30%", "50%", "70%", "90%"], cur);
            if sel != cur && sel < PCT.len() {
                self.scrobbler.set(&ctx, json!({ "delayPercent": PCT[sel] }), |c| c.delay_percent = PCT[sel]);
            }
            self.gate(ui, pg, cy, "lfm-pct", idle);
        }
        if let Some(cy) = self.row(ui, pg, "Or after at most", "For long songs") {
            const SECS: [u32; 4] = [60, 120, 180, 240];
            let cur = SECS.iter().position(|s| *s == c.delay_seconds).unwrap_or(usize::MAX);
            let sel = segmented(ui, &t, "lfm-secs", right, cy, &["1 min", "2 min", "3 min", "4 min"], cur);
            if sel != cur && sel < SECS.len() {
                self.scrobbler.set(&ctx, json!({ "delaySeconds": SECS[sel] }), |c| c.delay_seconds = SECS[sel]);
            }
            self.gate(ui, pg, cy, "lfm-secs", idle);
        }
        if let Some(cy) = self.row(ui, pg, "Minimum song length", "") {
            const MIN: [u32; 4] = [0, 30, 60, 120];
            let cur = MIN.iter().position(|s| *s == c.min_duration).unwrap_or(usize::MAX);
            let sel = segmented(ui, &t, "lfm-min", right, cy, &["Any", "30 s", "1 min", "2 min"], cur);
            if sel != cur && sel < MIN.len() {
                self.scrobbler.set(&ctx, json!({ "minDuration": MIN[sel] }), |c| c.min_duration = MIN[sel]);
            }
            self.gate(ui, pg, cy, "lfm-min", idle);
        }
    }

    /// ListenBrainz: MetaBrainz OAuth sign-in in the browser; the play timer is the Last.fm one.
    fn listenbrainz(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let (t, right) = (self.t, pg.right());
        let Some(c) = self.scrobbler.lb() else { return };
        let ctx = ui.ctx().clone();
        // On the desktop page signing in and the switch are in the list at the top.
        let listed = !pg.narrow && pg.q.is_empty();
        if listed && !c.logged_in && !self.scrobbler.lb_waiting() {
            return;
        }
        self.sec(ui, pg, "ListenBrainz");
        if !c.logged_in {
            if self.scrobbler.lb_waiting() {
                self.scrobbler.poll_lb_login(&ctx);
                if let Some(cy) = self.row(ui, pg, "Waiting for approval", "Approve on MetaBrainz") {
                    if button(ui, &t, "lb-cancel", right, cy, "Cancel") {
                        self.scrobbler.cancel_lb_login(&ctx);
                    }
                }
                if let Some(url) = self.scrobbler.lb_link() {
                    self.copy_link_row(ui, pg, "lb-link", &url);
                }
            } else if let Some(cy) = self.row(ui, pg, "Sign in", "") {
                if button(ui, &t, "lb-sign-in", right, cy, "Sign in") {
                    if c.configured {
                        self.scrobbler.start_lb_login(&ctx);
                    } else {
                        crate::toast::info("No ListenBrainz client id: see listenbrainz.properties in the data folder");
                    }
                }
            }
            return;
        }
        if let Some(cy) = self.row(ui, pg, c.username.as_deref().unwrap_or("Signed in"), "") {
            if danger_button(ui, &t, "lb-sign-out", right, cy, "Sign out") {
                self.scrobbler.lb_call(&ctx, "DELETE", "/listenbrainz/login", json!({}));
            }
        }
        let toggles = [("enabled", "lb-enabled", "Scrobble songs", "", c.enabled), ("nowPlaying", "lb-now", "Send now playing", "", c.now_playing)];
        for (key, id, title, d, on) in toggles {
            if listed && key == "enabled" {
                continue;
            }
            let Some(cy) = self.row(ui, pg, title, d) else { continue };
            let mut v = on;
            if toggle(ui, &t, id, right, cy, &mut v) {
                self.scrobbler.lb_call(&ctx, "PUT", "/listenbrainz", json!({ key: v }));
            }
            self.gate(ui, pg, cy, id, (key == "nowPlaying" && !c.enabled).then_some("Needs scrobbling turned on"));
        }
    }

    /// Keyboard shortcuts, then reset.
    /// Keyboard shortcuts, opened from the question mark at the end of the tab bar.
    fn help(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let t = self.t;
        let cols = if pg.x1 - pg.x0 < 560. { 1 } else { 2 };
        let per_col = SHORTCUTS.len().div_ceil(cols);
        self.sec(ui, pg, "Keyboard shortcuts");
        self.close(ui, pg);
        self.head(ui, pg);
        let p = ui.painter().clone();
        let panel = Rect::from_min_size(pos2(pg.x0, pg.y), vec2(pg.x1 - pg.x0, per_col as f32 * 40. + 16.));
        p.rect_filled(panel, round(16., 26.), t.s2);
        self.flash(ui, "Keyboard shortcuts", panel);
        let col_w = (panel.width() - 48. - 32. * (cols - 1) as f32) / cols as f32;
        for (i, (name, keys)) in SHORTCUTS.iter().enumerate() {
            let x = panel.min.x + 24. + (i / per_col) as f32 * (col_w + 32.);
            let cy = panel.min.y + 28. + (i % per_col) as f32 * 40.;
            trunc(&p, pos2(x, cy), col_w - 120., name, font(13.), t.tx);
            let mut right = x + col_w;
            for k in keys.iter().rev() {
                let w = text_w(&p, k, font_w(12., Weight::Medium)) + 16.;
                let chip = Rect::from_min_size(pos2(right - w.max(24.), cy - 12.), vec2(w.max(24.), 24.));
                p.rect_filled(chip, rad(8.), t.s3);
                p.text(chip.center(), Align2::CENTER_CENTER, k, font_w(12., Weight::Medium), t.tx);
                right = chip.min.x - 4.;
            }
        }
        pg.y = panel.max.y + 22.;
    }

    fn auto_update_row(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        if let Some(cy) = self.row(ui, pg, "Check automatically", "") {
            self.revert(ui, pg, |o, d| o.auto_update = d.auto_update);
            toggle(ui, &self.t, "auto-update", right, cy, &mut self.opts.auto_update);
        }
    }

    #[allow(unused_variables)]
    fn about_reset(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        let right = pg.right();
        if let Some(cy) = self.row(ui, pg, "Run setup again", "") {
            if button(ui, &self.t, "setup-again", right, cy, "Start") {
                self.setup_again(ui.ctx());
            }
        }
        if let Some(cy) = self.row(ui, pg, "Reset preferences", "Keeps sign-ins and proxy") {
            let id = ui.scope_id().with("reset-armed");
            let armed = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            if danger_button(ui, &self.t, "reset-opts", right, cy, if armed { "Click again to confirm" } else { "Reset" }) {
                if armed {
                    self.reset_opts(ui.ctx());
                    crate::toast::info("Preferences reset");
                }
                ui.data_mut(|d| d.insert_temp(id, !armed));
            }
        }
    }
    #[allow(unused_variables)]
    fn about(&mut self, ui: &mut egui::Ui, pg: &mut Page) {
        if pg.q.is_empty() {
            pg.y = self.about_hero(ui, (pg.x0, pg.x1), pg.y);
        }
        self.sec(ui, pg, "Updates");
        self.auto_update_row(ui, pg);
        self.close(ui, pg);
        if pg.q.is_empty() {
            pg.y = self.about_links(ui, (pg.x0, pg.x1), pg.y);
        }
    }

    /// Reopens the audio output on `opts.output` and carries the engine settings over.
    pub fn set_output(&mut self, ctx: &egui::Context) {
        let e = crate::audio::Engine::on(crate::tray::wake, &self.opts.output);
        self.apply_engine(ctx, e);
    }

    /// Android: reopens the audio output on a specific `AudioDeviceInfo` id without persisting it.
    #[cfg(target_os = "android")]
    pub fn set_output_id(&mut self, ctx: &egui::Context, id: Option<i32>) {
        let e = crate::audio::Engine::on_device_id(crate::tray::wake, id);
        self.apply_engine(ctx, e);
    }

    fn apply_engine(&mut self, ctx: &egui::Context, e: crate::audio::Engine) {
        e.set_volume(self.engine_volume() * self.fade());
        e.set_crossfade(self.opts.crossfade as f32);
        e.set_gapless(self.opts.gapless);
        e.set_normalize(self.opts.normalize);
        e.set_target(self.opts.target_lufs);
        e.set_eq(self.opts.eq_now());
        self.pl.swap_engine(ctx, e);
    }

    /// Defaults for every preference, pushed to the engine and filters the same way startup does.
    pub(crate) fn reset_opts(&mut self, ctx: &egui::Context) {
        self.apply_opts(ctx, Opts::default());
    }

    /// Makes `o` the preferences and pushes them to the engine and filters the same way startup does.
    pub fn apply_opts(&mut self, ctx: &egui::Context, mut o: Opts) {
        o.sanitize();
        if !o.keep_search {
            self.recents.clear();
        }
        self.pl.endless = o.endless;
        self.pl.no_dupes = o.no_dupes;
        crate::data::ADD_TOP.store(o.add_top, std::sync::atomic::Ordering::Relaxed);
        self.pl.skip_on_error = o.skip_on_error;
        self.pl.set_romaji(o.romaji);
        self.pl.lyr_size = o.lyrics_size as f32 / 100.;
        self.pl.set_lyrics_best(o.lyrics_best);
        crate::gfx::set_reduced_motion(o.reduce_motion);
        self.pl.engine.set_crossfade(o.crossfade as f32);
        self.pl.engine.set_gapless(o.gapless);
        self.pl.engine.set_normalize(o.normalize);
        self.pl.engine.set_target(o.target_lufs);
        self.pl.engine.set_eq(o.eq_now());
        crate::cache::set_limit(o.cache_mb, o.cache_audio);
        o.apply_globals();
        crate::data::HIDE_EXPLICIT.store(o.hide_explicit, std::sync::atomic::Ordering::Relaxed);
        crate::data::set_video_songs(o.hide_video, o.swap_videos);
        set_fonts(ctx, &o.font);
        set_scale(ctx, o.ui_scale);
        set_scroll_speed(ctx, o.scroll_speed);
        (self.video_on, self.video_h) = (o.video, if VIDEO_HEIGHTS.contains(&o.video_h) { o.video_h } else { VIDEO_HEIGHTS[0] });
        crate::tray::set_autostart(o.autostart);
        let swap = o.output != self.opts.output;
        #[cfg(target_os = "android")]
        let old_logo = self.opts.logo;
        self.opts = o;
        // Not a change made here (a synced or restored one): not to be counted by `often_tick`.
        self.often_seen = None;
        self.apply_volume();
        if swap {
            self.set_output(ctx);
        }
        self.data.refilter();
        self.reload_custom();
        // Only a change needs the switch, and only after the prefs are safe: it stops this process.
        #[cfg(target_os = "android")]
        if self.opts.logo != old_logo {
            crate::prefs_file::save(self);
            crate::logo3d::install_launcher_icon(self.opts.logo);
        }
    }
}

/// Applies the interface scale and keeps the window's minimum size at 800x560 points.
pub fn set_scale(ctx: &egui::Context, pct: u8) {
    let z = pct.clamp(50, 200) as f32 / 100.;
    ctx.set_zoom_factor(z);
    // The phone layout fills the window, so its window may stay as small as a small phone.
    let (w, h) = if crate::phone::is_phone() { (300., 400.) } else { (800., 560.) };
    // Setup keeps its window at one size.
    if crate::phone::is_phone() || !crate::onboarding::active() {
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(w * z, h * z)));
    }
}

/// Points per mouse-wheel notch (egui's own default is 40).
pub fn set_scroll_speed(ctx: &egui::Context, pts: u8) {
    ctx.options_mut(|o| o.input_options.line_scroll_speed = pts as f32);
}

fn nearest<T: Copy + Into<i32>>(v: T, of: &[T]) -> T {
    *of.iter().min_by_key(|x| ((**x).into() - v.into()).abs()).unwrap()
}

impl Opts {
    /// Snaps values that came from an old or hand-edited file onto what the page can show.
    /// Pushes the prefs that live in process-wide state (image cache size, hidden home shelves).
    pub fn apply_globals(&self) {
        crate::gfx::set_cover_limit(self.image_cache);
        crate::viz::set_fps(self.viz_fps);
        crate::gfx::CROP_VIDEOS.store(self.crop_videos || self.cover_style == 2, std::sync::atomic::Ordering::Relaxed);
        crate::glass::set_liquid(self.liquid_glass);
        #[cfg(target_os = "ios")]
        crate::ios::follow_system_look();
        #[cfg(not(target_os = "ios"))]
        crate::glass::set_look(self.glass_tint as f32 / 12., self.glass_blur as f32 / 6., self.glass_bend as f32 / 6., false, false);
        let m = [self.hide_recents, self.hide_moods, self.hide_top_picks, self.hide_shorts, self.music_only].iter().enumerate().fold(0, |m, (i, on)| m | (*on as u8) << i);
        crate::data::HOME_HIDE.store(m, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn sanitize(&mut self) {
        self.ui_scale = nearest(self.ui_scale, &SCALES);
        self.opacity = nearest(self.opacity, &OPACITIES);
        self.scroll_speed = nearest(self.scroll_speed, &SCROLL);
        self.lyrics_size = nearest(self.lyrics_size, &LYR_SIZES);
        self.target_lufs = nearest(self.target_lufs, &LOUD);
        self.eq.sanitize();
        self.eq_tone.sanitize();
        self.eq_presets.truncate(32);
        self.eq_presets.iter_mut().for_each(|(_, b)| *b = crate::eq::clamp_bands(*b));
        self.seek_step = nearest(self.seek_step, &SEEK);
        self.vol_step = nearest(self.vol_step, &VOL);
        self.image_cache = nearest(self.image_cache, &IMAGE_CACHE);
        // 0 was the audio cache's "Off".
        if self.cache_mb == 0 {
            (self.cache_mb, self.cache_audio) = (Opts::default().cache_mb, false);
        }
        self.cache_mb = nearest(self.cache_mb, &CACHE);
        self.crossfade = self.crossfade.min(12);
        self.sleep_at %= 1440;
        self.sleep_at_wk %= 1440;
        self.sleep_log.truncate(30);
        self.viz_style = self.viz_style.min(crate::viz::STYLES.len() as u8 - 1);
        self.mode = self.mode.min(2);
        if let Some(old) = self.accent.take() {
            // Blue came with the app, so with covers deciding it was never picked.
            self.colour = if old == 0 && self.colours == Some(Colours::Artwork) { 0 } else { [1, 0, 6, 5, 4, 4, 3, 2, 1, 7].get(old as usize).copied().unwrap_or(0) };
        }
        if let Some(old) = self.colours.take() {
            (self.music_colour, self.wallpaper, self.theme_file) = (matches!(old, Colours::Artwork | Colours::Custom), old == Colours::System, old == Colours::Custom);
        }
        self.theme_file |= self.custom;
        self.music_colour &= self.auto_theme;
        (self.custom, self.auto_theme) = (false, true);
        self.colour = self.colour.min(PRESETS.len() as u8 - 1);
    }
}

const LOUD: [i8; 3] = [-19, -14, -11];
const SEEK: [u8; 3] = [5, 10, 15];
const CACHE: [u16; 5] = [256, 512, 1024, 2048, 5120];
const IMAGE_CACHE: [u16; 4] = [48, 96, 192, 384];
const VOL: [u8; 3] = [2, 5, 10];

/// A corner radius: `solid`, or `glass` with liquid glass on, whose shapes are rounder and whose controls are capsules.
pub(crate) fn round(solid: f32, glass: f32) -> egui::CornerRadius {
    rad(if crate::glass::liquid_on() { glass } else { solid })
}

/// A round button in the window's title bar: glass, or an icon on `fill` that lights up under the pointer.
pub(crate) fn bar_button(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, r: Rect, ic: &'static str, size: f32, fill: Color32) -> egui::Response {
    if crate::glass::liquid_on() {
        return crate::liquid::desktop_icon_button(ui, t, key, r, ic, size, crate::liquid::MaterialKind::Regular, None, t.tx, true);
    }
    let hit = press(ui, key, r);
    ui.painter().circle_filled(r.center(), 16., if hit.hovered() { t.s3 } else { fill });
    icon(ui, ic, r.center(), size, t.tx);
    hit
}

/// Pill switch; true when clicked this frame.
/// Room for the switch of a row that also opens a page.
pub(crate) const SPLIT: f32 = 76.;

/// The part of the row `r` left of its switch, with a line between the two; true when tapped.
pub(crate) fn split_row(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, r: Rect, right: f32) -> bool {
    let x = right - SPLIT;
    let open = r.with_max_x(x);
    let hit = press(ui, ("settings-open", key), open);
    let k = held(ui, &hit);
    if k > 0.001 {
        ui.data_mut(|d| d.insert_temp(row_id().with("hl_color"), t.tx.gamma_multiply(0.08 * k)));
    }
    ui.painter().vline(x, (r.center().y - 14.)..=(r.center().y + 14.), egui::Stroke::new(1., t.s3));
    let tapped = hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, open).1;
    if tapped {
        crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
    }
    tapped
}

pub(crate) fn toggle(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, on: &mut bool) -> bool {
    if phone() {
        let [_, _, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
        let (x0, x1) = ui.data(|d| d.get_temp::<(f32, f32)>(row_id().with("card_x"))).unwrap_or_default();
        if top < b && x0 < x1 && cy >= top && cy <= b {
            let full_row = Rect::from_min_max(pos2(x0, top), pos2(x1, b));
            let (changed, hold) = crate::phone::controls::switch_in_rect(ui, t, ("settings", key), full_row, right, cy, on);
            if hold > 0.001 {
                ui.data_mut(|d| d.insert_temp(row_id().with("hl_color"), t.tx.gamma_multiply(0.08 * hold)));
            }
            return changed;
        }
        return crate::phone::controls::switch(ui, t, ("settings", key), right, cy, on);
    }
    if crate::glass::liquid_on() {
        return crate::liquid::switch_desktop(ui, t, ("settings", key), right, cy, on);
    }
    let r = Rect::from_min_size(pos2(right - 40., cy - 12.), vec2(40., 24.));
    let hit = press(ui, ("settings", key), r);
    let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("settings-sw", key)), *on, 0.15, ease_out);
    let p = ui.painter();
    p.rect_filled(r, rad(12.), t.s3.lerp_to_gamma(t.ax, k));
    p.circle_filled(pos2(r.min.x + 12. + 16. * k, cy), 8., t.tm.lerp_to_gamma(t.on_ax, k));
    if hit.clicked() {
        *on = !*on;
    }
    hit.clicked()
}

/// The app colours in a row, `cur` ringed; the one clicked. They end at `right`, or span the phone's row under its title.
fn swatches(ui: &egui::Ui, t: &crate::theme::Theme, right: f32, cy: f32, cur: Option<usize>) -> Option<usize> {
    let (n, mut out) = (PRESETS.len(), None);
    let (row, d) = if phone() { (under(ui, 44.), 34.) } else { (Rect::from_min_max(pos2(right - (n as f32 * 40. - 10.), cy - 20.), pos2(right, cy + 20.)), 28.) };
    if !phone() {
        // As in `segmented`, so the row's text keeps clear.
        let id = row_id().with(("wide", row_title(ui).as_str()));
        ui.data_mut(|m| m.insert_temp(id, row.width()));
    }
    let d = f32::min(d, row.width() / n as f32 - 6.);
    let step = (row.width() - d) / (n - 1) as f32;
    for (i, (name, ..)) in PRESETS.iter().enumerate() {
        let c = pos2(row.min.x + d / 2. + i as f32 * step, row.center().y);
        let hit = press(ui, ("colour", i), Rect::from_center_size(c, vec2(step.min(44.), row.height())));
        let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("colour-on", i)), cur == Some(i), 0.18, ease_out);
        let col = crate::theme::Theme::preset(i as u8, true).ax;
        let p = ui.painter();
        p.circle_filled(c, d / 2. * (1. - 0.08 * held(ui, &hit)), col);
        p.circle_stroke(c, d / 2. + 1. + 3. * k, egui::Stroke::new(2., col.gamma_multiply(k)));
        if hit.clicked() {
            out = Some(i);
        }
        hit.tip(t, name);
    }
    out
}

/// Opens `theme.toml` in an editor.
fn open_theme(ctx: &egui::Context) {
    let path = crate::theme::ensure_file();
    #[cfg(target_os = "android")]
    if !crate::android::open_theme(&path) {
        crate::toast::info("No app on this phone can open text files");
    }
    #[cfg(target_os = "ios")]
    ctx.open_url(egui::OpenUrl::same_tab(crate::ios::documents_url()));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    ctx.open_url(egui::OpenUrl::same_tab(format!("file://{}", path.display())));
    let _ = (ctx, path);
}

/// The parts of the disk cache.
const CACHED: [&str; 3] = ["Audio", "Album covers", "Pages & lyrics"];

/// Which of `CACHED` the "Clear cache" dialog has ticked.
#[derive(Clone, Copy)]
pub(crate) struct ClearPick(pub [bool; 3]);

impl Default for ClearPick {
    fn default() -> Self {
        ClearPick([true; 3])
    }
}

/// Where each of `sizes` begins and ends in a bar `w` wide that stands for `limit`, or for all of them where they are over it.
/// A part there is anything of stays wide enough to see.
fn bar_parts(sizes: [u64; 3], limit: u64, w: f32) -> [(f32, f32); 3] {
    const MIN: f32 = 4.;
    let n = sizes.iter().filter(|s| **s > 0).count() as f32;
    let full = limit.max(sizes.iter().sum()).max(1) as f32;
    let mut x = 0.;
    sizes.map(|s| {
        let l = x;
        if s > 0 {
            x += MIN + (w - MIN * n) * s as f32 / full;
        }
        (l, x)
    })
}

/// A checkbox row of the "Clear cache" dialog: its name on the left, what it holds on the right.
fn pick_row(ui: &mut egui::Ui, t: &crate::theme::Theme, i: usize, r: Rect, name: &str, info: &str, on: &mut bool) {
    let hit = press(ui, ("clear-pick", i), r);
    if hit.clicked() {
        *on = !*on;
    }
    let p = ui.painter().clone();
    if hit.hovered() {
        hover_fill(ui, r, 10., t, t.tx.gamma_multiply(0.06));
    }
    let bx = Rect::from_center_size(pos2(r.min.x + 22., r.center().y), vec2(20., 20.));
    if *on {
        p.rect_filled(bx, rad(6.), t.ax);
        icon(ui, icon!("check"), bx.center(), 14., t.on_ax);
    } else {
        p.rect_stroke(bx, rad(6.), egui::Stroke::new(1.5, t.tf), egui::StrokeKind::Inside);
    }
    let sw = p.text(pos2(r.max.x - 14., r.center().y), Align2::RIGHT_CENTER, info, font(13.), t.tm).width();
    trunc(&p, pos2(bx.max.x + 14., r.center().y), r.width() - 70. - sw, name, font_w(15., Weight::Medium), t.tx);
}

/// Pill button at the right edge; true on press.
fn button(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, text: &str) -> bool {
    pill_button(ui, t, key, right, cy, text, false)
}

/// Like `button` but fires on release, for actions that throw something away.
fn danger_button(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, text: &str) -> bool {
    pill_button(ui, t, key, right, cy, text, true)
}

fn pill_button(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, text: &str, on_release: bool) -> bool {
    if phone() {
        let ink = if on_release { if t.dark { Color32::from_rgb(0xff, 0x8a, 0x80) } else { Color32::from_rgb(0xc6, 0x28, 0x28) } } else { t.ax };
        if let Some(hit) = on_row(ui, t, ("settings", key), text, ink, false, on_release) {
            return hit;
        }
        let r = under(ui, 48.);
        let hit = press(ui, ("settings", key), r);
        let k = held(ui, &hit);
        let m = mark(ui);
        let (fill, fg) = if on_release {
            let rose = Color32::from_rgb(0xff, 0x9f, 0xb4);
            (t.s3.lerp_to_gamma(rose, 0.14 + 0.08 * k), rose)
        } else {
            (t.s3.lerp_to_gamma(t.tx, 0.10 * k), t.tx)
        };
        ui.painter().rect_filled(r, rad(24.), fill);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font_w(15., Weight::Semi), fg);
        squish(ui, m, r.center(), 1. - 0.015 * k);
        let clicked = hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, hit.rect).1;
        if clicked {
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
        }
        return clicked;
    }
    let p = ui.painter();
    let w = text_w(p, text, font_w(13., Weight::Semi)) + 32.;
    let r = Rect::from_center_size(pos2(right - w / 2., cy), vec2(w, 34.));
    if crate::glass::liquid_on() {
        let rose = if t.dark { Color32::from_rgb(0xff, 0x9f, 0xb4) } else { Color32::from_rgb(0xd9, 0x38, 0x48) };
        let (tint, ink) = if on_release { (Some(rose.gamma_multiply(0.18)), rose) } else { (None, t.tx) };
        return crate::liquid::with_on_glass(true, || crate::liquid::desktop_pill_button(ui, t, ("settings", key), r, text, tint, ink, 13.)).clicked();
    }
    let hit = press(ui, ("settings", key), r);
    let ink = if !on_release { t.tx } else if t.dark { Color32::from_rgb(0xff, 0x8a, 0x80) } else { Color32::from_rgb(0xc6, 0x28, 0x28) };
    let (hot, m) = (ui.ctx().calm_bool_ease(hit.id.with("hot"), hit.hovered(), 0.12, ease_out), mark(ui));
    p.rect_filled(r, rad(10.), t.s3.lerp_to_gamma(t.tx, 0.1 * hot));
    p.text(r.center(), Align2::CENTER_CENTER, text, font_w(13., Weight::Semi), ink);
    squish(ui, m, r.center(), 1. - 0.03 * held(ui, &hit));
    hit.clicked()
}

/// Value pill that opens a menu of `opts` (for lists too long for `segmented`); returns the selected index.
fn dropdown(ui: &egui::Ui, t: &crate::theme::Theme, key: &'static str, right: f32, cy: f32, opts: &[&str], sel: usize) -> usize {
    let id = ui.scope_id().with(("settings-dd", key));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if phone() {
        return sheet_pick(ui, t, key, opts, sel);
    }
    if picker_pill(ui, t, ("dd", key), right, cy, opts.get(sel).unwrap_or(&"Custom")) {
        open = !open;
    }
    let pill = Rect::from_min_size(pos2(right - 200., cy - 16.), vec2(200., 32.));
    let items: Vec<Item> = opts.iter().enumerate().map(|(i, o)| Item::Check(i, o, i == sel)).collect();
    let mut out = sel;
    if let Some(i) = crate::menu::show(ui.ctx(), t, key, &mut open, pos2(right - 232., pill.max.y + 6.), pill, &items) {
        out = i;
        open = false;
    }
    ui.data_mut(|d| d.insert_temp(id, open));
    out
}

/// [`dropdown`] with each channel's picture and handle.
fn channel_pick(ui: &egui::Ui, t: &crate::theme::Theme, right: f32, cy: f32, list: &[crate::data::Channel], sel: usize) -> usize {
    const KEY: &str = "yt-channel";
    let id = ui.scope_id().with(("settings-dd", KEY));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let name = list.get(sel).map_or("None", |c| c.name.as_str());
    let out = if phone() {
        open |= pill_under(ui, t, ("dd", KEY), name);
        let items: Vec<_> = list
            .iter()
            .map(|c| crate::phone::sheet::Item { desc: c.handle.as_deref(), art: c.avatar.as_deref(), round: true, ..crate::phone::sheet::Item::new(&c.name) })
            .collect();
        crate::phone::sheet::list_sheet(ui.ctx(), t, ("dd", KEY), &mut open, &row_title(ui), &items, Some(sel))
    } else {
        if picker_pill(ui, t, ("dd", KEY), right, cy, name) {
            open = !open;
        }
        let pill = Rect::from_min_size(pos2(right - 200., cy - 16.), vec2(200., 32.));
        let items: Vec<Item> = list
            .iter()
            .enumerate()
            .map(|(i, c)| Item::Pick { id: i, label: &c.name, sub: c.handle.clone().unwrap_or_default(), art: c.avatar.clone(), on: i == sel, dim: false, round: true })
            .collect();
        let out = crate::menu::show(ui.ctx(), t, KEY, &mut open, pos2(right - 232., pill.max.y + 6.), pill, &items);
        open &= out.is_none();
        out
    };
    ui.data_mut(|d| d.insert_temp(id, open));
    out.unwrap_or(sel)
}

/// Two-or-more option control; returns the selected index.
fn segmented(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, opts: &[&str], sel: usize) -> usize {
    if phone() {
        // Past four options the labels no longer fit a phone-wide track.
        if opts.len() > 4 {
            return sheet_pick(ui, t, key, opts, sel.min(opts.len() - 1));
        }
        let mut s = sel;
        crate::phone::controls::segmented(ui, t, ("settings", key), under(ui, 48.), opts, &mut s);
        return s;
    }
    // Remembered so the row's text keeps clear of it.
    let [_, _, b, top] = ui.data(|d| d.get_temp::<[f32; 4]>(row_id())).unwrap_or_default();
    if cy > top && cy < b {
        let pad = if crate::glass::liquid_on() { 26. } else { 28. };
        let took = opts.iter().map(|o| text_w(ui.painter(), o, font_w(13., Weight::Medium)) + pad).sum::<f32>() + 4.;
        let id = row_id().with(("wide", row_title(ui).as_str()));
        if ui.data(|d| d.get_temp::<f32>(id)) != Some(took) {
            ui.data_mut(|d| d.insert_temp(id, took));
            ui.ctx().request_repaint();
        }
    }
    if crate::glass::liquid_on() {
        return crate::liquid::segmented_desktop(ui, t, ("settings", key), right, cy, opts, sel);
    }
    let p = ui.painter();
    let ws: Vec<f32> = opts.iter().map(|o| text_w(p, o, font_w(13., Weight::Medium)) + 28.).collect();
    let total: f32 = ws.iter().sum::<f32>() + 4.;
    let track = Rect::from_min_size(pos2(right - total, cy - 16.), vec2(total, 32.));
    p.rect_filled(track, rad(8.), t.s1);
    let (mut x, mut out) = (track.min.x + 2., sel);
    for (i, o) in opts.iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, track.min.y + 2.), vec2(ws[i], 28.));
        let hit = press(ui, ("settings", key, i), r);
        let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("settings-seg", key, i)), i == sel, 0.18, ease_out);
        let h = ui.ctx().calm_bool_ease(ui.scope_id().with(("settings-seg-hot", key, i)), hit.hovered(), 0.12, ease_out);
        p.rect_filled(r, rad(6.), t.s2.gamma_multiply(h * (1. - k)));
        p.rect_filled(r, rad(6.), t.axc.gamma_multiply(k));
        p.text(r.center(), Align2::CENTER_CENTER, o, font_w(13., Weight::Medium), t.tm.lerp_to_gamma(t.tx, k));
        if hit.clicked() {
            out = i;
        }
        x += ws[i];
    }
    out
}

/// Two overlapping ramps (outgoing and incoming track) over a dashed midline, after the prototype's 300x54 viewBox.
fn crossfade_graph(ui: &egui::Ui, t: &crate::theme::Theme, panel: Rect, secs: u8) {
    let p = ui.painter();
    p.rect_filled(panel, rad(12.), t.s1);
    let inner = panel.shrink2(vec2(12., 8.));
    let half = ui.ctx().calm_value(ui.scope_id().with("xf-half"), secs as f32 / 12. * 70., 0.15);
    let (sx, sy) = (inner.width() / 300., inner.height() / 54.);
    let pt = |x: f32, y: f32| pos2(inner.min.x + x * sx, inner.min.y + y * sy);
    let (a0, a1) = (150. - half, 150. + half);
    p.add(egui::Shape::convex_polygon(vec![pt(0., 6.), pt(a0, 6.), pt(a1, 54.), pt(0., 54.)], t.tm.gamma_multiply(0.55), egui::Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![pt(300., 6.), pt(300., 54.), pt(a0, 54.), pt(a1, 6.)], t.ax.gamma_multiply(0.7), egui::Stroke::NONE));
    let x = pt(150., 0.).x;
    let mut y = inner.min.y;
    while y < inner.max.y {
        p.line_segment([pos2(x, y), pos2(x, (y + 3.).min(inner.max.y))], egui::Stroke::new(1., t.tf));
        y += 7.;
    }
}

/// 0..=12 whole-second slider spanning `l..r`; true when the value changed.
fn slider(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, l: f32, r: f32, cy: f32, v: &mut u8) -> bool {
    if phone() {
        let mut vf = *v as f32;
        let changed = crate::phone::controls::slider(ui, t, ("settings", key), Rect::from_min_max(pos2(l, cy - 22.), pos2(r, cy + 22.)), &mut vf, 0., 12., 1.);
        *v = vf.round() as u8;
        return changed;
    }
    if crate::glass::liquid_on() {
        let mut vf = *v as f32;
        let track = Rect::from_min_max(pos2(l, cy - 12.), pos2(r, cy + 12.));
        let changed = crate::liquid::slider_desktop(ui, t, ("settings", key), track, &mut vf, 0., 12., 1.);
        *v = vf.round() as u8;
        return changed;
    }
    const MAX: f32 = 12.;
    let track = Rect::from_min_max(pos2(l, cy - 12.), pos2(r, cy + 12.));
    crate::phone::scroll::keep(ui.ctx(), track);
    let hit = ui.interact(track, ui.scope_id().with(("settings", key)), Sense::click_and_drag());
    let was = *v;
    if let (true, Some(pos)) = (hit.dragged() || hit.is_pointer_button_down_on(), hit.interact_pointer_pos()) {
        *v = ((pos.x - l - 8.) / (r - l - 16.) * MAX).round().clamp(0., MAX) as u8;
    }
    if hit.hovered() || hit.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let (l, r) = (l + 8., r - 8.);
    let x = l + (r - l) * *v as f32 / MAX;
    p.rect_filled(Rect::from_min_max(pos2(l, cy - 2.), pos2(r, cy + 2.)), rad(2.), t.s3);
    p.rect_filled(Rect::from_min_max(pos2(l, cy - 2.), pos2(x, cy + 2.)), rad(2.), t.ax);
    p.circle_filled(pos2(x, cy), if hit.dragged() { 9. } else { 8. }, t.ax);
    *v != was
}

/// The row's value with a chevron, which opens a list; true when clicked.
fn picker_pill(ui: &egui::Ui, t: &crate::theme::Theme, key: impl std::hash::Hash + std::fmt::Debug + Copy, right: f32, cy: f32, text: &str) -> bool {
    if phone() {
        return pill_under(ui, t, key, text);
    }
    let f = font_w(13., Weight::Medium);
    if crate::glass::liquid_on() {
        let w = text_w(ui.painter(), text, f).min(180.) + 43.;
        let r = Rect::from_min_max(pos2(right - w, cy - 16.), pos2(right, cy + 16.));
        return crate::liquid::with_on_glass(true, || crate::liquid::picker_pill_desktop(ui, t, key, r, text)).clicked();
    }
    let w = text_w(ui.painter(), text, f.clone()).min(220.);
    let r = Rect::from_min_max(pos2(right - w - 28., cy - 16.), pos2(right + 8., cy + 16.));
    let hit = press(ui, key, r);
    let k = ui.ctx().calm_bool_ease(ui.scope_id().with(("settings-pick-hot", key)), hit.hovered(), 0.12, ease_out);
    let p = ui.painter();
    if k > 0.005 { hover_fill(ui, r, 10., t, t.s3.gamma_multiply(k)); }
    trunc(p, pos2(r.min.x + 10., cy), w + 1., text, f, t.tm.lerp_to_gamma(t.tx, k));
    let (c, s) = (pos2(right - 5., cy), egui::Stroke::new(1.8, t.tm));
    p.line_segment([c + vec2(-4., -2.), c + vec2(0., 2.)], s);
    p.line_segment([c + vec2(0., 2.), c + vec2(4., -2.)], s);
    hit.clicked()
}

/// `-  value  +` control; returns -1, 1 or 0 for the button pressed this frame.
fn stepper(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, label: &str, can_dec: bool, can_inc: bool) -> i32 {
    if phone() {
        let track = under(ui, 48.);
        let p = ui.painter();
        p.rect_filled(track, rad(24.), t.s2);
        p.text(track.center(), Align2::CENTER_CENTER, label, font_w(15., Weight::Semi), t.tx);
        let mut out = 0;
        for (i, (on, cx)) in [(can_dec, track.min.x + 24.), (can_inc, track.max.x - 24.)].into_iter().enumerate() {
            let c = pos2(cx, track.center().y);
            let r = Rect::from_center_size(c, vec2(48., 48.));
            let hit = ui.interact(r, ui.scope_id().with(("settings", key, i)), Sense::click());
            if on && hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let k = if on { held(ui, &hit) } else { 0. };
            if k > 0.001 {
                ui.painter().circle_filled(c, 20., t.tx.gamma_multiply(0.10 * k));
            }
            let m = mark(ui);
            let s = egui::Stroke::new(2., if on { t.tx } else { t.tf });
            ui.painter().line_segment([c + vec2(-6., 0.), c + vec2(6., 0.)], s);
            if i == 1 {
                ui.painter().line_segment([c + vec2(0., -6.), c + vec2(0., 6.)], s);
            }
            squish(ui, m, c, 1. - 0.08 * k);
            if on && (hit.clicked() || crate::phone::scroll::touch_hold_tap(ui, hit.rect).1) {
                crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
                out = if i == 0 { -1 } else { 1 };
            }
        }
        return out;
    }
    let track = Rect::from_min_size(pos2(right - 136., cy - 16.), vec2(136., 32.));
    if crate::glass::liquid_on() {
        return crate::liquid::with_on_glass(true, || crate::liquid::stepper_desktop(ui, t, ("settings", key), track, label, can_dec, can_inc));
    }
    ui.painter().rect_filled(track, rad(16.), t.s1);
    ui.painter().text(track.center(), Align2::CENTER_CENTER, label, font_w(13., Weight::Medium), t.tx);
    let mut out = 0;
    for (i, (on, dx)) in [(can_dec, 16.), (can_inc, 120.)].into_iter().enumerate() {
        let r = Rect::from_center_size(pos2(track.min.x + dx, cy), vec2(28., 28.));
        let hit = ui.interact(r, ui.scope_id().with(("settings", key, i)), Sense::click());
        if on && hit.hovered() {
            ui.painter().circle_filled(r.center(), 14., t.s3);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let (p, c, s) = (ui.painter(), r.center(), egui::Stroke::new(1.8, if on { t.tx } else { t.tf }));
        p.line_segment([c + vec2(-5., 0.), c + vec2(5., 0.)], s);
        if i == 1 {
            p.line_segment([c + vec2(0., -5.), c + vec2(0., 5.)], s);
        }
        if on && hit.clicked() {
            out = if i == 0 { -1 } else { 1 };
        }
    }
    out
}

/// Small status label right-aligned at `right`; accent-tinted while `on`.
fn pill(p: &egui::Painter, t: &crate::theme::Theme, right: f32, cy: f32, text: &str, on: bool) {
    let w = text_w(p, text, font_w(12., Weight::Semi)) + 20.;
    let r = Rect::from_center_size(pos2(right - w / 2., cy), vec2(w, 24.));
    p.rect_filled(r, rad(12.), if on { t.axc } else { t.s3 });
    p.text(r.center(), Align2::CENTER_CENTER, text, font_w(12., Weight::Semi), if on { t.tx } else { t.tm });
}

/// A byte count for people: GB with one decimal, else whole MB.
fn bytes(n: u64) -> String {
    let mb = n as f64 / (1u64 << 20) as f64;
    if mb >= 1024. { format!("{:.1} GB", mb / 1024.) } else if n > 0 && mb < 1. { "<1 MB".into() } else { format!("{mb:.0} MB") }
}

/// Single-line text box, 220px wide; true when it just lost focus (Enter or click away), i.e. the edit is done.
fn text_field(ui: &mut egui::Ui, t: &crate::theme::Theme, key: &str, right: f32, cy: f32, buf: &mut String, password: bool) -> bool {
    let is_phone = phone();
    let r = if is_phone { under(ui, 48.) } else { Rect::from_min_size(pos2(right - 220., cy - 16.), vec2(220., 32.)) };
    let (cr, bg, fs) = if is_phone { (round(14., 24.), t.s2, font(15.)) } else { (round(8., 16.), t.s1, font(13.)) };
    let id = ui.scope_id().with(("settings-field", key));
    ui.painter().rect_filled(r, cr, bg);
    if ui.memory(|m| m.has_focus(id)) {
        focus_edge(ui.painter(), r, cr, &t);
    }
    let edit = r.shrink2(vec2(12., 0.));
    let te = ui.put(edit, egui::TextEdit::singleline(&mut *buf).id(id).frame(egui::Frame::NONE).font(fs).password(password).align(Align2::LEFT_CENTER).desired_width(edit.width()));
    crate::phone::ime::bind(ui.ctx(), &te, buf);
    te.lost_focus()
}

#[cfg(test)]
mod colour_tests {
    use super::*;

    #[test]
    fn old_colour_settings_carry_over() {
        // (old file, colour, music, wallpaper, theme file)
        for (old, want) in [
            (r#"{}"#, (0, true, false, false)),
            (r#"{"colours":"Artwork","accent":0}"#, (0, true, false, false)),
            (r#"{"colours":"Artwork","accent":3}"#, (5, true, false, false)),
            (r#"{"colours":"Accent","accent":0}"#, (1, false, false, false)),
            (r#"{"colours":"Accent","accent":9}"#, (7, false, false, false)),
            (r#"{"colours":"System","accent":6}"#, (3, false, true, false)),
            (r#"{"colours":"Custom","accent":0}"#, (1, true, false, true)),
            (r#"{"custom":true}"#, (0, true, false, true)),
            (r#"{"auto_theme":false}"#, (0, false, false, false)),
        ] {
            let mut o: Opts = serde_json::from_str(old).unwrap();
            o.sanitize();
            let got = |o: &Opts| (o.colour, o.music_colour, o.wallpaper, o.theme_file);
            assert_eq!(got(&o), want, "{old}");
            // Saved and read again, nothing moves.
            let mut o: Opts = serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
            o.sanitize();
            assert_eq!(got(&o), want, "{old} again");
        }
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;

    fn daemon(enabled: bool, kind: &str, user: &str, pass: &str) -> Daemon {
        serde_json::from_value(json!({"proxy": {"enabled": enabled, "type": kind, "url": "proxy.example:1080", "username": user, "password": pass}})).unwrap()
    }

    #[test]
    fn audio_leaves_through_the_daemons_proxy() {
        assert_eq!(daemon(false, "HTTP", "", "").proxy_url(), None);
        assert_eq!(daemon(true, "HTTP", "", "").proxy_url().as_deref(), Some("http://proxy.example:1080"));
        assert_eq!(daemon(true, "SOCKS", "us@er", "p:ss").proxy_url().as_deref(), Some("socks5://us@er:p:ss@proxy.example:1080"));
    }
}

#[cfg(test)]
mod often_tests {
    #[test]
    fn most_changed_lead_and_unused_fall_back_to_the_defaults() {
        let mut s = Default::default();
        assert_eq!(super::often_pick(&s), ["sleep", "quality", "theme"]);
        super::often_bump(&mut s, "romaji");
        assert_eq!(super::often_pick(&s), ["romaji", "sleep", "quality"]);
        for id in ["glass", "glass", "video", "theme", "eq"] {
            super::often_bump(&mut s, id);
        }
        assert_eq!(super::often_pick(&s), ["glass", "eq", "theme", "video"]);
    }
}

#[cfg(test)]
mod rank_tests {
    #[test]
    fn the_cache_bar_spans_the_limit() {
        let p = super::bar_parts([256 << 20, 1, 0], 512 << 20, 200.);
        assert!((p[0].1 - 100.).abs() < 5. && p[1].1 - p[1].0 >= 4. && p[2].0 == p[2].1);
        // Over the limit, and full of slivers, it still ends with the bar.
        assert!((super::bar_parts([900, 100, 1], 500, 200.)[2].1 - 200.).abs() < 0.01);
    }

    #[test]
    fn preview_matches_the_move() {
        for from in 0..4 {
            for to in 0..4 {
                let mut l = vec![0, 1, 2, 3];
                let x = l.remove(from);
                l.insert(to, x);
                for i in 0..4 {
                    assert_eq!(l[super::shifted(i, from, to)], i, "{from} -> {to}");
                }
            }
        }
    }
}
