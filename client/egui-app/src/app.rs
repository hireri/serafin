//! Shell: titlebar, collapsible library (left), page (centre), collapsible player (right), mini pill.
//!
//! egui is immediate mode, so the "layout" is plain rect arithmetic: the two sidebar widths come from
//! `animate_bool` (0..1) and every region is drawn into its own clipped child `Ui`. Contents of a
//! collapsing sidebar keep their size and are simply clipped, as in the design mock.

use crate::gfx::Calm;
use crate::tip::Tip;
use crate::audio;
use crate::gfx::*;
use crate::library::{LibItem, LibSort, LibView};
use crate::data::{Data, Item, Origin, RadioSeed, State, Track};
use std::sync::Arc;
use crate::media::{Cmd, Media};
use crate::player::Player;
use crate::settings::Opts;
use crate::theme::Theme;
use eframe::egui::{self, lerp, Color32, pos2, vec2, Context, Id, Key, Modifiers, PointerButton, Rect, Ui, UiBuilder};
use serde::{Deserialize, Serialize};

pub const TB_H: f32 = 52.;
/// Centre line of the glass toolbar row: the player card's 10pt inset, a 10pt margin, half a 32pt button.
pub const BAR_Y: f32 = 36.;
pub const LIB_OPEN: f32 = 264.;
pub const LIB_MIN: f32 = 200.;
pub const LIB_MAX: f32 = 360.;
pub const LIB_SHUT: f32 = 68.;
pub const PLAYER_W: f32 = 340.;
const PLAYER_MIN: f32 = 270.;
/// Wide enough for a 16:9 video thumbnail to read at a useful size; MAIN_MIN still caps it on small windows.
const PLAYER_MAX: f32 = 760.;
const MAIN_MIN: f32 = 380.;
const PEEK_W: f32 = 56.;

/// Auto-collapse bookkeeping, `[library, player]`. A window too narrow for both sidebars shuts the one
/// opened longest ago and brings it back once there is room, without touching the saved preference.
#[derive(Default)]
struct Narrow {
    auto: [bool; 2],
    was: [bool; 2],
    player_yields: bool,
}

impl Narrow {
    fn fit(&mut self, width: f32, mut open: [bool; 2]) -> [bool; 2] {
        // Opened since the last frame: that one gets the space from now on. The library yields by default.
        if open[0] && !self.was[0] {
            self.player_yields = true;
        }
        if open[1] && !self.was[1] {
            self.player_yields = false;
        }
        for (o, auto) in open.iter_mut().zip(&mut self.auto) {
            *o |= std::mem::take(auto);
        }
        if open == [true; 2] && width < LIB_MIN + PLAYER_MIN + MAIN_MIN {
            let i = usize::from(self.player_yields);
            (open[i], self.auto[i]) = (false, true);
        }
        self.was = open;
        open
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Route {
    Home,
    Search,
    Album,
    Artist,
    Downloads,
    Local,
    History,
    Settings,
    Import,
    /// A home shelf listed in full; `sel` is ("shelf", shelf title).
    Shelf,
    /// An artist's releases, each with its track list; `sel` is ("discography", artist id).
    Discography,
    /// An artist's songs from the user's Liked songs; `sel` is ("library", artist id).
    LibraryTracks,
}

/// A page in the back/forward history: the route plus what it shows.
#[derive(Clone)]
pub struct Loc {
    route: Route,
    sel: Option<(&'static str, String)>,
    song: Option<Track>,
    /// Phone: the cover this page was opened from.
    origin: Option<crate::phone::morph::Origin>,
    /// Phone: the search results are up over the route, so opening something from them can come back to them.
    search: bool,
    /// Phone dock tab the page was under, so back moves the dock too.
    tab: crate::phone::shell::Tab,
    /// Desktop: the search shown, when the route is Search.
    query: String,
}

impl Loc {
    /// Whether both show the same page, whatever tab they are under.
    pub(crate) fn same(&self, o: &Loc) -> bool {
        self.route == o.route && self.sel == o.sel && self.search == o.search
    }

    pub(crate) fn search(&self) -> bool {
        self.search
    }

    pub(crate) fn origin(&self) -> Option<&crate::phone::morph::Origin> {
        self.origin.as_ref()
    }

    /// The browse id of the album, artist or playlist page.
    pub(crate) fn id(&self) -> Option<&str> {
        self.sel.as_ref().map(|s| s.1.as_str())
    }

    pub(crate) fn route(&self) -> Route {
        self.route
    }

    /// A dock tab's own page, which nothing slides over or back from.
    pub(crate) fn is_root(&self) -> bool {
        !self.search && matches!(self.route, Route::Home | Route::History)
    }

    pub(crate) fn tab(&self) -> crate::phone::shell::Tab {
        self.tab
    }

    /// Salt for the page's widget ids, so its scroll positions survive being drawn mid-transition.
    pub(crate) fn salt(&self) -> (Route, Option<(&'static str, String)>) {
        (self.route, self.sel.clone())
    }

    /// The root page of a phone dock tab.
    pub(crate) fn tab_root(self, route: Route, tab: crate::phone::shell::Tab) -> Loc {
        Loc { route, sel: None, tab, origin: None, search: false, query: String::new(), ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PlayerView {
    Art,
    Lyrics,
    Queue,
    Viz,
}

pub struct App {
    pub t: Theme,
    /// Theme blend in flight: from, to, start time. `t` is drawn from it every frame.
    pub theme_anim: (Theme, Theme, f64),
    /// Tone of the last cover that resolved (inner `None`: grey or unreadable); `None` while the queue has no cover.
    art_tone: Option<Option<(f32, f32)>>,
    /// `theme.toml`, loaded while it is used.
    custom: Option<crate::theme::Custom>,
    /// Modified time of `theme.toml` when `custom` was last read.
    custom_seen: Option<std::time::SystemTime>,
    pub g: Gfx,
    pub lib_open: bool,
    /// Set on entering Settings, so the accounts (and Spotify Premium) are checked again.
    pub(crate) recheck_login: bool,
    pub player_open: bool,
    /// Width the player is drawn at: `player_pref` squeezed to fit the window.
    pub player_w: f32,
    player_pref: f32,
    lib_pref: f32,
    narrow: Narrow,
    pub view: PlayerView,
    pub route: Route,
    pub back: Vec<Loc>,
    pub fwd: Vec<Loc>,
    pub lib_sort: LibSort,
    pub lib_view: LibView,
    /// Playlist ids whose pin state was flipped from the default; read through `is_pinned`.
    pub pin_flipped: Vec<String>,
    /// Library ids last played, newest first; the order behind "Recents".
    pub lib_played: Vec<String>,
    /// Open width of the library and the view currently drawn (lags `lib_view` during the cross-fade).
    pub lib_w: f32,
    pub lib_shown: LibView,
    pub lib_menu: bool,
    pub sleep_menu: bool,
    /// Settings > Output device dropdown.
    pub out_menu: bool,
    pub lib_filter: usize,
    pub lib_search: String,
    pub focus_lib_search: bool,
    pub lib_items: Vec<LibItem>,
    pub lib_loaded: bool,
    pub lib_rev: usize,
    /// Query the Search page shows, set by the palette.
    pub submitted: String,
    /// What the search field holds while it is idle and unfocused, so text survives closing the overlay.
    pub(crate) search_draft: String,
    /// Bumped on every submit so a new search starts on All, at the top.
    pub(crate) search_n: u32,
    pub data: Arc<Data>,
    /// Album/artist/playlist shown by the Album and Artist routes: (endpoint segment, browse id).
    pub sel: Option<(&'static str, String)>,
    /// The single shown by the Album route when `sel` is `("song", _)`: a song with no album, as a one-track playlist.
    pub song: Option<Track>,
    /// An album/playlist/artist whose hover-play was clicked before its page had loaded: (endpoint segment, browse id).
    pub want_play: Option<(&'static str, String)>,
    pub(crate) opening: crate::openlink::Opening,
    /// The library being gathered to shuffle: `Player::starts` as of the click (or of our own start), whether it is
    /// playing yet, and where the batches of songs arrive.
    pub lib_shuffle: Option<(u32, bool, std::sync::mpsc::Receiver<Result<Vec<Track>, String>>)>,
    /// The card last opened, so its page can show the cover and title while it loads.
    pub peek: Option<Item>,
    /// The page last drawn as a skeleton, and in which pass.
    pub(crate) loading: Option<(Option<(&'static str, String)>, u64)>,
    /// The page last drawn in full, and its cover.
    pub(crate) shown_cover: Option<(Option<(&'static str, String)>, String)>,
    /// Phone: the shown page's [`Loc`] origin, and the one for the page about to be opened.
    pub origin: Option<crate::phone::morph::Origin>,
    pub next_origin: Option<crate::phone::morph::Origin>,
    /// Right-click menu: where it opened and what it is for. Drawn by `menu::context_menu`.
    pub ctx_menu: Option<(egui::Pos2, crate::menu::Target)>,
    /// Button that opened `ctx_menu`: presses on it toggle the menu instead of counting as "outside".
    pub ctx_keep: egui::Rect,
    /// The enlarged cover or artist picture, if one is open.
    pub viewer: Option<crate::viewer::Viewer>,
    /// Command palette (Ctrl K) while open. Drawn by `App::palette`.
    pub palette: Option<crate::palette::State>,
    /// Last searches run from the palette, newest first (max 6). Kept between runs.
    pub recents: Vec<String>,
    /// Profile dropdown: when it opened, while it is open. Drawn by `App::me_dropdown`.
    pub(crate) me_menu: Option<f64>,
    /// The profile button, whose presses toggle the dropdown instead of counting as "outside".
    me_btn: Rect,
    /// Equalizer popup: when it opened, while it is open. Drawn by `App::eq_popup`.
    pub(crate) eq_open: Option<f64>,
    pub(crate) eq_btn: Rect,
    /// The titlebar search pill and the commands button beside it; the search overlay grows out of them.
    pub(crate) search_bar: Rect,
    pub(crate) search_hot: f32,
    /// Name being typed in the save-preset dialog.
    pub(crate) eq_name: Option<String>,
    /// Items of the carousel whose "Show all" opened the shelf page, with its subtitle.
    pub shelf: Option<(String, String, Vec<crate::data::Item>)>,
    pub home_chip: usize,
    pub pl: Player,
    pub volume: f32,
    pub vol_open: bool,
    pub im: crate::player::Immersive,
    mini_wheel: f32,
    /// The mini player window is open (see `float.rs`).
    pub float: bool,
    vol_wheel_at: f64,
    pub opts: Opts,
    /// The `OFTEN` settings as last looked at (see `often_tick`).
    pub(crate) often_seen: Option<[Option<u32>; 10]>,
    /// Category shown on the Settings page.
    pub settings_tab: crate::settings::Tab,
    /// Text in the settings search box.
    pub settings_q: String,
    /// When the desktop settings window was opened.
    pub settings_at: Option<f64>,
    /// Language or country list open on the Content tab.
    pub settings_pick: Option<crate::settings::Pick>,
    /// Proxy text fields (server, username, password), seeded from the daemon's settings once they load.
    pub proxy_buf: Option<[String; 3]>,
    /// Music videos play in the player's floating rect (`true`) or show their thumbnail.
    pub video_on: bool,
    /// Requested video height (one of `video::HEIGHTS`).
    pub video_h: u32,
    #[cfg(feature = "video")]
    pub video: Option<crate::video::Video>,
    /// OS media controls (MPRIS/SMTC); `None` when the platform backend is unavailable.
    media: Option<Media>,
    pub(crate) discord: crate::discord::Discord,
    pub scrobbler: crate::scrobble::Scrobbler,
    pub sources: crate::sources::Sources,
    pub(crate) history: crate::history::History,
    pub(crate) stats_ui: crate::stats::StatsUi,
    pub party: crate::party::Party,
    pub sp: crate::syncplay::SyncPlay,
    /// Listening party popover: when it opened, the titlebar button it hangs from, and the code typed to join.
    pub(crate) party_open: Option<f64>,
    pub(crate) party_btn: Rect,
    pub(crate) party_code: String,
    /// Playback across linked devices.
    pub devs: crate::remote::Devices,
    /// "Guest 1234": who a signed-out listener is in a party; kept between runs.
    pub(crate) guest: String,
    pub(crate) me: (String, String),
    /// Private session: Discord, YouTube history and Last.fm are paused. Never saved; the time is the last playback.
    pub private: Option<std::time::Instant>,
    pub connect: crate::connect::Connect,
    pub sleep: crate::sleep::Sleep,
    pub auto_sleep: crate::sleep::Auto,
    /// Running from the background tick: no frames are drawn, so egui's clock and focus state are stale.
    pub headless: bool,
    /// The volume is currently lowered by the sleep fade.
    faded: bool,
    /// Last arrow-key seek: direction, when, and how many in a row (for progressive seek).
    seek_run: (f32, f64, u32),
    started: bool,
    /// Playlist waiting on the delete popup: (id, label).
    pub(crate) delete_ask: Option<(String, String, String)>,
    /// The "Clear cache" dialog of Storage settings, with what is ticked.
    pub(crate) clear_ask: Option<crate::settings::ClearPick>,
    /// The "Clear listening history" question is open.
    pub(crate) history_ask: bool,
    /// The releases on the Discography page and the tracks seen of each, kept for as long as the page is: the shared page cache is
    /// smaller than a long discography, and a release that lost its tracks would shrink and make the page jump.
    pub(crate) disco: Option<(Arc<Vec<crate::data::Detail>>, std::collections::HashMap<String, Arc<[Track]>>)>,
    /// Songs waiting for a playlist to be picked from the "Add to playlist" menu, and where it opened.
    pub pl_pick: Option<(egui::Pos2, Vec<Track>)>,
    /// The picker offers only "New playlist…" (from the Library's + or a selection).
    pub pl_new_only: bool,
    /// The name prompt for a new or renamed playlist.
    pub name_ask: Option<NameAsk>,
    /// The history-sync or terms dialog that is open.
    pub link: Option<crate::link::Link>,
    /// The playlist (if the user can edit it) whose songs the page is listing, for "Remove from this playlist".
    pub pl_ctx: Option<String>,
    /// Songs picked in the table with Ctrl/Shift click (by track id), the row the next Shift click extends from, and the page they belong to.
    pub picked: std::collections::HashSet<String>,
    pub pick_anchor: usize,
    pub pick_scope: Option<egui::Id>,
    /// Songs copied with Ctrl C, and the text that went to the system clipboard with them (a pasted copy of that text means "paste these").
    pub clip: (Vec<Track>, String),
    pub lfm_buf: Option<[String; 2]>,
    /// The one-time setup, until it is done.
    pub(crate) setup: Option<crate::onboarding::Setup>,
    /// Phone shell state (tab, search, player animation); unused on desktop.
    pub(crate) phone: crate::phone::State,
    /// Last YouTube song whose missing artist/album ids were filled from `song_info`.
    filled_song: String,
    /// When another device was last playing what is shown here.
    #[cfg(target_os = "ios")]
    mirror_played: Option<std::time::Instant>,
}

/// Selectable video heights; the player's floating rect is at most ~720px wide, so 480 is the default.
/// No 360p or lower: YouTube's SABR stream for those takes ~12 s to start or hangs.
pub const VIDEO_HEIGHTS: [u32; 3] = [480, 720, 1080];

/// UI state kept between runs (eframe storage, or `prefs.json` on Android, where eframe has no data directory).
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Prefs {
    /// Setup is done. True when missing: whoever has preferences from before it existed is no new user.
    pub(crate) onboarded: bool,
    lib_open: bool,
    player_open: bool,
    lib_w: f32,
    player_w: f32,
    lib_sort: LibSort,
    lib_view: LibView,
    view: PlayerView,
    volume: f32,
    opts: Opts,
    recents: Vec<String>,
    pin_flipped: Vec<String>,
    lib_played: Vec<String>,
    /// Player modes, kept only while `opts.remember_modes` is on.
    shuffle: bool,
    repeat: u8,
    /// Name used in listening parties while signed out, so a rejoin is recognised as the same person.
    guest: String,
    /// The last signed-in name and picture, so a party can be joined before the account has loaded.
    me: (String, String),
    /// The party to get back into: its invite and our key in it.
    party: Option<(String, String)>,
    /// The queue, current index and playhead, kept only while `opts.restore_queue` is on.
    queue: Vec<crate::data::Track>,
    queue_cur: usize,
    queue_from: Option<Origin>,
    played: Vec<Track>,
    queue_pos: f32,
    /// Lyrics provider chosen per song (`data::song_key`).
    lyr_pick: std::collections::HashMap<String, String>,
    /// The current cover's tone, so the next start opens in its colours instead of changing to them.
    tone: Option<(f32, f32)>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { onboarded: true, lib_open: true, player_open: true, lib_w: LIB_OPEN, player_w: PLAYER_W, lib_sort: LibSort::Recents, lib_view: LibView::List, view: PlayerView::Art, volume: if cfg!(any(target_os = "android", target_os = "ios")) { 1.0 } else { 0.7 }, opts: Opts::default(), recents: Vec::new(), pin_flipped: Vec::new(), lib_played: Vec::new(), shuffle: false, repeat: 0, guest: String::new(), me: Default::default(), party: None, queue: Vec::new(), queue_cur: 0, queue_from: None, played: Vec::new(), queue_pos: 0., lyr_pick: Default::default(), tone: None }
    }
}

const PREFS: &str = "prefs";

/// The Android prefs file is JSON: a field that JSON cannot carry (a map with non-string keys, a NaN) would silently stop
/// the settings from being saved there.
#[test]
fn prefs_round_trip_as_json() {
    let json = serde_json::to_string(&Prefs::default()).unwrap();
    let back: Prefs = serde_json::from_str(&json).unwrap();
    assert_eq!(json, serde_json::to_string(&back).unwrap());
}

/// Win32 window handle, which SMTC needs; other platforms take none.
#[cfg(target_os = "windows")]
fn os_window(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn os_window(_: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    None
}

fn visuals(ctx: &Context, t: &Theme) {
    let mut v = if t.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.override_text_color = Some(t.tx);
    v.selection.bg_fill = t.ax.gamma_multiply(0.35);
    v.selection.stroke = egui::Stroke::new(0., t.on_ax);
    v.text_cursor.stroke.color = t.ax;
    v.panel_fill = t.s0;
    v.window_fill = t.s2;
    v.menu_corner_radius = egui::CornerRadius::same(14);
    v.window_stroke = egui::Stroke::new(1., t.edge());
    v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: egui::Color32::from_black_alpha(if t.dark { 90 } else { 36 }) };
    v.widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
    ctx.set_visuals(v);
}

/// 0..1 progress that eases toward `on`, reversing smoothly if toggled mid-flight.
pub fn anim(ctx: &Context, id: &str, on: bool) -> f32 {
    ctx.calm_bool_ease(Id::unique(id), on, 0.3, |t| 1. - (1. - t).powi(4))
}

/// The album `t` is on, going by itself or by what was looked up for it (`info`). What the song says of it stands in until the
/// album's page has loaded.
fn album_of(t: &Track, info: Option<&Track>) -> Option<crate::data::Item> {
    let on = std::iter::once(t).chain(info).find(|t| t.album_id.is_some())?;
    let title = on.album.as_ref().or(t.album.as_ref()).unwrap_or(&t.title).clone();
    Some(crate::data::Item { r#type: "album".into(), id: on.album_id.clone()?, title, subtitle: t.artists.first().cloned(), thumbnail: t.thumbnail.clone(), ..Default::default() })
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install(&cc.egui_ctx);
        // Before anything reads the saved files or starts on them.
        #[allow(unused_mut)]
        let (mut renames, unknown) = serafin_engine::rekey::run(&crate::backend::data_dir());
        #[cfg(target_os = "ios")]
        if let Some(moved) = crate::ios::moved_home(&crate::backend::data_dir()) {
            serafin_engine::rekey::rename(&crate::backend::data_dir(), std::slice::from_ref(&moved));
            renames.push(moved);
        }
        crate::sync::start();
        // eframe finds no data directory on Android, so the phone UI keeps its prefs in a file of its own (`prefs_file`).
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let saved_prefs: Option<Prefs> = crate::prefs_file::load();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let saved_prefs: Option<Prefs> = cc.storage.and_then(|s| eframe::get_value(s, PREFS));
        let saved_prefs = saved_prefs.map(|p| {
            let renamed = serde_json::to_string(&p).ok().filter(|_| !renames.is_empty()).and_then(|json| serde_json::from_str(&serafin_engine::rekey::renamed(&json, &renames)).ok());
            renamed.unwrap_or(p)
        });
        // Signing in tells a server's user id; the next launch renames it.
        for id in unknown {
            std::thread::spawn(move || {
                if let Err(e) = crate::backend::post(&format!("/sources/{id}/test")) {
                    eprintln!("sources: {id}: {e}");
                }
            });
        }
        let setup = crate::onboarding::Setup::start(saved_prefs.as_ref().is_none_or(|p| !p.onboarded));
        let mut prefs = saved_prefs.unwrap_or_default();
        prefs.opts.sanitize();
        if !std::mem::replace(&mut prefs.opts.local_seeded, true) && prefs.opts.local_dirs.is_empty() {
            prefs.opts.local_dirs.extend(crate::local::music_dir());
        }
        let volume = prefs.volume.clamp(0., 1.);
        let mut pl = Player::new(audio::Engine::on(crate::tray::wake, &prefs.opts.output));
        let media = Media::new(crate::tray::wake, os_window(cc));
        pl.engine.set_volume(if cfg!(any(target_os = "android", target_os = "ios")) && !prefs.opts.independent_volume { 1.0 } else { volume });
        pl.endless = prefs.opts.endless;
        pl.no_dupes = prefs.opts.no_dupes;
        crate::data::ADD_TOP.store(prefs.opts.add_top, std::sync::atomic::Ordering::Relaxed);
        pl.skip_on_error = prefs.opts.skip_on_error;
        crate::spotify::set_direct(prefs.opts.spotify_direct);
        if prefs.opts.restore_queue {
            pl.restore(&prefs.queue, prefs.queue_cur, prefs.queue_pos);
            pl.restore_played(&prefs.played);
            pl.from = prefs.queue_from.clone();
        }
        if prefs.opts.remember_modes {
            (pl.shuffle, pl.repeat) = (prefs.shuffle, prefs.repeat);
        }
        pl.set_romaji(prefs.opts.romaji);
        pl.set_lyrics_best(prefs.opts.lyrics_best);
        pl.lyr_pick = prefs.lyr_pick;
        pl.lyr_size = prefs.opts.lyrics_size as f32 / 100.;
        if !prefs.opts.font.is_empty() {
            set_fonts(&cc.egui_ctx, &prefs.opts.font);
        }
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        #[cfg(target_os = "android")]
        let hold = crate::android::long_press_secs();
        // `UILongPressGestureRecognizer`'s.
        #[cfg(target_os = "ios")]
        let hold = 0.5;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let hold = 0.8;
        cc.egui_ctx.on_end_pass("holds", std::sync::Arc::new(move |ctx| crate::gfx::arm_holds(ctx, hold)));
        crate::settings::set_scale(&cc.egui_ctx, prefs.opts.ui_scale);
        crate::settings::set_scroll_speed(&cc.egui_ctx, prefs.opts.scroll_speed);
        if prefs.opts.custom_titlebar {
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        }
        crate::gfx::set_reduced_motion(prefs.opts.reduce_motion);
        if prefs.opts.start_minimized && crate::tray::hide_on_close() {
            crate::tray::hide(&cc.egui_ctx);
        }
        pl.engine.set_crossfade(prefs.opts.crossfade as f32);
        pl.engine.set_gapless(prefs.opts.gapless);
        crate::cache::set_limit(prefs.opts.cache_mb, prefs.opts.cache_audio);
        crate::local::set_dirs(&prefs.opts.local_dirs);
        prefs.opts.apply_globals();
        pl.engine.set_normalize(prefs.opts.normalize);
        pl.engine.set_target(prefs.opts.target_lufs);
        pl.engine.set_eq(prefs.opts.eq_now());
        crate::data::HIDE_EXPLICIT.store(prefs.opts.hide_explicit, std::sync::atomic::Ordering::Relaxed);
        crate::data::HIDE_VIDEO.store(prefs.opts.hide_video, std::sync::atomic::Ordering::Relaxed);
        let t = Theme::idle(true);
        let saved = prefs.party.clone();
        let mut app = App {
            t,
            theme_anim: (t, t, 0.),
            art_tone: pl.song().and(prefs.tone).map(Some),
            custom: prefs.opts.theme_file.then(crate::theme::load_custom).flatten(),
            custom_seen: crate::theme::mtime(),
            g: Gfx::new(),
            lib_open: prefs.lib_open,
            recheck_login: false,
            player_open: prefs.player_open,
            player_w: prefs.player_w,
            player_pref: prefs.player_w,
            lib_pref: prefs.lib_w,
            narrow: Narrow::default(),
            view: prefs.view,
            route: Route::Home,
            back: Vec::new(),
            fwd: Vec::new(),
            lib_sort: prefs.lib_sort,
            lib_view: prefs.lib_view,
            pin_flipped: prefs.pin_flipped,
            lib_played: prefs.lib_played,
            lib_w: prefs.lib_w,
            lib_shown: if prefs.lib_open { prefs.lib_view } else { LibView::List },
            lib_menu: false,
            sleep_menu: false,
            out_menu: false,
            lib_filter: 0,
            lib_search: String::new(),
            focus_lib_search: false,
            lib_items: Vec::new(),
            lib_loaded: false,
            lib_rev: 0,
            submitted: String::new(),
            search_draft: String::new(),
            search_n: 0,
            data: Arc::new(Data::new()),
            sel: None,
            song: None,
            want_play: None, opening: None, lib_shuffle: None,
            peek: None,
            loading: None,
            shown_cover: None,
            origin: None,
            next_origin: None,
            ctx_menu: None,
            ctx_keep: egui::Rect::NOTHING,
            viewer: None,
            palette: None,
            recents: prefs.recents,
            me_menu: None,
            me_btn: Rect::NOTHING,
            eq_open: None,
            eq_btn: Rect::NOTHING,
            search_bar: Rect::NOTHING,
            search_hot: 0.,
            eq_name: None,
            shelf: None,
            home_chip: 0,
            pl,
            volume,
            vol_open: false,
            mini_wheel: 0.,
            float: false,
            vol_wheel_at: f64::NEG_INFINITY,
            opts: prefs.opts.clone(),
            settings_tab: Default::default(),
            settings_q: String::new(),
            often_seen: None,
            settings_at: None,
            settings_pick: None,
            proxy_buf: None,
            video_on: prefs.opts.video,
            video_h: if VIDEO_HEIGHTS.contains(&prefs.opts.video_h) { prefs.opts.video_h } else { VIDEO_HEIGHTS[0] },
            #[cfg(feature = "video")]
            video: None,
            media,
            discord: crate::discord::Discord::new(),
            scrobbler: Default::default(),
            sources: Default::default(),
            history: Default::default(),
            stats_ui: Default::default(),
            party: Default::default(),
            sp: Default::default(),
            party_open: None,
            party_btn: Rect::NOTHING,
            im: Default::default(),
            party_code: String::new(),
            devs: Default::default(),
            me: prefs.me.clone(),
            guest: Some(prefs.guest).filter(|g| !g.is_empty()).unwrap_or_else(|| format!("Guest {:04}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) % 10_000)),
            private: None,
            connect: Default::default(),
            sleep: Default::default(),
            auto_sleep: Default::default(),
            headless: false,
            faded: false,
            seek_run: (0., f64::NEG_INFINITY, 0),
            started: false,
            delete_ask: None,
            clear_ask: None,
            history_ask: false,
            disco: None,
            pl_pick: None,
            pl_new_only: false,
            name_ask: None,
            link: None,
            pl_ctx: None,
            picked: Default::default(),
            pick_anchor: 0,
            pick_scope: None,
            clip: Default::default(),
            lfm_buf: None,
            setup,
            phone: Default::default(),
            filled_song: String::new(),
            #[cfg(target_os = "ios")]
            mirror_played: None,
        };
        // Opens in its colours, or everything would be drawn in the default ones first and change.
        app.t = app.wanted_theme(&cc.egui_ctx);
        app.theme_anim = (app.t, app.t, 0.);
        visuals(&cc.egui_ctx, &app.t);
        if let Some(saved) = saved {
            app.party_rejoin_later(&cc.egui_ctx, saved);
        }
        app
    }

    /// A clipped child `Ui` covering `rect`.
    pub fn region(ui: &mut Ui, rect: Rect) -> Ui {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child
    }

    /// Software gain applied by the audio engine before the sleep fade.
    /// On Android, system media volume controls loudness unless Independent volume is enabled.
    pub(crate) fn engine_volume(&self) -> f32 {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if !self.opts.independent_volume {
            return 1.0;
        }
        self.volume
    }

    pub(crate) fn apply_volume(&self) {
        self.pl.engine.set_volume(self.engine_volume() * self.fade());
    }

    /// Name of the first signed-in account, if any.
    pub(crate) fn user_name(&self) -> Option<String> {
        match &*self.data.status.lock() {
            State::Ready(s) => [&s.youtube, &s.spotify].into_iter().filter(|s| s.logged_in).find_map(|s| s.user.as_ref().map(|u| u.name.clone())),
            _ => None,
        }
    }

    /// Global profile display name, falling back to the signed-in provider account name.
    pub fn profile_name(&self) -> Option<String> {
        let n = crate::profile::name();
        if !n.is_empty() { Some(n) } else { self.user_name() }
    }

    /// Draws the Serafin logo (flat, 3D, fuzzy or glass) with optional visualizer pulse, and updates the window icon.
    pub(crate) fn draw_brand_logo(&self, ui: &mut Ui, center: egui::Pos2) {
        let (t, ctx, p) = (self.t, ui.ctx().clone(), ui.painter().clone());
        let (scale, flash) = if self.opts.viz_logo {
            let lv = crate::viz::levels(&ctx, &self.pl.engine);
            crate::viz::repaint_at_most(&ctx, &lv, 30.);
            crate::viz::pulse(&p, center, t.ax, &lv)
        } else {
            (1., 0.)
        };
        let logo = self.opts.logo;
        match logo {
            1 => crate::logo3d::show(ui, center, 28., scale, t.ax),
            2.. => crate::logo3d::show_still(ui, center, 28., scale, t.ax, logo > 2),
            // Rasterised at the pulse's largest size (~1.32x).
            0 => icon_scaled(ui, icon!("serafin"), center, 40., scale * 0.75, t.ax.lerp_to_gamma(Color32::WHITE, flash)),
        }
        // Only a change (or the first frame) needs the command; the main.rs builder icon covers the flat default until then.
        let wid = egui::Id::unique("window-icon");
        if ctx.data(|d| d.get_temp::<u8>(wid)) != Some(logo) {
            ctx.data_mut(|d| d.insert_temp(wid, logo));
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(crate::logo3d::window_icon(logo))));
            crate::logo3d::install_launcher_icon(logo);
        }
    }

    /// Drag area, minimize/maximize/close and the edge resize grips for the borderless window. Returns the width the buttons take.
    pub(crate) fn window_controls(&self, ui: &mut Ui, tb: Rect) -> f32 {
        self.window_controls_in(ui, tb, tb, 0.)
    }

    /// `over`: how far the player card is out under the buttons, 0..1; there they match its own header buttons.
    fn window_controls_in(&self, ui: &mut Ui, tb: Rect, drag_rect: Rect, over: f32) -> f32 {
        use egui::{Stroke, StrokeKind, ViewportCommand as Cmd};
        let (t, ctx, p) = (self.t, ui.ctx().clone(), ui.painter().clone());
        let liquid = crate::glass::liquid_on();
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let cy = if liquid { tb.min.y + BAR_Y } else { tb.center().y };
        // The player card's 10pt inset plus its buttons' 10pt margin.
        let edge = 20.;
        let wc_pill = Rect::from_min_size(pos2(tb.max.x - edge - 102., cy - 16.), vec2(102., 32.));
        let nav_zone = ctx.data(|d| d.get_temp::<Rect>(Id::NULL.with("tb-nav-rect"))).unwrap_or(Rect::from_min_size(tb.min, vec2(136., tb.height())));
        let wc_zone = if liquid { wc_pill } else { Rect::from_min_max(pos2(tb.max.x - 3. * 34. - 10., tb.min.y), tb.max) };
        // The bar sits under its own buttons and search pill.
        window_drag(ui, drag_rect, "tb-drag", &[self.search_bar, self.me_btn, self.eq_btn, self.party_btn, nav_zone, wc_zone]);
        if liquid {
            let card = ctx.data(|d| d.get_temp::<Theme>(crate::player::head_theme_id())).filter(|_| over > 0.5);
            let kind = if card.is_some() { crate::liquid::MaterialKind::Clear } else { crate::liquid::MaterialKind::Regular };
            let t = card.unwrap_or(t);
            let bd = crate::liquid::surface_adaptive(
                &p,
                &t,
                ui.scope_id().with("wc-capsule"),
                wc_pill,
                crate::glass::capsule((wc_pill.width(), wc_pill.height())),
                16.,
                kind,
                1.0,
                None,
                None,
                true,
            );
            let wt = bd.ink_theme(&t);
            let slot_w = wc_pill.width() / 3.;
            for (i, key) in ["min", "max", "close"].into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(wc_pill.min.x + i as f32 * slot_w, wc_pill.min.y), vec2(slot_w, wc_pill.height()));
                let resp = ui.interact(r, ui.scope_id().with(("wc", key)), egui::Sense::click());
                let red = key == "close" && resp.hovered();
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    let hr = r.shrink(3.);
                    let hov_bg = if red {
                        Color32::from_rgb(0xD9, 0x45, 0x45)
                    } else if resp.is_pointer_button_down_on() {
                        crate::liquid::SurfaceColors::glass_strong_fill(bd.darkness)
                    } else {
                        crate::liquid::SurfaceColors::glass_fill(bd.darkness)
                    };
                    p.rect_filled(hr, rad(hr.height() * 0.5), hov_bg);
                }
                let c = r.center();
                let col = if red { Color32::WHITE } else if resp.hovered() || card.is_some() { wt.tx } else { wt.tm };
                let st = Stroke::new(1.35, col);
                match key {
                    "close" => icon(ui, icon!("x"), c, 13.5, col),
                    "min" => { p.hline(c.x - 5.0..=c.x + 5.0, c.y + 0.5, st); }
                    _ if max => {
                        p.rect_stroke(Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(7.5, 7.5)), rad(1.5), st, StrokeKind::Middle);
                        p.line(vec![pos2(c.x - 0.5, c.y - 4.0), pos2(c.x + 4.0, c.y - 4.0), pos2(c.x + 4.0, c.y + 0.5)], st);
                    }
                    _ => { p.rect_stroke(Rect::from_center_size(c, vec2(9.5, 9.5)), rad(2.), st, StrokeKind::Middle); }
                }
                if resp.clicked() {
                    ctx.send_viewport_cmd(match key {
                        "close" => Cmd::Close,
                        "max" => Cmd::Maximized(!max),
                        _ => Cmd::Minimized(true),
                    });
                }
            }
            return 102. + edge;
        }
        for (i, key) in ["close", "max", "min"].into_iter().enumerate() {
            let r = Rect::from_center_size(pos2(tb.max.x - 10. - 17. - 34. * i as f32, cy), vec2(34., 32.));
            let resp = ui.interact(r, ui.scope_id().with(("wc", key)), egui::Sense::click());
            let red = key == "close" && resp.hovered();
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                let hov_bg = if red {
                    Color32::from_rgb(0xD9, 0x45, 0x45)
                } else if resp.is_pointer_button_down_on() {
                    t.s3
                } else {
                    t.s2
                };
                p.rect_filled(r, rad(8.), hov_bg);
            }
            let c = r.center();
            let col = if red { Color32::WHITE } else if resp.hovered() { t.tx } else { t.tm };
            let st = Stroke::new(1.3, col);
            match key {
                "close" => icon(ui, icon!("x"), c, 14., col),
                "min" => { p.hline(c.x - 5.5..=c.x + 5.5, c.y + 0.5, st); }
                _ if max => {
                    p.rect_stroke(Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(8., 8.)), rad(1.5), st, StrokeKind::Middle);
                    p.line(vec![pos2(c.x - 0.5, c.y - 4.5), pos2(c.x + 4.5, c.y - 4.5), pos2(c.x + 4.5, c.y + 0.5)], st);
                }
                _ => { p.rect_stroke(Rect::from_center_size(c, vec2(10., 10.)), rad(2.), st, StrokeKind::Middle); }
            }
            if resp.clicked() {
                ctx.send_viewport_cmd(match key {
                    "close" => Cmd::Close,
                    "max" => Cmd::Maximized(!max),
                    _ => Cmd::Minimized(true),
                });
            }
        }
        3. * 34. + 10.
    }

    fn titlebar(&mut self, ui: &mut Ui, tb: Rect, page_r: Rect) {
        let t = self.t;
        let liquid = crate::glass::liquid_on();
        let mut owned = App::region(ui, tb);
        if liquid {
            // Room for the shadow of the glass buttons, which falls below the bar.
            owned.set_clip_rect(tb.with_max_y(tb.max.y + 30.).intersect(ui.clip_rect()));
        }
        let ui = &mut owned;
        let ctx = ui.ctx().clone();
        let cy = if liquid { tb.min.y + BAR_Y } else { tb.center().y };

        // Own title bar: the bar drags the window, double-click maximizes, and the buttons sit at the right edge.
        let csd = self.opts.custom_titlebar;
        let drag_tb = if liquid { Rect::from_min_max(pos2(page_r.min.x, tb.min.y), pos2(page_r.max.x, tb.max.y)) } else { tb };
        let off = if csd { self.window_controls_in(ui, tb, drag_tb, if liquid { anim(&ctx, "player", self.player_open && self.has_song()) } else { 0. }) } else { 0. };

        let p = ui.painter().clone();

        // Left: in liquid glass mode the logo lives in the floating sidebar rail, and the nav pill floats over the page's top-left.
        let nav_right = if liquid {
            let nav_r = Rect::from_min_size(pos2(page_r.min.x + 16., cy - 17.), vec2(72., 34.));
            ctx.data_mut(|d| d.insert_temp(Id::NULL.with("tb-nav-rect"), nav_r));
            let items = [
                (icon!("back"), 16., t.tx, !self.back.is_empty()),
                (icon!("fwd"), 16., t.tx, !self.fwd.is_empty()),
            ];
            match crate::liquid::button_group_icons(ui, &t, "tb-nav", nav_r, &items) {
                Some(0) => self.back(),
                Some(1) => self.forward(),
                _ => {}
            }
            nav_r.max.x
        } else {
            self.draw_brand_logo(ui, pos2(tb.min.x + 30., cy));
            ctx.data_mut(|d| d.insert_temp(Id::NULL.with("tb-nav-rect"), Rect::from_min_size(tb.min, vec2(136., tb.height()))));
            if icon_button(ui, &t, "back", pos2(tb.min.x + 71., cy), 32., icon!("back"), 16., if self.back.is_empty() { t.tf } else { t.tm }).clicked() {
                self.back();
            }
            if icon_button(ui, &t, "fwd", pos2(tb.min.x + 105., cy), 32., icon!("fwd"), 16., if self.fwd.is_empty() { t.tf } else { t.tm }).clicked() {
                self.forward();
            }
            tb.min.x + 125.
        };

        // Right cluster, laid out from the right edge of the floating canvas (respecting window controls when the player is closed).
        self.data.status.ensure(&ctx, crate::backend::status);
        if matches!(&*self.data.status.lock(), State::Ready(_)) {
            let me = (self.profile_name().unwrap_or_default(), crate::profile::picture_uri().unwrap_or_default());
            if self.me != me {
                self.me = me;
            }
        }
        let btn_s = if liquid { 34. } else { 32. };
        let right_edge = if liquid {
            let limit = if csd { page_r.max.x.min(tb.max.x - off) } else { page_r.max.x };
            limit - 16.
        } else {
            tb.max.x - 12. - off
        };
        let me = Rect::from_center_size(pos2(right_edge - btn_s * 0.5, cy), vec2(btn_s, btn_s));
        self.me_btn = me;
        let r = if liquid {
            let tint = self.me_menu.is_some().then(|| crate::liquid::SurfaceColors::glass_strong_fill(t.dark as u8 as f32));
            let ink = if self.me_menu.is_some() { t.tx } else { t.tm };
            crate::liquid::desktop_icon_button(ui, &t, "me", me, icon!("gear"), 18., crate::liquid::MaterialKind::Regular, tint, ink, true)
        } else {
            let r = tonal(ui, &t, "me", me, 16., None);
            if self.me_menu.is_some() {
                p.rect_filled(me, rad(16.), t.s2);
            }
            icon(ui, icon!("gear"), me.center(), 18., t.tm);
            r
        };
        if r.double_clicked() {
            self.me_menu = None;
            self.open_settings(&ctx, crate::settings::Tab::Me);
        } else if r.clicked() {
            if self.me_menu.is_some() {
                self.me_menu = None;
            } else {
                (self.palette, self.ctx_menu, self.lib_menu, self.vol_open, self.party_open, self.eq_open) = (None, None, false, false, None, None);
                self.me_menu = Some(ctx.input(|i| i.time));
            }
        }
        if self.private.is_some() {
            let c = me.center() + vec2(9., 9.);
            p.circle_filled(c, 8., t.s2);
            p.circle_filled(c, 6.5, t.ax);
            icon(ui, icon!("lock"), c, 9., t.on_ax);
        }
        let eqb = Rect::from_center_size(pos2(me.min.x - 6. - btn_s * 0.5, cy), vec2(btn_s, btn_s));
        self.eq_btn = eqb;
        let eq_ink = if self.opts.eq_now().neutral() { t.tm } else { t.ax };
        let r = if liquid {
            let tint = self.eq_open.is_some().then(|| crate::liquid::SurfaceColors::glass_strong_fill(t.dark as u8 as f32));
            crate::liquid::desktop_icon_button(ui, &t, "eq", eqb, icon!("eq"), 18., crate::liquid::MaterialKind::Regular, tint, eq_ink, true)
        } else {
            let r = tonal(ui, &t, "eq", eqb, 16., None);
            if self.eq_open.is_some() {
                p.rect_filled(eqb, rad(16.), t.s2);
            }
            icon(ui, icon!("eq"), eqb.center(), 18., eq_ink);
            r
        };
        if r.clicked() {
            self.toggle_eq(&ctx);
        }
        let party_w = self.party_button(ui, eqb.min.x - 6., cy, false);

        // Middle: a search pill and the commands button, centred in the floating canvas (liquid) or window (classic).
        let right_left = eqb.min.x - 6. - party_w - 12.;
        let pill_h = if liquid { 34. } else { 32. };
        let (cx, w) = if liquid {
            let span = (right_left - (nav_right + 12.)).max(0.);
            let w = (span - btn_s - 8.).clamp(80., 280.).min((span - btn_s - 8.).max(64.));
            let half = (w + 8. + btn_s) * 0.5;
            let lo = nav_right + 12. + half;
            let hi = (right_left - half).max(lo);
            let mid = page_r.center().x.clamp(lo, hi);
            (mid, w)
        } else {
            let w = (tb.width() - 680. - 2. * off - 40.).clamp(140., 260.);
            (tb.center().x, w)
        };
        let both = Rect::from_center_size(pos2(cx, cy), vec2(w + 8. + btn_s, pill_h));
        self.search_bar = both;
        let pill = Rect::from_min_size(both.min, vec2(w, pill_h));
        let cmdb = Rect::from_min_size(pos2(pill.max.x + 8., both.min.y), vec2(btn_s, pill_h));
        let rc = if liquid {
            crate::liquid::desktop_icon_button(ui, &t, "commands", cmdb, icon!("menu"), 16., crate::liquid::MaterialKind::Regular, None, t.tm, true)
        } else {
            let rc = tonal(ui, &t, "commands", cmdb, 16., Some(t.s2));
            icon(ui, icon!("menu"), cmdb.center(), 16., t.tm);
            rc
        };
        let clicked = rc.clicked();
        rc.tip_unless(self.palette.is_some(), &t, "Commands (Ctrl Shift P)");
        if clicked {
            self.open_palette(&ctx, crate::palette::Mode::Command);
        }
        let r = ui.interact(pill, ui.scope_id().with("pill"), egui::Sense::click());
        if r.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let hot = ctx.calm_bool(r.id.with("hot"), r.hovered(), 0.09);
        self.search_hot = hot;
        let on_search = self.route == Route::Search;
        let pill_t = if liquid {
            let pe = crate::liquid::PressEffect::update(ui, &r, 1.0);
            let body = pe.rect;
            let bd = crate::liquid::surface_adaptive(
                ui.painter(),
                &t,
                r.id,
                body,
                crate::glass::capsule((body.width(), body.height())),
                pill_h * 0.5,
                crate::liquid::MaterialKind::Regular,
                1.0,
                Some(&pe),
                None,
                true,
            );
            if hot > 0.005 {
                p.rect_filled(body, rad(pill_h * 0.5), crate::liquid::SurfaceColors::glass_fill(bd.darkness).gamma_multiply(hot * 0.65));
            }
            if on_search && self.palette.is_none() {
                p.rect_stroke(body, rad(pill_h * 0.5), egui::Stroke::new(1.75, t.ax.gamma_multiply(0.85)), egui::StrokeKind::Inside);
            }
            bd.ink_theme(&t)
        } else {
            p.rect_filled(pill, rad(16.), t.s2.lerp_to_gamma(t.s3, hot));
            if on_search && self.palette.is_none() {
                p.rect_stroke(pill, rad(16.), egui::Stroke::new(1.75, t.ax.gamma_multiply(0.85)), egui::StrokeKind::Inside);
            }
            t
        };
        icon(ui, icon!("search"), pos2(pill.min.x + 20., cy), 16., pill_t.tm);
        // The field keeps what was typed on every page; the x beside it clears it.
        let drafted = !self.search_draft.is_empty();
        let mut clear = false;
        if drafted {
            let xr = Rect::from_center_size(pos2(pill.max.x - 20., cy), vec2(24., 24.));
            let xh = ui.interact(xr, ui.scope_id().with("pill-clear"), egui::Sense::click());
            if xh.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            icon(ui, icon!("x"), xr.center(), 14., if xh.hovered() { pill_t.tx } else { pill_t.tm });
            clear = xh.clicked();
        } else {
            let (kbd, kf) = ("Ctrl K", egui::FontId::monospace(10.5));
            p.text(pos2(pill.max.x - 12., cy), egui::Align2::RIGHT_CENTER, kbd, kf, if on_search { pill_t.tm } else { pill_t.tf });
        }
        let tail = if drafted { 38. } else { text_w(&p, "Ctrl K", egui::FontId::monospace(10.5)) + 8. };
        let text = trunc(&p, pos2(pill.min.x + 36., cy), (pill.max.x - 12. - tail - (pill.min.x + 36.)).max(0.), if drafted { self.search_draft.as_str() } else { "Search" }, font(13.), if drafted { pill_t.tx } else { pill_t.tm });
        // The caret of the field this stands for, where the overlay's own appears as it opens.
        if on_search && self.palette.is_none() && ctx.input(|i| i.focused) {
            let (now, calm) = (ctx.input(|i| i.time), reduced_motion());
            if calm || now % 1. < 0.5 {
                let x = if drafted { text.max.x } else { text.min.x };
                p.vline(x, text.y_range().expand(1.5), egui::Stroke::new(2., t.ax));
            }
            if !calm {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(0.5 - now % 0.5));
            }
        }
        if clear {
            self.search_draft.clear();
            if on_search && !self.submitted.is_empty() {
                self.set_query("");
            }
        } else if r.clicked() {
            self.open_palette(&ctx, crate::palette::Mode::Search);
        }
    }

    /// Account dropdown under the profile button: right-aligned, fades in with a 6px rise. Closes on Esc, an outside press or a pick.
    fn me_dropdown(&mut self, ctx: &Context) {
        let liquid = crate::glass::liquid_on();
        let mut open = self.me_menu.is_some();
        if !liquid && !open {
            return;
        }
        if open && (self.palette_live() || self.ctx_menu.is_some() || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
            self.me_menu = None;
            open = false;
        }
        if !liquid && !open {
            return;
        }
        let (t, now) = (self.t, ctx.input(|i| i.time));
        let k = if let Some(t0) = self.me_menu {
            if reduced_motion() { 1. } else { ease_out((((now - t0) / 0.14) as f32).min(1.)) }
        } else {
            0.
        };
        if open && k < 1. {
            ctx.request_repaint();
        }
        const ITEMS: [(&str, &str); 4] = [("Settings", icon!("mgear")), ("Accounts", icon!("macct")), ("Keyboard shortcuts", icon!("mkeys")), ("Spotify import", icon!("mspot"))];
        let scr = ctx.content_rect();
        let menu_h = 6. + 52. + (ITEMS.len() + 1) as f32 * 35. - 1. + 6.;
        let full_rect = crate::liquid::popover_anchor(scr, self.me_btn, vec2(220., menu_h));
        if open && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !full_rect.contains(p) && !self.me_btn.contains(p))) {
            self.me_menu = None;
            open = false;
        }
        let morph = if liquid {
            let anchor = if self.me_btn.is_positive() { self.me_btn } else { Rect::from_center_size(full_rect.right_top(), vec2(32., 32.)) };
            let m = crate::liquid::popup_morph(ctx, Id::unique("me-menu"), open, anchor, full_rect, 18.);
            if !open && !m.live {
                return;
            }
            Some(m)
        } else {
            if !open {
                return;
            }
            None
        };
        let non_liquid_rect = full_rect.translate(vec2(0., 6. * (1. - k)));
        let mut picked = None;
        let mut private = self.private.is_some();
        if open {
            crate::modal::popup(ctx, full_rect);
        }
        let area_pos = morph.map_or(non_liquid_rect.min, |m| m.rect.min);
        egui::Area::new(Id::unique("me-menu")).order(egui::Order::Foreground).interactable(open).fixed_pos(area_pos).show(ctx, |ui| {
            if open {
                ui.allocate_rect(morph.map_or(non_liquid_rect, |m| m.rect), egui::Sense::click_and_drag()); // clicks on the menu must not reach what lies beneath
            }
            let mut draw_body = |ui: &mut Ui, rect: Rect| {
                let p = ui.painter().clone();
                let on_glass = crate::liquid::is_on_glass();
                let row_hot = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s3 };
                let name = self.profile_name().unwrap_or_else(|| "Not signed in".into());
                trunc(&p, pos2(rect.min.x + 16., rect.min.y + 6. + 16.), rect.width() - 32., &name, font_w(13., Weight::Bold), t.tx);
                trunc(&p, pos2(rect.min.x + 16., rect.min.y + 6. + 34.), rect.width() - 32., "YouTube Music · Spotify", font(12.), t.tm);
                let sense = if open { egui::Sense::click() } else { egui::Sense::hover() };
                for (i, (label, ic)) in ITEMS.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(rect.min.x + 6., rect.min.y + 6. + 52. + i as f32 * 35.), vec2(rect.width() - 12., 34.));
                    let resp = ui.interact(r, ui.scope_id().with(i), sense);
                    if open && resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        p.rect_filled(r, rad(if on_glass { 12. } else { 8. }), row_hot);
                    }
                    icon(ui, ic, pos2(r.min.x + 19., r.center().y), 16., t.tm);
                    trunc(&p, pos2(r.min.x + 36., r.center().y), r.width() - 46., label, font(13.), t.tx);
                    if open && resp.clicked() {
                        picked = Some(i);
                    }
                }
                let y = rect.min.y + 6. + 52. + ITEMS.len() as f32 * 35.;
                icon(ui, icon!("mpriv"), pos2(rect.min.x + 25., y + 17.), 16., t.tm);
                trunc(&p, pos2(rect.min.x + 42., y + 17.), rect.width() - 42. - 16. - 48., "Private session", font(13.), t.tx);
                crate::settings::toggle(ui, &t, "me-private", rect.max.x - 16., y + 17., &mut private);
            };
            if let Some(m) = morph {
                let bg_p = ui.painter().clone().with_clip_rect(scr);
                crate::liquid::popover_bg(&bg_p, &t, m.rect, m.radius, m.presence);
                if m.content_alpha > 0.01 {
                    ui.set_clip_rect(m.rect.shrink(1.0).intersect(scr));
                    ui.set_opacity(m.content_alpha);
                    crate::liquid::with_on_glass(true, || draw_body(ui, full_rect.translate(m.content_offset)));
                }
            } else {
                ui.set_opacity(k);
                let p = ui.painter().clone().with_clip_rect(scr);
                shadow(&p, non_liquid_rect, 14., 16, 40, 102);
                p.rect_filled(non_liquid_rect, rad(14.), t.s2);
                p.rect_stroke(non_liquid_rect, rad(14.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
                ui.set_clip_rect(scr);
                draw_body(ui, non_liquid_rect);
            }
        });
        if open && private != self.private.is_some() {
            self.private = private.then(std::time::Instant::now);
        }
        let Some(i) = picked.filter(|_| open) else { return };
        self.me_menu = None;
        match i {
            0 | 1 | 2 => {
                match i {
                    2 => self.show_setting(ctx, crate::settings::Tab::Keys, "Keyboard shortcuts"),
                    _ => self.open_settings(ctx, [crate::settings::Tab::Me, crate::settings::Tab::Accounts][i]),
                }
            }
            _ => self.go(Route::Import),
        }
    }

    /// Floating pill, centred on the window, shown while the player is collapsed.
    fn mini(&mut self, ui: &mut Ui, full: Rect, shown: f32) {
        let t = self.t;
        let liquid = crate::glass::liquid_on();
        let (w, h) = ((full.width() - 32.).min(760.), 64.);
        let rise = (1. - shown) * (h + 24.);
        let rect = Rect::from_min_size(pos2(full.center().x - w / 2., full.max.y - 14. - h + rise), vec2(w, h));
        let ui = &mut Self::region(ui, full);
        ui.set_opacity(shown);
        // Registered before the buttons so it sits above the page but below them: swallows clicks on the bar's background.
        ui.interact(rect, ui.scope_id().with("mini-block"), egui::Sense::click_and_drag());
        let p = ui.painter().clone();
        let (mt, div_col, pill_on_col, track_empty) = if liquid {
            crate::glass::new_layer(ui.ctx());
            let bd = crate::liquid::surface_adaptive(
                &p,
                &t,
                ui.scope_id().with("desktop-mini"),
                rect,
                crate::glass::capsule((rect.width(), rect.height())),
                32.,
                crate::liquid::MaterialKind::Regular,
                shown,
                None,
                None,
                true,
            );
            (
                bd.ink_theme(&t),
                crate::liquid::SurfaceColors::glass_separator(bd.darkness),
                crate::liquid::SurfaceColors::glass_fill(bd.darkness),
                crate::liquid::SurfaceColors::glass_strong_fill(bd.darkness),
            )
        } else {
            shadow(&p, rect, 32., 10, 28, 82);
            p.rect_filled(rect, rad(32.), t.s2);
            p.rect_stroke(rect, rad(32.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
            (t, t.s3, t.tx.gamma_multiply(0.24), t.s3)
        };
        let tc = rect.center().y;
        let mut draw_mini = |ui: &mut Ui| {
            // Transport: shuffle, prev, play, next, repeat.
            let x0 = rect.min.x + 40.;
            let play = if self.pl.playing { icon!("pause") } else { icon!("play") };
            for (i, (ic, s)) in [(icon!("shuf"), 16.), (icon!("rw"), 18.), (play, 24.), (icon!("ff"), 18.), (if self.pl.repeat == 2 { icon!("rep1") } else { icon!("rep") }, 16.)].into_iter().enumerate() {
                let c = pos2(x0 + i as f32 * 40., tc);
                let on = match i {
                    0 => self.pl.shuffle,
                    4 => self.pl.repeat != 0,
                    _ => true,
                };
                if matches!(i, 0 | 4) && on {
                    p.circle_filled(c, 18., pill_on_col);
                }
                let buffering = i == 2 && self.pl.buffering();
                if buffering {
                    crate::page::spinner(&p, c, 10., ui.input(|i| i.time) as f32, mt.tx);
                }
                if (i == 1 && self.pl.neighbour(1.).is_none()) || (i == 3 && self.pl.neighbour(-1.).is_none()) {
                    crate::gfx::icon(ui, ic, c, s, mt.tm.gamma_multiply(0.4));
                    continue;
                }
                if glass_button(ui, &mt, ("mini", i), c, 36., ic, s, if buffering { Color32::TRANSPARENT } else if on { mt.tx } else { mt.tm }).clicked() {
                    match i {
                        0 => self.pl.toggle_shuffle(),
                        1 => self.pl.prev(ui.ctx()),
                        2 => self.pl.toggle(ui.ctx()),
                        3 => self.pl.next(ui.ctx()),
                        _ => self.pl.toggle_repeat(),
                    }
                }
            }
            let ldiv = x0 + 160. + 32.;
            p.rect_filled(Rect::from_center_size(pos2(ldiv, tc), vec2(1., 28.)), 0., div_col);

            // Right cluster: favourite, lyrics, queue, volume (the track block opens the sidebar).
            let rx = rect.max.x - 40.;
            let at = |i: usize| pos2(rx - (3 - i) as f32 * 40., tc);
            let rdiv = at(0).x - 32.;
            p.rect_filled(Rect::from_center_size(pos2(rdiv, tc), vec2(1., 28.)), 0., div_col);
            if glass_button(ui, &mt, "mini-fav", at(0), 36., if self.pl.liked { icon!("starf") } else { icon!("star") }, 18., if self.pl.liked { mt.ax } else { mt.tx }).clicked() {
                self.pl.set_like(ui.ctx());
            }
            if glass_button(ui, &mt, "mini-lyr", at(1), 36., icon!("lyr"), 18., mt.tx).clicked() {
                self.set_player(Some(PlayerView::Lyrics));
            }
            if glass_button(ui, &mt, "mini-que", at(2), 36., icon!("quef"), 18., mt.tx).clicked() {
                self.set_player(Some(PlayerView::Queue));
            }
            let vol_btn = Rect::from_center_size(at(3), vec2(36., 36.));
            let vol_resp = glass_button(ui, &mt, "mini-vol", at(3), 36., if self.volume < 0.35 { icon!("vlo") } else { icon!("vhi") }, 18., mt.tx);
            if vol_resp.clicked() {
                self.vol_open = !self.vol_open;
            }
            let pop = Rect::from_center_size(pos2(vol_btn.center().x, rect.min.y - 8. - 70.), vec2(44., 140.));
            let hover = ui.input(|i| i.pointer.hover_pos());
            let wheel = std::mem::take(&mut self.mini_wheel);
            if wheel != 0. && hover.is_some_and(|h| vol_btn.contains(h) || (self.vol_open && pop.contains(h))) {
                self.volume = (self.volume + wheel * 40. / self.opts.scroll_speed as f32 / 1000.).clamp(0., 1.);
                self.push_volume();
            }
            let pct = format!("{}", (self.volume * 100.).round());
            if wheel != 0. {
                self.vol_wheel_at = ui.input(|i| i.time);
            }
            let scrolling = ui.input(|i| i.time) - self.vol_wheel_at < 0.8;
            if !self.vol_open {
                crate::tip::tip(&vol_resp, &t, &pct, scrolling && vol_btn.contains(hover.unwrap_or_default()));
                if scrolling {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
            }

            // Track: cover + title/artist over a thin progress line; opens the sidebar.
            let sec = Rect::from_min_max(pos2(ldiv + 10., rect.min.y + 6.), pos2(rdiv - 10., rect.max.y - 6.));
            let who_clicked = if liquid {
                crate::liquid::plain_press_button(ui, &mt, "mini-who", sec, 14., Color32::TRANSPARENT, true).0.clicked()
            } else {
                tonal(ui, &mt, "mini-who", sec, 14., None).clicked()
            };
            if who_clicked {
                self.set_player(Some(PlayerView::Art));
            }
            let cy = tc - 4.;
            self.thumb(ui, self.pl.song().and_then(|s| s.thumbnail.as_deref()), Rect::from_center_size(pos2(sec.min.x + 8. + 18., cy), vec2(36., 36.)), 6.);
            let (tx, tw) = (sec.min.x + 8. + 36. + 10., sec.width() - 8. - 36. - 10. - 8.);
            let (title, artist) = self.pl.song().map_or(("Nothing playing".to_string(), String::new()), |s| (s.title.clone(), s.artist_line().to_string()));
            trunc(&p, pos2(tx, cy - 8.), tw, &title, font_w(13., Weight::Semi), mt.tx);
            trunc(&p, pos2(tx, cy + 9.), tw, &artist, font(12.), mt.tm);
            let bar = Rect::from_min_max(pos2(sec.min.x + 8., rect.max.y - 13.), pos2(sec.max.x - 8., rect.max.y - 11.));
            p.rect_filled(bar, rad(1.), track_empty);
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * self.pl.frac(), bar.height())), rad(1.), mt.tx);

            // Volume popup: vertical slider above the button. Its button toggles it; it closes once the pointer leaves both (not while dragging).
            let down = ui.input(|i| i.pointer.primary_down());
            let away = !hover.is_some_and(|h| vol_btn.union(pop).expand(4.).contains(h)) && !down;
            self.vol_open = shown > 0.9 && self.vol_open && !away;
            if self.vol_open {
                if liquid {
                    crate::liquid::popover_bg(&p, &t, pop, 22., 1.0);
                    p.text(pos2(pop.center().x, pop.max.y - 16.), egui::Align2::CENTER_CENTER, &pct, font_w(11., Weight::Medium), t.tm);
                    let slider_r = Rect::from_x_y_ranges(pop.min.x + 4.0..=pop.max.x - 4.0, pop.min.y + 12.0..=pop.max.y - 30.0);
                    let (changed, _, _) = crate::liquid::vslider_desktop(ui, &t, "mini-vol-slider", slider_r, &mut self.volume, 0.0, 1.0, 0.7);
                    if changed {
                        self.push_volume();
                    }
                } else {
                    shadow(&p, pop, 22., 6, 20, 70);
                    p.rect_filled(pop, rad(22.), t.s2);
                    p.rect_stroke(pop, rad(22.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
                    let track = Rect::from_x_y_ranges(pop.center().x - 2.0..=pop.center().x + 2.0, pop.min.y + 16.0..=pop.max.y - 34.0);
                    p.text(pos2(pop.center().x, pop.max.y - 16.), egui::Align2::CENTER_CENTER, &pct, font_w(11., Weight::Medium), t.tm);
                    let r = ui.interact(track.expand2(vec2(14., 8.)), ui.scope_id().with("mini-vol-slider"), egui::Sense::click_and_drag());
                    if let (true, Some(pt)) = (r.is_pointer_button_down_on(), r.interact_pointer_pos()) {
                        self.volume = ((track.max.y - pt.y) / track.height()).clamp(0., 1.);
                        self.push_volume();
                    }
                    p.rect_filled(track, rad(2.), t.s3);
                    p.rect_filled(Rect::from_min_max(pos2(track.min.x, track.max.y - track.height() * self.volume), track.max), rad(2.), t.tx);
                }
            }
        };
        if liquid {
            crate::liquid::with_on_glass(true, || draw_mini(ui));
        } else {
            draw_mini(ui);
        }
    }

    /// Fade over the collapsed card's sliver (classic) or floating glass handle pill (liquid) with a chevron; click reopens.
    fn peek(&mut self, ui: &mut Ui, pl_r: Rect, shown: f32) {
        let t = self.t;
        if crate::glass::liquid_on() {
            if shown <= 0.01 {
                return;
            }
            let full_right = ui.ctx().content_rect().max.x;
            let pill = Rect::from_center_size(pos2(full_right - 10. - 17. + (1. - shown) * 48., pl_r.center().y), vec2(34., 76.));
            let hot = ui.interact(pill, ui.scope_id().with("peek"), egui::Sense::click());
            if hot.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let h = ui.ctx().calm_bool_ease(ui.scope_id().with("peek-h"), hot.hovered(), 0.15, ease_out);
            let pe = crate::liquid::PressEffect::update(ui, &hot, 1.0);
            let body = pe.rect;
            let body_rad = body.width().min(body.height()) * 0.5;
            let bd = crate::liquid::surface_adaptive(
                ui.painter(),
                &t,
                hot.id,
                body,
                crate::glass::capsule((body.width(), body.height())),
                body_rad,
                crate::liquid::MaterialKind::Regular,
                shown,
                Some(&pe),
                None,
                true,
            );
            if h > 0.005 {
                ui.painter().rect_filled(body, rad(body_rad), crate::liquid::SurfaceColors::glass_fill(bd.darkness).gamma_multiply(h * 0.65 * shown));
            }
            let nudge = -2. * h;
            let ink = bd.adapt_ink(&t, t.tx).gamma_multiply(shown);
            icon_scaled(ui, icon!("back"), pos2(body.center().x + nudge, body.center().y), 20., pe.scale, ink);
            crate::tip::tip(&hot, &t, "Show player", false);
            if hot.clicked() {
                self.set_player(Some(self.view));
            }
            return;
        }
        let c = Rect::from_min_max(pos2(pl_r.min.x + 10., pl_r.min.y), pos2(pl_r.min.x + self.player_w - 10., pl_r.max.y - 10.));
        let sliver = Rect::from_min_max(c.min, pos2(c.min.x + PEEK_W, c.max.y));
        let ui = &mut Self::region(ui, sliver.intersect(ui.max_rect()));
        let hot = ui.interact(sliver, ui.scope_id().with("peek"), egui::Sense::click());
        if hot.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let h = ui.ctx().calm_bool_ease(ui.scope_id().with("peek-h"), hot.hovered(), 0.15, ease_out);
        let (a_l, a_r) = (1., lerp(0.62..=0.78, h));
        // Outline with 18px rounded left corners, as (point, outward normal). A 1px transparent ring
        // offset along each normal gives the mesh an anti-aliased edge, which strips alone cannot.
        let (r, seg) = (18., 12);
        let (x0, x1, y0, y1) = (sliver.min.x, sliver.max.x, sliver.min.y, sliver.max.y);
        let mut edge = Vec::with_capacity(2 * seg + 4);
        for i in 0..=seg {
            let th = std::f32::consts::FRAC_PI_2 * i as f32 / seg as f32;
            let (s, c) = (th.sin(), th.cos());
            edge.push((pos2(x0 + r - r * s, y0 + r - r * c), vec2(-s, -c)));
        }
        for i in 0..=seg {
            let th = std::f32::consts::FRAC_PI_2 * i as f32 / seg as f32;
            let (s, c) = (th.sin(), th.cos());
            edge.push((pos2(x0 + r - r * c, y1 - r + r * s), vec2(-c, s)));
        }
        edge.push((pos2(x1, y1), vec2(0., 1.)));
        edge.push((pos2(x1, y0), vec2(0., -1.)));
        let m_pts = edge.len();
        let fw = 1.;
        let mut m = egui::Mesh::default();
        let bg = self.page_bg();
        let col = |x: f32, k: f32| bg.gamma_multiply(lerp(a_l..=a_r, ((x - x0) / sliver.width()).clamp(0., 1.)) * shown * k);
        for &(p, _) in &edge {
            m.colored_vertex(p, col(p.x, 1.));
        }
        for &(p, nrm) in &edge {
            m.colored_vertex(p + nrm * fw, col(p.x, 0.));
        }
        for k in 1..m_pts as u32 - 1 {
            m.add_triangle(0, k, k + 1);
        }
        for k in 0..m_pts as u32 {
            let (a, b) = (k, (k + 1) % m_pts as u32);
            let (oa, ob) = (a + m_pts as u32, b + m_pts as u32);
            m.add_triangle(a, b, ob);
            m.add_triangle(a, ob, oa);
        }
        ui.painter().add(m);
        let nudge = -2. * h;
        let mut g = ui.new_child(UiBuilder::new().max_rect(sliver));
        g.set_opacity(shown);
        icon(&g, icon!("back"), pos2(sliver.center().x + nudge, sliver.center().y), 22., if t.dark { Color32::from_gray(250) } else { Color32::from_gray(20) });
        if hot.clicked() {
            self.set_player(Some(self.view));
        }
    }

    pub(crate) fn here(&self) -> Loc {
        Loc { route: self.route, sel: self.sel.clone(), song: self.song.clone(), origin: self.origin.clone(), search: self.phone.dock.searching, tab: self.phone.dock.tab, query: if self.route == Route::Search { self.submitted.clone() } else { String::new() } }
    }

    /// Swaps the shown page with `l` without touching history, to draw a page that was just left.
    pub(crate) fn swap_loc(&mut self, l: &mut Loc) {
        std::mem::swap(&mut self.route, &mut l.route);
        std::mem::swap(&mut self.sel, &mut l.sel);
        std::mem::swap(&mut self.song, &mut l.song);
        std::mem::swap(&mut self.origin, &mut l.origin);
    }

    pub fn reload_custom(&mut self) {
        self.custom = self.opts.theme_file.then(crate::theme::load_custom).flatten();
        self.custom_seen = crate::theme::mtime();
    }

    /// Sleep-timer fade factor: 1 unless the fade is on and the timer is in its last seconds.
    pub fn fade(&self) -> f32 {
        if self.opts.sleep_fade || crate::phone::is_phone() { self.sleep.fade() } else { 1. }
    }

    /// Sends the user's volume to the engine, lowered by the sleep fade.
    pub fn push_volume(&self) {
        self.apply_volume();
    }

    /// Makes `l` the current page and returns the one it replaced.
    fn restore(&mut self, l: Loc) -> Loc {
        let was = self.here();
        if l.route == Route::Settings && self.route != Route::Settings {
            // Refetch the daemon's settings each time the page opens.
            self.settings_fresh();
        }
        if l.route == Route::Search && !crate::phone::is_phone() {
            self.submitted = l.query.clone();
        }
        (self.route, self.sel, self.song, self.origin, self.phone.dock.tab) = (l.route, l.sel, l.song, l.origin, l.tab);
        self.phone.dock.searching = l.search;
        was
    }

    /// Opens a route that needs no selection (nav, settings, search).
    pub fn go(&mut self, r: Route) {
        if r != self.route {
            let sel = if r == Route::Search { None } else { self.sel.clone() };
            self.open(r, sel);
        }
    }

    /// Opens `r` showing `sel` (endpoint segment, browse id); a no-op if that page is already shown.
    pub fn open(&mut self, r: Route, sel: Option<(&'static str, String)>) {
        let song = self.song.clone();
        self.open_with(r, sel, song);
    }

    fn open_with(&mut self, r: Route, sel: Option<(&'static str, String)>, song: Option<Track>) {
        let origin = self.next_origin.take();
        // A page opened from the player (a title, an artist) is the point: the player folds away to show it, also when that
        // page is already the one behind it.
        if crate::phone::is_phone() {
            self.phone.anim.close();
        }
        // From the search results even the page behind them is somewhere to go.
        if r == self.route && sel == self.sel && !self.phone.dock.searching {
            return;
        }
        self.visit(Loc { route: r, sel, song, origin, search: false, tab: self.phone.dock.tab, query: String::new() });
    }

    /// Makes `l` the current page and records the one left in the back history.
    pub(crate) fn visit(&mut self, l: Loc) {
        let was = self.restore(l);
        if self.back.len() >= 50 {
            self.back.remove(0);
        }
        self.back.push(was);
        self.fwd.clear();
    }

    /// Shows `q` on the Search page as a new history entry, starting fresh on All at the top.
    pub(crate) fn set_query(&mut self, q: &str) {
        self.search_n += 1;
        if self.route == Route::Search && self.submitted != q && !crate::phone::is_phone() {
            let l = Loc { query: q.to_string(), ..self.here() };
            self.visit(l);
        } else {
            self.go(Route::Search);
        }
        self.submitted = q.to_string();
        self.search_draft = q.to_string();
    }

    pub fn open_artist(&mut self, id: &str) {
        self.open(Route::Artist, Some(("artists", id.to_string())));
    }

    /// What playing from the open page is called; `None` where there is nothing to name (the home feed, a single's own page).
    pub(crate) fn origin_here(&self, ctx: &Context) -> Option<Origin> {
        if crate::phone::is_phone() && self.phone.dock.searching {
            return Some(Origin::new("search", "", "search"));
        }
        let name = |id: &str| self.data.detail(ctx, "artists", id).ready().map(|d| d.item.title.clone());
        Some(match (self.route, &self.sel) {
            (Route::Album | Route::Artist, Some((kind, id))) if *kind != "song" => Origin::new(kind, id.clone(), self.data.detail(ctx, kind, id).ready()?.item.title.clone()),
            (Route::Discography, Some((_, id))) => Origin::new("discography", id.clone(), format!("{}'s releases", name(id)?)),
            (Route::LibraryTracks, Some((_, id))) => Origin::new("library", id.clone(), format!("liked songs by {}", name(id)?)),
            (Route::Local, Some((kind @ "local-album", id))) => Origin::new(kind, id.clone(), crate::local::index().albums.iter().find(|a| a.id == *id)?.title.clone()),
            (Route::Local, Some((kind @ "local-artist", id))) => Origin::new(kind, id.clone(), id.clone()),
            (Route::Local, _) => Origin::new("local-songs", "", "Local Music"),
            (Route::Downloads, _) => Origin::new("downloads", "", "Offline listening"),
            (Route::History, _) => Origin::new("history", "", "History"),
            (Route::Search, _) => Origin::new("search", "", "search"),
            (Route::Shelf, Some((_, title))) => Origin::new("shelf", title.clone(), title.clone()),
            _ => return None,
        })
    }

    /// Whether the open page is what's playing: its queue, or on a page with nothing to name, one of its songs.
    pub(crate) fn page_playing(&self, ctx: &Context, tracks: &[Track]) -> bool {
        match self.origin_here(ctx) {
            Some(here) => self.pl.playing_from() == Some(&here),
            None => tracks.iter().any(|x| self.pl.is_current(x)),
        }
    }

    /// Follows the player's top row: to the party, or to the page the queue was started from.
    pub(crate) fn open_from(&mut self, ctx: &Context) {
        match self.pl.from_label().map(|l| l.2) {
            Some(crate::player::FromTap::Party) if crate::phone::is_phone() => crate::phone::party_ui::open_room_sheet(self),
            Some(crate::player::FromTap::Party) => self.party_open = Some(ctx.input(|i| i.time)),
            Some(crate::player::FromTap::Origin) => {
                if let Some(o) = self.pl.from.clone() {
                    self.open_origin(&o);
                }
            }
            _ => {}
        }
    }

    /// Goes to the page the queue was started from.
    pub(crate) fn open_origin(&mut self, o: &Origin) {
        let (route, kind) = match o.kind.as_str() {
            "albums" => (Route::Album, "albums"),
            "playlists" => (Route::Album, "playlists"),
            "spotify" => (Route::Album, "spotify"),
            "artists" => (Route::Artist, "artists"),
            "discography" => (Route::Discography, "discography"),
            "library" => (Route::LibraryTracks, "library"),
            "local-album" => (Route::Local, "local-album"),
            "local-artist" => (Route::Local, "local-artist"),
            "local-songs" => (Route::Local, "local-songs"),
            "shelf" => (Route::Shelf, "shelf"),
            "downloads" => return self.go(Route::Downloads),
            "history" => return self.go(Route::History),
            _ => return,
        };
        self.open(route, Some((kind, o.id.clone())));
    }

    /// Opens `seed`'s radio as a playlist page; nothing starts playing.
    fn start_radio(&mut self, ctx: &Context, seed: RadioSeed) {
        let title = format!("{} Radio", seed.title);
        let id = self.data.start_radio(ctx, seed);
        self.peek = Some(crate::data::Item { r#type: "playlist".into(), id: id.clone(), title, author: Some("Serafin".into()), author_avatar: Some(icon!("serafin").into()), ..Default::default() });
        self.open(Route::Album, Some(("playlists", id)));
    }

    pub fn song_radio(&mut self, ctx: &Context, t: &Track) {
        let id = crate::data::seed_id(&t.source, &t.id, &t.id);
        self.start_radio(ctx, RadioSeed { kind: "song", id, title: t.title.clone(), artist: t.artists.join(", "), thumbnail: t.thumbnail.clone(), track: Some(t.clone()) });
    }

    /// The radio of an album, artist or playlist.
    pub fn item_radio(&mut self, ctx: &Context, it: &crate::data::Item) {
        let (kind, pages) = match it.r#type.as_str() { "album" => ("album", "albums"), "artist" => ("artist", "artists"), _ => ("playlist", "playlists") };
        let loaded = self.data.detail(ctx, pages, &it.id).ready();
        let title = Some(&it.title).filter(|t| !t.is_empty()).or(loaded.as_ref().map(|d| &d.item.title)).cloned().unwrap_or_default();
        let thumbnail = it.thumbnail.clone().or_else(|| loaded.as_ref().and_then(|d| d.item.thumbnail.clone()));
        self.start_radio(ctx, RadioSeed { kind, id: it.id.clone(), title, artist: String::new(), thumbnail, track: None });
    }

    /// Where a radio holding `tracks` would be saved.
    pub fn radio_target(&self, tracks: &[Track]) -> Option<String> {
        crate::data::radio_target(tracks, &self.sources.with_cap("playlist_write"), |s| tracks.iter().any(|t| !self.sources.plan(s, std::slice::from_ref(t)).is_empty()))
    }

    /// Saves the radio page `id` as a real playlist.
    pub fn save_radio(&mut self, ctx: &Context, id: &str) {
        let Some(page) = self.data.detail(ctx, "playlists", id).ready() else { return };
        let Some(source) = self.radio_target(&page.tracks) else { return };
        let (plan, name, image) = (self.sources.plan(&source, &page.tracks), self.sources.name(&source), self.sources.can(&source, "image"));
        self.data.save_radio(ctx, id, source, name, plan, image);
    }

    /// Once a radio is saved, its page (also where it sits in the history) becomes the new playlist's.
    fn follow_saved_radio(&mut self) {
        let Some((old, new)) = self.data.saved_radio.lock().unwrap().take() else { return };
        let history = self.back.iter_mut().chain(&mut self.fwd).map(|l| &mut l.sel);
        for sel in history.chain([&mut self.sel]).flatten().filter(|s| s.1 == old) {
            sel.1 = new.clone();
        }
    }

    pub fn open_album(&mut self, id: &str) {
        self.open(Route::Album, Some(("albums", id.to_string())));
    }

    /// Songs have no page of their own: one on an album opens that album, a single opens as a one-track playlist.
    pub fn open_song(&mut self, t: Track) {
        // A single's page turns into its album once that is looked up, so ask for the same one here, or opening the song
        // again would not match the page shown and would stack another copy in the history.
        let found = self.data.song_infos.lock().unwrap().get(&t.id).cloned().and_then(|r| r.ready());
        match album_of(&t, found.as_deref()) {
            Some(it) => {
                let id = it.id.clone();
                self.peek = Some(it);
                self.open_album(&id)
            }
            None => {
                let sel = Some(("song", t.id.clone()));
                self.open_with(Route::Album, sel, Some(t));
            }
        }
    }

    /// Feed items rarely say which album they are on; once that is looked up, the song's page becomes that album's. Done before
    /// anything of the page is drawn, so there is no frame without either.
    pub(crate) fn song_to_album(&mut self, ctx: &egui::Context) {
        let Some(t) = self.song.as_ref().filter(|t| matches!(self.sel, Some(("song", _))) && matches!(t.source.as_str(), "yt" | "youtube") && !t.id.is_empty()) else { return };
        if let Some(it) = album_of(t, self.data.song_info(ctx, &t.id).ready().as_deref()) {
            self.sel = Some(("albums", it.id.clone()));
            self.song = None;
            self.peek = Some(it);
        }
    }

    /// Starts shuffling on the first batch of library songs, then adds a batch whenever the queue runs low.
    fn take_library_batches(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        /// Songs kept queued ahead of the current one.
        const STOCK: usize = 25;
        let Some((starts, started, rx)) = &mut self.lib_shuffle else { return };
        // Something else was started (or the queue cleared) while shuffling; leave it be and stop.
        if *starts != self.pl.starts {
            self.lib_shuffle = None;
            return;
        }
        if *started && self.pl.left() >= STOCK {
            return;
        }
        match rx.try_recv() {
            Ok(Ok(songs)) if !*started => {
                self.pl.play_tracks(ctx, &songs, 0, true, Some(Origin::new("shuffle", "", "your library")));
                (*starts, *started) = (self.pl.starts, true);
            }
            Ok(Ok(songs)) => self.pl.append_auto(&songs),
            Ok(Err(e)) => {
                crate::toast::error(format!("Couldn't load your library: {e}"));
                self.lib_shuffle = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                if !*started {
                    crate::toast::error("Nothing to play in your library");
                }
                self.lib_shuffle = None;
            }
        }
    }

    /// Plays what an album/playlist/artist plays as soon as its page has loaded (started by a card's play button).
    pub fn resolve_play(&mut self, ctx: &egui::Context) {
        self.take_library_batches(ctx);
        let Some((kind, id)) = self.want_play.clone() else { return };
        let d = self.data.detail(ctx, kind, &id);
        let state = match &*d.lock() {
            State::Ready(p) => Ok((p.songs(), p.item.title.clone())),
            State::Failed(e) => Err(Some(e.clone())),
            _ => Err(None),
        };
        match state {
            Ok((songs, title)) => {
                if songs.is_empty() {
                    crate::toast::error("Nothing to play here");
                } else {
                    self.pl.play_tracks(ctx, &songs, 0, false, Some(Origin::new(kind, id, title)));
                }
                self.want_play = None;
            }
            Err(Some(e)) => {
                crate::toast::error(format!("Couldn't load it: {e}"));
                self.want_play = None;
            }
            Err(None) => {}
        }
    }

    pub(crate) fn back(&mut self) {
        if let Some(l) = self.back.pop() {
            let was = self.restore(l);
            self.fwd.push(was);
        }
    }

    fn forward(&mut self) {
        if let Some(l) = self.fwd.pop() {
            let was = self.restore(l);
            self.back.push(was);
        }
    }

    /// Reattaches to a freshly created window after the previous one was destroyed (hidden to the tray on Wayland):
    /// everything tied to the old egui context is rebuilt, the player and library state carry over.
    pub fn rebind(&mut self, cc: &eframe::CreationContext<'_>) {
        crate::CLOCK.lock().unwrap().window();
        install(&cc.egui_ctx);
        visuals(&cc.egui_ctx, &self.t);
        crate::settings::set_scale(&cc.egui_ctx, self.opts.ui_scale);
        crate::settings::set_scroll_speed(&cc.egui_ctx, self.opts.scroll_speed);
        self.g = Gfx::new();
        #[cfg(feature = "video")]
        {
            self.video = None;
        }
        self.started = false;
        self.im.on = false;
        // A new window opens on the page, not on what was open over it before.
        (self.settings_at, self.devs.open, self.link) = (None, None, None);
        (self.me_menu, self.party_open, self.ctx_menu, self.palette, self.lib_menu, self.vol_open, self.eq_open) = (None, None, None, None, false, false, None);
        self.viewer = None;
        self.pl.reset_clock();
        // On its way out there is nothing left of it to show.
        self.setup.take_if(|s| !s.covers());
        if let Some(s) = &mut self.setup {
            s.reset_clock();
        }
        self.theme_anim.2 = f64::NEG_INFINITY;
    }

    /// One step of the player while no window exists: advances the queue and serves media keys and tray commands.
    /// Deleting a playlist is permanent: ask first, unless Shift is held.
    pub fn confirm_delete(&mut self, ctx: &Context, id: &str) {
        if ctx.input(|i| i.modifiers.shift) {
            return self.delete_now(ctx, id);
        }
        let item = self.data.library_item(id);
        let label = item.as_ref().map_or_else(|| "This playlist".into(), |i| format!("“{}”", i.title));
        let source = self.sources.name(item.and_then(|i| i.source).as_deref().unwrap_or("yt"));
        self.delete_ask = Some((id.into(), label, source));
    }

    /// Deletes the playlist and leaves its page, so nobody is left on a dead one.
    fn delete_now(&mut self, ctx: &Context, id: &str) {
        let dead = |l: &Loc| l.sel.as_ref().is_some_and(|(k, i)| *k == "playlists" && i == id);
        let open = self.route == Route::Album && self.sel.as_ref().is_some_and(|(k, i)| *k == "playlists" && i == id);
        self.back.retain(|l| !dead(l));
        if open {
            if self.back.is_empty() {
                self.open(Route::Home, None);
            } else {
                self.back();
            }
        }
        self.fwd.retain(|l| !dead(l));
        self.data.delete_playlist(ctx, id);
    }

    /// Prompt for a playlist's name: a new one (holding `tracks`, on `source`) or a rename.
    pub(crate) fn name_modal(&mut self, ctx: &Context) {
        use crate::phone::sheet;
        const ID: &str = "name-playlist";
        let phone = crate::phone::is_phone();
        let shown = if phone { crate::modal::kept(ctx, ID, self.name_ask.clone()) } else { self.name_ask.clone() };
        let Some(mut ask) = shown else { return };
        let (t, rename) = (&self.t, ask.rename.is_some());
        let (title, verb) = if rename { ("Rename playlist", "Rename") } else { ("New playlist", "Create") };
        let (mut go, mut cancel) = (false, false);
        let mut answer = |a: Option<bool>| match a {
            Some(true) => go = true,
            Some(false) => cancel = true,
            None => {}
        };
        let closed = if phone {
            let (mut open, fresh) = (self.name_ask.is_some(), !sheet::visible(ctx, ID));
            sheet::sheet(ctx, t, ID, &mut open, |ui| {
                sheet::title(ui, t, title);
                let enter = crate::modal::sheet_field(ui, t, &mut ask.text, "Playlist name", fresh);
                let ok = !ask.text.trim().is_empty();
                answer(crate::modal::sheet_actions(ui, t, verb, crate::modal::Kind::Primary, ok));
                answer((ok && enter).then_some(true));
            });
            !open
        } else {
            crate::modal::show(ctx, t, ID, 340., |c| {
                c.title(icon!("pl"), title);
                c.field("name", "", &mut ask.text, "Playlist name");
                let ok = !ask.text.trim().is_empty();
                answer(c.actions(verb, crate::modal::Kind::Primary, ok));
                answer((ok && crate::modal::enter(c.ui.ctx())).then_some(true));
            })
        };
        // Already answered and only sliding away.
        if self.name_ask.is_none() {
            return;
        }
        if go && !ask.text.trim().is_empty() {
            match &ask.rename {
                Some(id) => self.data.rename_playlist(ctx, id, ask.text.trim().into()),
                None => {
                    let plan = self.sources.plan(&ask.source, &ask.tracks);
                    self.data.put_songs(ctx, &ask.source, None, ask.text.trim().into(), plan);
                }
            }
        }
        self.name_ask = (!(go || cancel || closed)).then_some(ask);
    }

    /// An image file dropped on the window becomes the cover of the open cover prompt, else of the page being shown when it can take one.
    pub(crate) fn dropped_cover(&mut self, ctx: &Context) {
        let Some(file) = ctx.input(|i| i.raw.dropped_files.first().cloned()) else { return };
        let path = file.path().to_path_buf();
        let target = match (&self.route, &self.sel) {
            (Route::Album | Route::Artist, Some((kind, id))) if matches!(*kind, "albums" | "artists" | "playlists") => self.data.detail(ctx, kind, id).ready().map(|d| (*kind, id.clone(), d)),
            _ => None,
        };
        match target {
            Some((kind, id, d)) if self.can_image(&d.item) => self.data.set_image(ctx, kind.trim_end_matches('s'), &id, path),
            _ => crate::toast::info("Open a playlist you can edit, then drop the image on it"),
        }
    }

    pub(crate) fn delete_modal(&mut self, ctx: &Context) {
        use crate::phone::sheet;
        const ID: &str = "delete-playlist";
        let phone = crate::phone::is_phone();
        let shown = if phone { crate::modal::kept(ctx, ID, self.delete_ask.clone()) } else { self.delete_ask.clone() };
        let Some((id, label, source)) = shown else { return };
        let t = &self.t;
        // The label is the quoted title, or "This playlist" when the library doesn't have it.
        let title = format!("Delete {}?", if label.starts_with('“') { &label } else { "this playlist" });
        let mut answer = None;
        let closed = if phone {
            let mut open = self.delete_ask.is_some();
            sheet::sheet(ctx, t, ID, &mut open, |ui| {
                sheet::title(ui, t, &title);
                sheet::message(ui, t, &format!("It will be deleted from {source} too. This can't be undone."), 15.);
                answer = crate::modal::sheet_actions(ui, t, "Delete", crate::modal::Kind::Danger, true);
            });
            !open
        } else {
            crate::modal::show(ctx, t, ID, 340., |c| {
                c.title(icon!("mtrash"), &title);
                c.text(&format!("It will be deleted from {source}. This can't be undone."), true);
                c.text("Hold Shift to skip this prompt.", false);
                answer = c.actions("Delete", crate::modal::Kind::Danger, true);
                if crate::modal::enter(c.ui.ctx()) {
                    answer = Some(true);
                }
            })
        };
        // Already answered and only sliding away.
        if self.delete_ask.is_none() {
            return;
        }
        if answer == Some(true) {
            self.delete_now(ctx, &id);
        }
        if answer.is_some() || closed {
            self.delete_ask = None;
        }
    }

    pub fn headless(&mut self, ctx: &Context) {
        let _ = self.sources.list(ctx);
        let queued = self.pl.queued_sources();
        if let Some(off) = self.sources.unavailable(ctx, &queued) {
            self.pl.set_off(ctx, off);
        }
        self.pl.tick(ctx);
        if self.pl.engine.lost() {
            self.opts.output.clear();
            #[cfg(target_os = "android")]
            crate::android::select_output(None);
            self.set_output(ctx);
            crate::toast::info("Audio device disconnected, using the default output");
        }
        if let Some((t, on)) = self.pl.like_event.take() {
            if self.private.is_none() {
                self.scrobbler.love(ctx, &t, on);
            }
            self.data.mirror_like(t, on);
        }
        self.load_likes(ctx);
        self.pl.liked = self.pl.like_track().is_some_and(|t| self.data.is_liked(&t));
        self.fill_current_song(ctx);
        self.resolve_play(ctx);
        self.follow_saved_radio();
        self.headless = true;
        self.sync_media(ctx);
        self.headless = false;
    }

    /// Backfills missing artist/album ids on a YouTube song (from a party or a resumed queue); retries automatically after transient failures.
    fn fill_current_song(&mut self, ctx: &Context) {
        let Some(vid) = self.pl.song().filter(|s| s.source() == "yt" && !s.vid().is_empty() && (s.artist_id.is_none() || s.credits().iter().any(|c| c.1.is_none())) && self.pl.off_of(s).is_none()).map(|s| s.vid().to_string()) else {
            return;
        };
        if self.filled_song == vid {
            return;
        }
        if let Some(t) = self.data.song_info(ctx, &vid).ready() {
            self.pl.fill_track(&t);
            self.filled_song = vid;
        }
    }

    /// Mirrors the current song to the OS controls and applies their commands. Runs every frame, also while the sidebar is collapsed.
    fn sync_media(&mut self, ctx: &Context) {
        self.party_tick(ctx);
        self.syncplay_tick(ctx);
        self.connect_tick(ctx);
        self.settings_sync_tick(ctx);
        self.search_sync_tick(ctx);
        self.lyrics_sync_tick(ctx);
        self.often_tick(ctx);
        self.remote_tick(ctx);
        let mut cmds = crate::tray::take_cmds();
        if let Some(t) = &mut self.private {
            if self.pl.playing {
                *t = std::time::Instant::now();
            } else if t.elapsed().as_secs() > 6 * 3600 {
                self.private = None;
            }
        }
        let private = self.private.is_some();
        let (dur, now) = (self.pl.dur(), self.pl.song());
        // A song another device plays is not this device's to count, scrobble or announce.
        let mirrored = self.pl.remote.is_some();
        let shared = now.filter(|_| !private && !mirrored);
        let scrobbled = shared.filter(|s| !self.sources.server_scrobbles(s.source()));
        self.scrobbler.update(ctx, scrobbled.map(|s| (s.title.as_str(), s.artist.as_str(), s.album.as_str())), self.pl.playing, self.pl.pos, dur);
        if crate::history::take_logged() {
            self.data.history.reset();
        }
        self.history.update(shared, self.pl.playing, self.pl.pos, dur);
        let hit = self.sleep.due(now.map(|s| (s.title.as_str(), s.artist.as_str())));
        if hit && self.pl.playing {
            let t = self.pl.touches;
            self.pl.toggle(ctx);
            self.pl.touches = t;
        }
        if let Some(m) = self.auto_sleep.tick(&mut self.sleep, &mut self.opts, chrono::Local::now().naive_local(), self.pl.playing, hit, self.pl.touches, dur) {
            crate::toast::info(m);
        }
        if let Some(m) = crate::sleep::notice(&mut self.opts, chrono::Local::now().naive_local()) {
            if !self.headless && ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
                crate::toast::info(m);
            } else {
                crate::notify::send_quiet("Sleep timer", &m);
            }
        }
        let fade = self.fade();
        if fade < 1. || self.faded {
            self.pl.engine.set_volume(self.engine_volume() * fade);
            self.faded = fade < 1.;
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // Discord fetches the cover itself, so a LAN address can't work.
        let cover = self.pl.song().and_then(|s| match s.thumbnail.as_deref() {
            // A downloaded song's cover is a local file: Discord needs the original URL.
            Some(u) if u.starts_with("file://") => crate::downloads::remote_cover(&s.track()),
            u => u.map(str::to_owned),
        }).filter(|u| u.starts_with("http") && !crate::player::private_host(u)).map(|u| sized_url(&u, 544));
        let song = self.pl.song().map(|s| (s.title.as_str(), s.artist.as_str(), s.album.as_str(), cover.as_deref()));
        if self.opts.discord {
            self.discord.start(ctx);
        }
        if self.opts.discord && !private && !mirrored {
            let party = self.party.room.as_ref().filter(|_| self.opts.discord_party).map(|r| {
                let n = r.members.iter().filter(|m| m.connected).count() as i32;
                (r.code.as_str(), n, self.opts.discord_join && r.is_host() && n < crate::party::MAX)
            });
            let links = self.pl.song().map(|s| crate::discord::buttons(&self.opts, s.source(), s.id(), s.vid(), &s.artist, &s.title)).unwrap_or_default();
            self.discord.update(ctx, song, self.opts.discord_type, self.opts.discord_status, self.pl.playing, self.pl.pos, self.pl.dur(), self.opts.discord_paused, party, links);
        } else {
            self.discord.clear(ctx);
        }
        if let Some(m) = self.media.as_mut() {
            // A mirrored song shows too: the OS controls follow the speaker and their commands are sent to it.
            match self.pl.song() {
                Some(s) => {
                    let cover = s.thumbnail.as_deref().map(|u| sized_url(u, 544));
                    let dur = self.pl.dur();
                    m.set_metadata(&s.title, &s.artist, &s.album, cover.as_deref(), (dur > 0.).then_some(dur));
                    m.set_playback(self.pl.playing, self.pl.pos);
                    m.set_volume(self.volume);
                }
                None => m.set_stopped(),
            }
            cmds.extend(m.poll());
            #[cfg(target_os = "ios")]
            {
                crate::ios::set_liked(self.pl.song().map(|_| self.pl.liked));
                // iOS shows its player only for an app that is making sound itself, and lets only such an app run in the
                // background. Kept a while after a pause, so that playing on from the lock screen still reaches the device.
                if mirrored && self.pl.playing {
                    self.mirror_played = Some(std::time::Instant::now());
                }
                self.pl.engine.hold(mirrored && self.mirror_played.is_some_and(|t| t.elapsed().as_secs() < 300));
            }
        }
        for cmd in cmds {
            match cmd {
                Cmd::Play if !self.pl.playing => self.pl.toggle(ctx),
                Cmd::Pause if self.pl.playing => self.pl.toggle(ctx),
                // While mirroring, the sound is on the other device, which keeps playing.
                Cmd::Noisy if self.pl.playing && self.pl.remote.is_none() => self.pl.toggle(ctx),
                Cmd::Toggle => self.pl.toggle(ctx),
                Cmd::Next => self.pl.next(ctx),
                Cmd::Prev => self.pl.prev(ctx),
                Cmd::Seek(secs) => self.pl.seek(secs),
                Cmd::SeekBy(by) => self.pl.seek((self.pl.pos + by).max(0.)),
                Cmd::Like => self.pl.set_like(ctx),
                Cmd::VolumeStep(d) => {
                    self.volume = (self.volume + d as f32 * self.opts.vol_step as f32 / 100.).clamp(0., 1.);
                    self.push_volume();
                }
                Cmd::SetVolume(v) => {
                    self.volume = v.clamp(0., 1.);
                    self.push_volume();
                }
                _ => {}
            }
        }
    }

    /// The theme the app settles on in light or dark: the theme file as written, or the cover's colour while a song has one,
    /// else the wallpaper's or the app colour.
    pub(crate) fn theme_for(&self, dark: bool) -> Theme {
        if self.opts.theme_file {
            let base = Theme::idle(dark);
            return self.custom.as_ref().map_or(base, |c| base.custom(c));
        }
        let own = || self.wallpaper().map_or_else(|| Theme::preset(self.opts.colour, dark), |c| Theme::material(c, dark));
        let t = match self.art_tone {
            Some(Some(tone)) if self.opts.music_colour => Theme::tinted(tone, dark),
            _ => own(),
        };
        self.surfaces(t)
    }

    /// The wallpaper's colours while they are followed.
    pub(crate) fn wallpaper(&self) -> Option<[Color32; 7]> {
        self.opts.wallpaper.then(crate::settings::system_colours).flatten()
    }

    /// `t` with Tint backgrounds and Pure black applied, which a theme file stands in for.
    pub(crate) fn surfaces(&self, t: Theme) -> Theme {
        if self.opts.theme_file {
            return t;
        }
        let t = if self.opts.muted { t.muted() } else { t };
        if t.dark && self.opts.pure_black { t.pure_black() } else { t }
    }

    /// The hue and chroma of the app's own colour, which ambient light then takes too; `None` while colours change with the music.
    pub(crate) fn accent_tone(&self) -> Option<(f32, f32)> {
        (self.opts.theme_file || !self.opts.music_colour).then(|| {
            let ax = self.theme_for(self.t.dark).ax;
            let (_, a, b) = crate::theme::oklab([ax.r(), ax.g(), ax.b()]);
            (b.atan2(a).to_degrees().rem_euclid(360.), a.hypot(b))
        })
    }

    fn wanted_theme(&self, ctx: &Context) -> Theme {
        let dark = match self.opts.mode {
            1 => false,
            2 => true,
            _ => ctx.system_theme() != Some(egui::Theme::Light),
        };
        self.theme_for(dark)
    }

    /// Fetches the current and next covers (backdrop + tone) and lyrics ahead of use, and eases the theme toward the current cover's tone.
    pub(crate) fn follow_track(&mut self, ctx: &Context) {
        self.pl.poll_lyrics(ctx);
        self.pl.warm_lyrics(ctx);
        // Linux panels are mostly dark whatever the apps are.
        crate::tray::set_dark(cfg!(target_os = "linux") || ctx.system_theme() != Some(egui::Theme::Light));
        let cur = self.pl.song().and_then(|s| s.thumbnail.clone());
        for u in [cur.clone(), self.pl.next_song().and_then(|s| s.thumbnail.clone())].into_iter().flatten() {
            self.g.fetch(ctx, &u);
        }
        // Until a new cover's tone arrives, the last cover's stays.
        match cur.as_deref() {
            None => self.art_tone = None,
            Some(u) => self.art_tone = self.g.tone(u).or(self.art_tone),
        }
        // Pick up edits to theme.toml while it is on.
        if self.opts.theme_file {
            // A stat at most every 400 ms, not every frame.
            let (now, id) = (ctx.input(|i| i.time), Id::unique("theme-stat"));
            if now - ctx.data(|d| d.get_temp::<f64>(id)).unwrap_or(f64::NEG_INFINITY) >= 0.35 {
                ctx.data_mut(|d| d.insert_temp(id, now));
                if crate::theme::mtime() != self.custom_seen {
                    self.reload_custom();
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
        let want = self.wanted_theme(ctx);
        let now = ctx.input(|i| i.time);
        if want != self.theme_anim.1 {
            // Light/dark flips are instant; everything else eases from what is on screen.
            let from = if want.dark != self.theme_anim.1.dark { want } else { self.t };
            self.theme_anim = (from, want, now);
        }
        let (from, to, at) = self.theme_anim;
        let k = ((now - at) / 0.5).clamp(0., 1.) as f32;
        let t = from.lerp(&to, k * k * (3. - 2. * k));
        if t != self.t {
            self.t = t;
            visuals(ctx, &t);
        }
        // Keep frames coming for the whole blend, including the first one where nothing has moved yet.
        if k < 1. {
            ctx.request_repaint();
        }
    }

    /// Global shortcuts; skipped while a text field has focus so typing is never swallowed.
    fn keys(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (ctrl, alt) = (Modifiers::COMMAND, Modifiers::ALT);
        let hit = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // The Search page takes bare keys as text (see search_page_typing), so global
        // unmodified shortcuts must not steal them from the search field.
        let on_search = self.route == Route::Search;
        let bare = |k| !on_search && hit(Modifiers::NONE, k);
        if bare(Key::Slash) {
            // The slash is also a text event; drop it so it doesn't land in the box the palette is about to focus.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(s) if s == "/")));
            self.open_palette(ctx, crate::palette::Mode::Search);
        }
        if bare(Key::F) {
            self.set_immersive(ctx, !self.im.on);
        }
        // Escape closes whatever floats on top first; only then does it leave fullscreen.
        if self.im.on && self.settings_at.is_none() && self.ctx_menu.is_none() && self.palette.is_none() && self.party_open.is_none() && self.pl_pick.is_none() && self.name_ask.is_none() && self.delete_ask.is_none() && hit(Modifiers::NONE, Key::Escape) {
            self.set_immersive(ctx, false);
        }
        if bare(Key::Space) {
            self.pl.toggle(ctx);
        }
        if hit(ctrl, Key::Z) {
            self.pl.undo_last();
        }
        if hit(ctrl, Key::ArrowRight) {
            self.pl.next(ctx);
        }
        if hit(ctrl, Key::ArrowLeft) {
            self.pl.prev(ctx);
        }
        // Before the plain arrows: matching ignores Alt when the pattern lacks it.
        if hit(alt, Key::ArrowLeft) {
            self.back();
        }
        if hit(alt, Key::ArrowRight) {
            self.forward();
        }
        let step = self.opts.seek_step as f32;
        for (k, by) in [(Key::ArrowRight, step), (Key::ArrowLeft, -step)] {
            if bare(k) {
                let end = self.pl.dur();
                let now = ctx.input(|i| i.time);
                let (dir, at, n) = self.seek_run;
                let n = if by.signum() == dir && now - at < 1.5 { n + 1 } else { 0 };
                self.seek_run = (by.signum(), now, n);
                let by = if self.opts.progressive_seek { by + by.signum() * (n as f32 * 5.).min(60. - by.abs()).max(0.) } else { by };
                self.pl.seek((self.pl.pos + by).clamp(0., if end > 0. { end } else { f32::MAX }));
            }
        }
        let step = self.opts.vol_step as f32 / 100.;
        for (k, by) in [(Key::ArrowUp, step), (Key::ArrowDown, -step)] {
            if hit(ctrl, k) {
                self.volume = (self.volume + by).clamp(0., 1.);
                self.push_volume();
            }
        }
        if hit(ctrl, Key::S) {
            self.pl.toggle_shuffle();
        }
        if hit(ctrl, Key::R) {
            self.pl.toggle_repeat();
        }
        if hit(ctrl, Key::L) {
            self.pl.set_like(ctx);
        }
        for (k, v) in [(Key::Num1, PlayerView::Art), (Key::Num2, PlayerView::Lyrics), (Key::Num3, PlayerView::Queue), (Key::Num4, PlayerView::Viz)] {
            if hit(ctrl, k) {
                self.set_player(Some(v));
            }
        }
        if hit(ctrl, Key::B) {
            self.lib_open = !self.lib_open;
        }
        if hit(ctrl, Key::P) {
            self.set_player((!self.player_open).then_some(self.view));
        }
    }

    /// Whether there is anything for a player to show: a song loaded here, or another device's.
    pub(crate) fn has_song(&self) -> bool {
        (self.pl.song().is_some() || self.pl.remote.is_some()) && !self.in_setup()
    }

    /// `Some(view)` opens the player on that view; `None` hides it. Does nothing while no player shows, so a stray
    /// shortcut can't change how it comes back.
    pub fn set_player(&mut self, open_on: Option<PlayerView>) {
        if !self.has_song() {
            return;
        }
        if let Some(v) = open_on {
            self.view = v;
        }
        self.player_open = open_on.is_some();
    }

    /// Releases transient UI, image, visualizer and data caches on memory pressure or when backgrounded.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub fn trim_memory(&mut self, ctx: Option<&egui::Context>) {
        self.g.trim();
        self.data.trim_caches();
        #[cfg(feature = "video")]
        if !self.pl.playing || ctx.is_none() {
            self.video = None;
        }
        if let Some(ctx) = ctx {
            crate::gfx::trim_memory(ctx);
            crate::viz_pm::drop_now(ctx);
        }
    }

    /// Everything a restart restores: eframe's `save` writes it on desktop, the Android activity to its own file.
    pub(crate) fn prefs(&self) -> Prefs {
        let (queue, queue_cur) = if self.opts.restore_queue { self.pl.snapshot() } else { Default::default() };
        let played = if self.opts.restore_queue { self.pl.played_tracks() } else { Vec::new() };
        Prefs { onboarded: !self.in_setup(), lib_open: self.lib_open || self.narrow.auto[0], player_open: self.player_open || self.narrow.auto[1], lib_w: self.lib_pref, player_w: self.player_pref, lib_sort: self.lib_sort, lib_view: self.lib_view, view: self.view, volume: self.devs.saved_volume.unwrap_or(self.volume), opts: self.opts.clone(), recents: self.recents.clone(), pin_flipped: self.pin_flipped.clone(), lib_played: self.lib_played.clone(), shuffle: self.opts.remember_modes && self.pl.shuffle, repeat: if self.opts.remember_modes { self.pl.repeat } else { 0 }, guest: self.guest.clone(), me: self.me.clone(), party: self.party.saved(), queue, queue_cur, queue_from: self.pl.from.clone(), played, queue_pos: self.pl.pos, lyr_pick: self.pl.lyr_pick.clone(), tone: self.art_tone.flatten() }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        // Opaque whatever the window's opacity: `finish::window_alpha` fades the finished frame, so glass always has something behind it.
        self.t.s0.to_normalized_gamma_f32()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, PREFS, &self.prefs());
    }

    // eframe is built without glow there, which leaves the argument out.
    #[cfg(target_os = "ios")]
    fn on_exit(&mut self) {
        crate::discord_phone::clear_now();
    }

    #[cfg(not(target_os = "ios"))]
    fn on_exit(&mut self, _gl: Option<&egui_glow::glow::Context>) {
        #[cfg(target_os = "android")]
        crate::discord_phone::clear_now();
        self.sp.close();
        crate::history::flush(&mut self.history);
        crate::sync::goodbye();
        crate::backend::stop();
    }

    /// Runs before `ui` every frame, and alone when the compositor withholds frames from an unfocused window (Wayland),
    /// so media keys and playback keep working there.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.headless(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::modal::hold_scroll(&ctx);
        crate::phone::ime::pump(&ctx);
        let full = ui.max_rect();
        #[cfg(target_os = "android")]
        let full = {
            let [l, t, r, b] = crate::android::insets_px().map(|p| p / ctx.pixels_per_point());
            Rect::from_min_max(full.min + vec2(l, t), full.max - vec2(r, b))
        };
        if crate::phone::is_phone() {
            crate::phone::shot(&ctx);
        }
        let setup = self.in_setup();
        if !setup {
            self.search_page_typing(&ctx);
        }
        crate::viz::pace(&ctx, self.im.on);
        if ctx.input(|i| i.viewport().close_requested()) && self.opts.close_tray && crate::tray::hide_on_close() {
            crate::tray::hide(&ctx);
        }
        // egui's own Ctrl+Q only closes the window, which hides to the tray; taking the key first makes it a real quit.
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q)) {
            crate::tray::quit();
        }
        crate::gfx::trim_covers(&ctx);
        crate::profile::keep(&ctx);
        crate::viz_pm::trim_idle(&ctx, 5.0);
        if self.opts.auto_update && !setup {
            crate::update::check(&ctx, false);
        }
        #[cfg(feature = "testctl")]
        crate::testctl::poll(self, &ctx);
        self.follow_track(&ctx);
        if !setup {
            self.palette_toggle(&ctx);
            self.keys(&ctx);
        }
        let t = self.t;
        let opacity = if crate::phone::is_phone() { 1. } else { self.opts.opacity as f32 / 100. };
        crate::finish::begin(opacity, [t.s0, t.s1, t.s2, t.s3]);
        let desktop_canvas = if !crate::phone::is_phone() && crate::glass::liquid_on() && !t.dark { t.s1 } else { t.s0 };
        ui.painter().rect_filled(full, 0., desktop_canvas);
        if !self.started {
            // egui focuses the first text edit it sees; start with nothing focused.
            self.started = true;
            ctx.memory_mut(|m| m.stop_text_input());
        }

        // Mouse back/forward buttons work everywhere, also while a text field has focus.
        let (b4, b5) = ctx.input(|i| (i.pointer.button_pressed(PointerButton::Extra1), i.pointer.button_pressed(PointerButton::Extra2)));
        if b4 && !setup {
            self.back();
        }
        if b5 && !setup {
            self.forward();
        }
        // Dev: flip between liquid glass and frost glass without a relaunch.
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::G)) {
            let on = crate::glass::toggle_liquid();
            self.opts.liquid_glass = on;
            crate::toast::info(if on { "Liquid glass" } else { "Frost glass" });
        }
        // Ahead of the phone branch, which returns early.
        self.link_tick(&ctx);
        if crate::phone::is_phone() {
            self.phone_ui(ui, ui.max_rect());
            return crate::finish::snap_rounds(&ctx);
        }
        if self.setup.is_some() {
            // Home gets ready underneath, out of the wheel's reach.
            ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            if self.setup.as_ref().is_some_and(|s| s.wants_home()) {
                let mut under = ui.new_child(UiBuilder::new().max_rect(full));
                under.disable();
                self.page(&mut under, full);
            }
            if self.setup_desktop(ui, full) {
                crate::toast::show(&ctx, &t, 0.);
                self.link_modal(&ctx);
                crate::finish::snap_rounds(&ctx);
                return crate::finish::window_alpha(&ctx);
            }
        }
        // Going somewhere from fullscreen (a menu's "Go to artist", say) shows it.
        if self.im.on && self.back.len() != self.im.depth {
            self.set_immersive(&ctx, false);
        }
        let im_t = crate::gfx::tween(&ctx, egui::Id::unique("immersive"), self.im.on as u8 as f32, if reduced_motion() { 0. } else { 0.3 }, ease_out);
        let bar_t = crate::gfx::tween(&ctx, egui::Id::NULL.with("remote-bar"), (self.devices_shown() && self.pl.remote.is_some()) as u8 as f32, if reduced_motion() { 0. } else { 0.2 }, ease_out);
        let mirror = self.mirror_of();
        let unbarred = full;
        let full = if bar_t > 0. { crate::remote::remote_bar(ui, &t, &mut self.devs, mirror, full, bar_t) } else { full };
        // With nothing loaded there is no player at all, and `player_open` keeps saying how to show it once there is.
        let has = self.has_song();
        if !has {
            self.player_open |= std::mem::take(&mut self.narrow.auto[1]);
        }
        let open = self.narrow.fit(full.width(), [self.lib_open, self.player_open && has]);
        self.lib_open = open[0];
        if has {
            self.player_open = open[1];
        }
        let lib_t = anim(&ctx, "lib", self.lib_open);
        let pl_t = anim(&ctx, "player", open[1]);
        let has_t = anim(&ctx, "has-song", has);
        let mini_t = anim(&ctx, "mini", has && !open[1]);
        // What the closed player leaves at the window's edge in classic mode: the page's margin, and the peek tab.
        let sliver = lerp(10.0..=PEEK_W + 10.0, has_t);
        let liquid = crate::glass::liquid_on();
        let rail_pad = if liquid { 10. } else { 0. };
        // Squeeze to fit without overwriting the widths the user dragged to.
        let beside = lerp(if liquid { 0.0 } else { sliver }..=self.player_pref, pl_t);
        let lib_max = LIB_MAX.min(full.width() - beside - MAIN_MIN - rail_pad).max(LIB_MIN);
        self.lib_w = self.lib_pref.clamp(LIB_MIN, lib_max);
        let lw = lerp(LIB_SHUT..=self.lib_w, lib_t);
        let player_max = PLAYER_MAX.min(full.width() - lw - rail_pad - MAIN_MIN).max(PLAYER_MIN);
        self.player_w = self.player_pref.clamp(PLAYER_MIN, player_max);

        let tb = Rect::from_min_size(full.min, vec2(full.width(), if liquid { TB_H + 10. } else { TB_H }));
        let body = Rect::from_min_max(pos2(full.min.x, tb.max.y), full.max);
        let lib_r = if liquid {
            Rect::from_min_max(pos2(full.min.x + rail_pad, full.min.y + rail_pad), pos2(full.min.x + rail_pad + lw, full.max.y - rail_pad))
        } else {
            Rect::from_min_max(body.min, pos2(body.min.x + lw, body.max.y))
        };
        // In liquid glass mode the player slides fully off-screen; in classic mode a PEEK_W sliver remains at the edge.
        let pl_top = if liquid { full.min.y + rail_pad } else { body.min.y };
        let pl_r = if liquid {
            Rect::from_min_size(pos2(body.max.x - self.player_w + (1. - pl_t) * self.player_w, pl_top), vec2(self.player_w, (full.max.y - pl_top).max(0.)))
        } else {
            Rect::from_min_size(pos2(body.max.x - self.player_w + (1. - pl_t) * (self.player_w - sliver), pl_top), vec2(self.player_w, (full.max.y - pl_top).max(0.)))
        };
        let page_r = if liquid {
            Rect::from_min_max(pos2(lib_r.max.x, full.min.y), pos2(pl_r.min.x, full.max.y))
        } else {
            Rect::from_min_max(pos2(lib_r.max.x, body.min.y), pos2(pl_r.min.x, body.max.y - 10.))
        };

        if im_t > 0. {
            crate::finish::note_solid(unbarred);
        }
        if im_t < 1. {
            if mini_t > 0. {
                // The floating player owns the wheel over itself (and its volume popup); keep it from scrolling the page underneath.
                let (w, h) = ((full.width() - 32.).min(760.), 64.);
                let bar = Rect::from_min_size(pos2(full.center().x - w / 2., full.max.y - 14. - h), vec2(w, h));
                let zone = if self.vol_open { bar.union(Rect::from_min_max(pos2(bar.max.x - 80., bar.min.y - 160.), bar.max)) } else { bar };
                if ctx.input(|i| i.pointer.hover_pos()).is_some_and(|h| zone.contains(h)) {
                    self.mini_wheel = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta).y);
                }
            }
            // Draw full-bleed page (with window-wide hero washes) first, then capture for the floating glass sidebar and toolbar.
            self.page(ui, page_r);
            // Right after setup what frames the page slides in from its edges.
            let aside = crate::onboarding::aside(&ctx);
            let (lib_r, tb) = (lib_r.translate(vec2(-aside * (lib_r.max.x + 30.), 0.)), tb.translate(vec2(0., -aside * (tb.height() + 30.))));
            let mini_drop = vec2(0., aside * 110.);
            if full.min.y > unbarred.min.y {
                // The page just marked the whole window as background; the remote bar is a control.
                let mut m = egui::Mesh::default();
                m.add_colored_rect(Rect::from_min_max(unbarred.min, pos2(unbarred.max.x, full.min.y)), Color32::WHITE);
                crate::finish::solid(ui.painter(), m);
            }
            if liquid {
                crate::glass::new_layer(&ctx);
            }
            self.library(ui, lib_r, lib_t);
            if self.lib_open && lib_t > 0.99 {
                // Grab zone straddling the library's right edge; double-click resets.
                let grab = Rect::from_min_max(pos2(lib_r.max.x - 1., lib_r.min.y + 6.), pos2(lib_r.max.x + 6., lib_r.max.y - 10.));
                let r = ui.interact(grab, ui.scope_id().with("lib-resize"), egui::Sense::click_and_drag());
                if r.hovered() || r.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if let (true, Some(p)) = (r.dragged(), r.interact_pointer_pos()) {
                    self.lib_pref = (p.x - (full.min.x + rail_pad)).clamp(LIB_MIN, lib_max);
                } else if r.double_clicked() {
                    self.lib_pref = LIB_OPEN;
                }
            }
            if liquid && self.opts.custom_titlebar && pl_t > 0.005 {
                // The title bar's strip over the player. Registered before it, so whatever the card puts up there wins.
                let strip = Rect::from_min_max(pos2(pl_r.min.x, tb.min.y), pos2(pl_r.max.x, tb.max.y));
                let head = ctx.data(|d| d.get_temp::<Rect>(Id::NULL.with("tb-player-rect"))).unwrap_or(Rect::NOTHING);
                let wc = Rect::from_min_size(pos2(tb.max.x - 122., tb.min.y + BAR_Y - 16.), vec2(102., 32.));
                window_drag(ui, strip, "tb-drag-player", &[head, wc]);
            }
            if pl_t > 0.005 || !liquid && has_t > 0. {
                self.player(ui, pl_r, pl_t);
            }
            if open[1] && pl_t > 0.99 {
                // Grab zone straddling the card's left edge; double-click resets.
                let grab = Rect::from_min_max(pos2(pl_r.min.x - 6., pl_r.min.y + 6.), pos2(pl_r.min.x + 8., pl_r.max.y - 10.));
                let r = ui.interact(grab, ui.scope_id().with("player-resize"), egui::Sense::click_and_drag());
                if r.hovered() || r.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if let (true, Some(p)) = (r.dragged(), r.interact_pointer_pos()) {
                    self.player_pref = (body.max.x - p.x).clamp(PLAYER_MIN, player_max);
                } else if r.double_clicked() {
                    self.player_pref = PLAYER_W;
                }
            }
            if liquid {
                crate::glass::new_layer(&ctx);
            }
            self.titlebar(ui, tb, page_r);
            if mini_t > 0. {
                self.peek(ui, pl_r, mini_t);
                if liquid {
                    crate::glass::new_layer(&ctx);
                }
                self.mini(ui, full.translate(mini_drop), mini_t);
            } else {
                self.vol_open = false;
            }
        }
        if im_t > 0. {
            self.immersive(ui, full, im_t);
        }
        if crate::glass::liquid_on() {
            crate::glass::new_layer(&ctx);
        }
        // Mini player: 64 tall plus 14 margin; lift toasts clear of it while it's showing.
        crate::toast::show(&ctx, &self.t, if self.im.on { 0. } else { mini_t * 82. });
        self.image_viewer(&ctx);
        self.context_menu(&ctx);
        self.me_dropdown(&ctx);
        self.eq_popup(&ctx);
        self.party_popover(&ctx);
        self.devices_popover(&ctx);
        self.palette(&ctx);
        self.delete_modal(&ctx);
        self.clear_modal(&ctx);
        self.history_modal(&ctx);
        self.playlist_picker(&ctx);
        self.name_modal(&ctx);
        self.link_modal(&ctx);
        self.settings_window(&ctx);
        self.dropped_cover(&ctx);
        // Last, so nothing drawn above can cover the edges.
        if self.opts.custom_titlebar && !ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
            window_grips(ui);
        }
        crate::arrive::finish(&ctx);
        crate::finish::snap_rounds(&ctx);
        crate::finish::window_alpha(&ctx);
    }
}

/// An empty stretch of our own title bar: drag moves the window, double-click maximizes. A press that began on one of the
/// `held` controls is theirs, not a window drag.
fn window_drag(ui: &Ui, rect: Rect, key: &str, held: &[Rect]) {
    let ctx = ui.ctx();
    let drag = ui.interact(rect, ui.scope_id().with(key), egui::Sense::click_and_drag());
    if drag.double_clicked() {
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    } else if drag.drag_started_by(PointerButton::Primary) && !ctx.input(|i| i.pointer.press_origin()).is_some_and(|o| held.iter().any(|r| r.contains(o))) {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// Thin hit zones around the window edge that start a compositor-driven resize (a borderless window has no system frame).
fn window_grips(ui: &Ui) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    const E: f32 = 5.;
    let r = ui.ctx().content_rect();
    let (l, rt, t, b) = (r.min.x, r.max.x, r.min.y, r.max.y);
    let zones = [
        (D::NorthWest, Rect::from_min_max(pos2(l, t), pos2(l + 2. * E, t + 2. * E)), C::ResizeNorthWest),
        (D::NorthEast, Rect::from_min_max(pos2(rt - 2. * E, t), pos2(rt, t + 2. * E)), C::ResizeNorthEast),
        (D::SouthWest, Rect::from_min_max(pos2(l, b - 2. * E), pos2(l + 2. * E, b)), C::ResizeSouthWest),
        (D::SouthEast, Rect::from_min_max(pos2(rt - 2. * E, b - 2. * E), pos2(rt, b)), C::ResizeSouthEast),
        (D::North, Rect::from_min_max(pos2(l, t), pos2(rt, t + E)), C::ResizeNorth),
        (D::South, Rect::from_min_max(pos2(l, b - E), pos2(rt, b)), C::ResizeSouth),
        (D::West, Rect::from_min_max(pos2(l, t), pos2(l + E, b)), C::ResizeWest),
        (D::East, Rect::from_min_max(pos2(rt - E, t), pos2(rt, b)), C::ResizeEast),
    ];
    for (dir, rect, cursor) in zones {
        let resp = ui.interact(rect, ui.scope_id().with(("grip", dir as u8)), egui::Sense::click_and_drag());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if resp.drag_started_by(PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

/// A new or renamed playlist waiting for its name. `rename` is the playlist's id when renaming.
#[derive(Clone, Default)]
pub struct NameAsk {
    pub rename: Option<String>,
    pub source: String,
    pub tracks: Vec<Track>,
    pub text: String,
}


#[cfg(test)]
mod tests {
    use super::{album_of, Narrow, Track};

    #[test]
    fn narrow_window_collapses_and_restores() {
        let mut n = Narrow::default();
        assert_eq!(n.fit(800., [true, true]), [false, true]);
        assert_eq!(n.fit(800., [false, true]), [false, true]);
        assert_eq!(n.fit(1200., [false, true]), [true, true]);
        // Opening the collapsed one while narrow swaps which is shown, and it stays that way.
        let open = n.fit(800., [true, true]);
        assert_eq!(open, [false, true]);
        assert_eq!(n.fit(800., [true, open[1]]), [true, false]);
        assert_eq!(n.fit(800., [true, false]), [true, false]);
        // Closing it by hand sticks; the other comes back.
        assert_eq!(n.fit(800., [false, false]), [false, true]);
        assert_eq!(n.fit(1200., [false, true]), [false, true]);
    }

    #[test]
    fn a_songs_album_comes_with_its_cover() {
        let song = Track { id: "s".into(), title: "Song".into(), thumbnail: Some("cover".into()), ..Default::default() };
        assert!(album_of(&song, None).is_none() && album_of(&song, Some(&song)).is_none());
        let info = Track { album: Some("Album".into()), album_id: Some("a".into()), ..Default::default() };
        let it = album_of(&song, Some(&info)).unwrap();
        assert_eq!((it.id.as_str(), it.title.as_str(), it.thumbnail.as_deref()), ("a", "Album", Some("cover")));
        // Its page's title is unknown, so the song's stays up.
        assert_eq!(album_of(&song, Some(&Track { album: None, ..info })).unwrap().title, "Song");
    }
}

/// Music videos need a system `ffmpeg`; without the feature there is no video UI to explain.
pub fn ffmpeg_missing() -> bool {
    #[cfg(feature = "video")]
    return !crate::video::available();
    #[cfg(not(feature = "video"))]
    false
}
