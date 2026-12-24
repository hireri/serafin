//! Remote data the pages show: each `Remote` fetches once on a worker thread, then serves the cached result.

use crate::backend;
use eframe::egui::Context;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub enum State<T> {
    Idle,
    Loading,
    Ready(Arc<T>),
    Failed(String),
}

/// The value, a generation that `reset`/`replace` bump (so a fetch started before one cannot overwrite what came after),
/// when the last load or refresh failed (unix seconds, 0 = it didn't), and whether a refresh is in flight.
pub struct Remote<T>(Arc<Mutex<State<T>>>, Arc<std::sync::atomic::AtomicU64>, Arc<AtomicU64>, Arc<AtomicBool>);

/// Seconds before `ensure` retries a failed load, so pages recover once the network is back.
const RETRY_SECS: u64 = 10;

impl<T: Send + Sync + 'static> Remote<T> {
    pub fn new() -> Self {
        Remote(Arc::new(Mutex::new(State::Idle)), Arc::default(), Arc::default(), Arc::new(AtomicBool::new(false)))
    }

    pub fn is_refreshing(&self) -> bool {
        self.3.load(Ordering::Relaxed)
    }

    pub fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.0.lock().unwrap()
    }

    /// Starts `load` the first time it is called (and again after `reset`, or `RETRY_SECS` after it failed).
    pub fn ensure(&self, ctx: &Context, load: impl FnOnce() -> Result<T, String> + Send + 'static) {
        let mut s = self.lock();
        match *s {
            State::Idle => *s = State::Loading,
            // The error stays on screen while the retry runs; the stamp keeps the next frames from starting another.
            State::Failed(_) if now_secs() >= self.2.load(Ordering::Relaxed) + RETRY_SECS => self.2.store(now_secs(), Ordering::Relaxed),
            _ => return,
        }
        let (slot, gens, failed, ctx) = (self.0.clone(), self.1.clone(), self.2.clone(), ctx.clone());
        let gen = gens.load(Ordering::SeqCst);
        std::thread::spawn(move || {
            let r = load();
            let mut g = slot.lock().unwrap();
            if gens.load(Ordering::SeqCst) == gen {
                failed.store(if r.is_err() { now_secs() } else { 0 }, Ordering::Relaxed);
                if r.is_err() {
                    ctx.request_repaint_after(Duration::from_secs(RETRY_SECS));
                }
                *g = r.map_or_else(State::Failed, |v| State::Ready(Arc::new(v)));
            }
            drop(g);
            ctx.request_repaint();
        });
    }

    /// The loaded value, cloned out so the caller can draw without holding the lock (other code may need it meanwhile).
    pub fn ready(&self) -> Option<Arc<T>> {
        match &*self.lock() {
            State::Ready(v) => Some(v.clone()),
            _ => None,
        }
    }

    pub fn reset(&self) {
        let mut g = self.lock();
        self.1.fetch_add(1, Ordering::SeqCst);
        self.3.store(false, Ordering::Relaxed);
        *g = State::Idle;
    }

    /// Reloads a loaded value behind the one on screen and swaps it in; a failure keeps the old one
    /// and toasts, once until a load succeeds again (background refreshes while offline would repeat it).
    /// With nothing loaded this is `reset`, and the next `ensure` loads.
    pub fn refresh(&self, ctx: &Context, load: impl FnOnce() -> Result<T, String> + Send + 'static) {
        let s = self.lock();
        if !matches!(*s, State::Ready(_)) {
            drop(s);
            return self.reset();
        }
        self.3.store(true, Ordering::Relaxed);
        let (slot, gens, failed, refreshing, ctx) = (self.0.clone(), self.1.clone(), self.2.clone(), self.3.clone(), ctx.clone());
        let gen = gens.fetch_add(1, Ordering::SeqCst) + 1;
        drop(s);
        std::thread::spawn(move || {
            let r = load();
            let mut g = slot.lock().unwrap();
            if gens.load(Ordering::SeqCst) != gen {
                return;
            }
            match r {
                Ok(v) => {
                    failed.store(0, Ordering::Relaxed);
                    *g = State::Ready(Arc::new(v));
                }
                Err(e) => {
                    if failed.swap(now_secs(), Ordering::Relaxed) == 0 {
                        crate::toast::error(format!("Couldn't refresh: {e}"));
                    }
                }
            }
            refreshing.store(false, Ordering::Relaxed);
            drop(g);
            ctx.request_repaint();
        });
    }

    /// Swaps in a value without passing through `Loading`, so a visible page never falls back to its skeleton.
    pub fn replace(&self, v: Arc<T>) {
        let mut g = self.lock();
        self.1.fetch_add(1, Ordering::SeqCst);
        self.3.store(false, Ordering::Relaxed);
        *g = State::Ready(v);
    }
}

impl<T: Send + Sync + serde::de::DeserializeOwned + 'static> Remote<T> {
    /// `ensure`, but a page saved under `key` (see `saved`) shows at once and is refreshed behind.
    pub fn ensure_cached(&self, ctx: &Context, key: &str, load: impl FnOnce() -> Result<T, String> + Send + 'static) {
        if matches!(*self.lock(), State::Idle) {
            if let Some(v) = read_page(&pages_dir(), key) {
                self.replace(Arc::new(v));
                return self.refresh(ctx, load);
            }
        }
        self.ensure(ctx, load)
    }
}

/// Bumped by `reset_content`, so a load that started before it cannot write the old account's page back.
/// Mirrors `Opts::add_top` for playlist writes, which run off the UI thread.
pub static ADD_TOP: AtomicBool = AtomicBool::new(false);
static PAGES_GEN: AtomicU64 = AtomicU64::new(0);
/// Oldest pages beyond this are dropped as new ones are written.
const MAX_PAGES: usize = 200;

fn pages_dir() -> std::path::PathBuf {
    backend::data_dir().join("cache").join("pages")
}

fn page_path(dir: &std::path::Path, key: &str) -> std::path::PathBuf {
    dir.join(format!("{}.json", backend::enc(key)))
}

/// Wraps `load` so each successful result is also written under `key` for `ensure_cached` to show next time.
pub fn saved<T: Serialize>(key: String, load: impl FnOnce() -> Result<T, String>) -> impl FnOnce() -> Result<T, String> {
    let gen = PAGES_GEN.load(Ordering::SeqCst);
    move || {
        load().inspect(|v| {
            if PAGES_GEN.load(Ordering::SeqCst) == gen {
                save_page(&pages_dir(), &key, v);
            }
        })
    }
}

fn save_page<T: Serialize>(dir: &std::path::Path, key: &str, v: &T) {
    let Ok(json) = serde_json::to_vec(v) else { return };
    if std::fs::create_dir_all(dir).and_then(|_| std::fs::write(page_path(dir, key), json)).is_err() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() > MAX_PAGES {
        files.sort();
        files.iter().take(files.len() - MAX_PAGES).for_each(|(_, p)| drop(std::fs::remove_file(p)));
    }
}

/// A page saved under `key`; one that no longer parses is removed.
fn read_page<T: serde::de::DeserializeOwned>(dir: &std::path::Path, key: &str) -> Option<T> {
    let path = page_path(dir, key);
    let v = serde_json::from_slice(&std::fs::read(&path).ok()?).ok();
    if v.is_none() {
        let _ = std::fs::remove_file(&path);
    }
    v
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    /// song | album | playlist | artist
    pub r#type: String,
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail: Option<String>,
    /// Artist pages only: a wide picture to sit behind the header.
    pub banner: Option<String>,
    pub duration_sec: Option<u32>,
    /// Browse id of the song's first artist.
    pub artist_id: Option<String>,
    /// Songs only: the album they sit on (`None` for singles).
    pub album: Option<String>,
    pub album_id: Option<String>,
    /// Playlist pages only: who made it, and their picture.
    pub author: Option<String>,
    pub author_avatar: Option<String>,
    /// Songs only: marked explicit / a music video rather than the studio track.
    pub explicit: bool,
    pub video: bool,
    /// Playlists only: owned by the user, so it can be deleted.
    pub editable: bool,
    /// Playlists only: made by the user on a source that can't edit it from here.
    pub mine: bool,
    /// Which source it came from: `yt` for YouTube Music, otherwise a configured source's id.
    pub source: Option<String>,
    /// From a source that is off or unreachable (library snapshot): shown greyed out, `reason` is the tooltip.
    pub unavailable: bool,
    pub reason: Option<String>,
    /// Albums and playlists: whether the source supports saving/favoriting this item.
    pub savable: bool,
    /// Library-backed sources (Jellyfin, Navidrome): explicit server-reported favorite state. `None` for catalog sources.
    pub saved: Option<bool>,
}

/// Content filters from the settings page (upstream `HideExplicitKey` / `HideVideoSongsKey`); applied as responses arrive.
pub static HIDE_EXPLICIT: AtomicBool = AtomicBool::new(false);
pub static HIDE_VIDEO: AtomicBool = AtomicBool::new(false);

pub(crate) fn hidden(explicit: bool, video: bool) -> bool {
    explicit && HIDE_EXPLICIT.load(Ordering::Relaxed) || video && HIDE_VIDEO.load(Ordering::Relaxed)
}

/// Home shelves the user hid, as `HOME_*` bits; applied to the feed as it arrives (shelf titles are all the daemon gives).
pub static HOME_HIDE: AtomicU8 = AtomicU8::new(0);
pub const HOME_SHELVES: [(u8, &[&str]); 4] = [(1, &["listen again", "recent"]), (2, &["mood", "genre"]), (4, &["quick picks", "top picks"]), (8, &["short"])];
pub const HOME_MUSIC_ONLY: u8 = 16;

pub fn clean_home(v: &mut Vec<Section>) {
    let m = HOME_HIDE.load(Ordering::Relaxed);
    v.retain(|s| {
        let t = s.title.to_lowercase();
        !HOME_SHELVES.iter().any(|(bit, words)| m & bit != 0 && words.iter().any(|w| t.contains(w))) && (m & HOME_MUSIC_ONLY == 0 || !["podcast", "episode"].iter().any(|w| t.contains(w)))
    });
    if m & HOME_MUSIC_ONLY != 0 {
        v.iter_mut().for_each(|s| s.items.retain(|i| !i.video));
        v.retain(|s| !s.items.is_empty());
    }
}

pub fn clean_sections(v: &mut Vec<Section>) {
    for s in v.iter_mut() {
        s.items.retain(|i| !hidden(i.explicit, i.video));
    }
    v.retain(|s| !s.items.is_empty());
}

/// Shown where a song's or album's artist line is empty (server files without artist tags); display-only, never a link.
pub const UNKNOWN_ARTIST: &str = "Unknown Artist";

/// A real artist credit: neither empty nor the placeholder (Last.fm rejects those).
pub fn real_artist(a: &str) -> bool {
    !a.trim().is_empty() && a != UNKNOWN_ARTIST
}

impl Item {
    /// Source id, with YouTube Music (no source set) as `yt`.
    pub fn src(&self) -> &str {
        self.source.as_deref().unwrap_or("yt")
    }

    /// The subtitle, or the placeholder for a song or album that has none (playlists and artists legitimately have none).
    pub fn sub(&self) -> &str {
        match self.subtitle.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => s,
            None if matches!(self.r#type.as_str(), "song" | "album" | "video") => UNKNOWN_ARTIST,
            None => "",
        }
    }

    /// A song item as a playable track; the subtitle holds the artists.
    pub fn track(&self) -> Track {
        Track {
            id: self.id.clone(),
            title: self.title.clone(),
            artists: self.subtitle.as_deref().unwrap_or("").split(", ").filter(|a| !a.is_empty()).map(String::from).collect(),
            album: self.album.clone(),
            duration_sec: self.duration_sec,
            thumbnail: self.thumbnail.clone(),
            source: self.source.as_deref().filter(|s| *s != "yt").unwrap_or("youtube").into(),
            artist_id: self.artist_id.clone(),
            album_id: self.album_id.clone(),
            explicit: self.explicit,
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Section {
    pub title: String,
    /// Source id the shelf comes from; none when it mixes several.
    pub source: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_sec: Option<u32>,
    pub thumbnail: Option<String>,
    /// `youtube` or `yt` for YouTube Music, otherwise a source's id.
    pub source: String,
    /// Browse id of the first artist (YouTube only).
    pub artist_id: Option<String>,
    /// Browse id of the album (YouTube only).
    pub album_id: Option<String>,
    pub explicit: bool,
    pub video: bool,
    /// Disc of a multi-disc album (local files, Jellyfin); the album page splits its list on it.
    pub disc: Option<u32>,
    /// Position on its disc, from the tags; the album page shows it instead of the row number.
    pub track_no: Option<u32>,
    /// Favorited on its own source (Jellyfin, Navidrome) when the list was fetched.
    #[serde(default)]
    pub liked: bool,
    /// Spotify only: the YouTube counterpart is still being looked up.
    #[serde(default)]
    pub resolving: bool,
    /// Spotify only: no YouTube counterpart was found; the row keeps its Spotify metadata.
    #[serde(default)]
    pub unavailable: bool,
    /// Spotify source rows: a counterpart exists, and the row stays a Spotify track.
    #[serde(default)]
    pub matched: bool,
}

impl Track {
    /// As a song row, for the places that draw items.
    pub fn item(&self) -> Item {
        Item {
            r#type: "song".into(),
            id: self.id.clone(),
            title: self.title.clone(),
            subtitle: (!self.artists.is_empty()).then(|| self.artists.join(", ")),
            thumbnail: self.thumbnail.clone(),
            duration_sec: self.duration_sec,
            artist_id: self.artist_id.clone(),
            album: self.album.clone(),
            album_id: self.album_id.clone(),
            explicit: self.explicit,
            video: self.video,
            source: Some(self.source.clone()),
            ..Default::default()
        }
    }

    pub fn dur(&self) -> String {
        self.duration_sec.map_or(String::new(), |s| format!("{}:{:02}", s / 60, s % 60))
    }
}

/// What a playlist can take from some songs: those of its own source as they are, those of other providers by their YouTube Music
/// match (`convert`, only for YouTube Music playlists), and how many cannot go on it at all (`refused`).
#[derive(Default)]
pub struct Plan {
    pub direct: Vec<Track>,
    pub convert: Vec<Track>,
    pub refused: usize,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.direct.is_empty() && self.convert.is_empty()
    }
}

/// The daemon's answer to `/youtube/match`: the matched track, or none.
#[derive(Deserialize, Default)]
pub(crate) struct Match {
    pub(crate) track: Option<Track>,
    /// The daemon's search failed (rate limit, network); the row should stay retryable rather than look unmatched.
    #[serde(default)]
    retry: bool,
}

/// The daemon route that finds a track's YouTube Music counterpart.
pub(crate) fn match_path(t: &Track) -> String {
    format!(
        "/youtube/match?id={}&title={}&artist={}&duration={}&album={}",
        backend::enc(&t.id),
        backend::enc(&t.title),
        backend::enc(&t.artists.join(", ")),
        t.duration_sec.map_or(String::new(), |d| d.to_string()),
        backend::enc(t.album.as_deref().unwrap_or("")),
    )
}

/// Blocking: the YouTube id a Spotify track plays through.
pub fn youtube_match(t: &Track) -> Result<String, String> {
    match backend::get::<Match>(&match_path(t))? {
        Match { track: Some(m), .. } => Ok(m.id),
        Match { retry: true, .. } => Err("Couldn't search YouTube Music; try again".into()),
        _ => Err(format!("“{}” isn't on YouTube Music", t.title)),
    }
}

#[derive(serde::Serialize)]
struct ExportReq<'a> {
    title: &'a str,
    #[serde(rename = "videoIds")]
    video_ids: &'a [String],
}

#[derive(Deserialize)]
struct ExportRes {
    id: String,
    added: usize,
}

struct Wanted {
    detail: Arc<Remote<Detail>>,
    ctx: Context,
    wanted: BTreeSet<usize>,
    active: HashSet<usize>,
    seen: Instant,
}

/// Resolves only the Spotify rows currently near the viewport. The UI replaces each playlist's wanted range as
/// it scrolls, so a fast fling never leaves a queue of off-screen lookups behind.
struct SpotifyMatcher {
    windows: Mutex<HashMap<String, Wanted>>,
    wake: Condvar,
    /// Lookups finished since the titlebar island last collected them.
    done: AtomicUsize,
}

impl SpotifyMatcher {
    fn start() -> Arc<Self> {
        let this = Arc::new(Self { windows: Default::default(), wake: Condvar::new(), done: AtomicUsize::new(0) });
        for _ in 0..2 {
            let this = this.clone();
            std::thread::spawn(move || this.work());
        }
        this
    }

    fn request(&self, ctx: &Context, id: &str, detail: &Arc<Remote<Detail>>, rows: Vec<usize>) {
        let mut desired = BTreeSet::new();
        if let State::Ready(d) = &mut *detail.lock() {
            let d = Arc::make_mut(d);
            for i in rows {
                let Some(t) = d.tracks.get_mut(i) else { continue };
                // Direct playback needs no match; the import page (bare ids) still does.
                if t.source != "spotify" || t.unavailable || t.matched || (crate::spotify::direct() && t.id.starts_with("spotify:")) {
                    continue;
                }
                if !t.resolving {
                    t.resolving = true;
                    ctx.request_repaint();
                }
                desired.insert(i);
            }
        }
        let mut windows = self.windows.lock().unwrap();
        let w = windows.entry(id.to_string()).or_insert_with(|| Wanted {
            detail: detail.clone(),
            ctx: ctx.clone(),
            wanted: BTreeSet::new(),
            active: HashSet::new(),
            seen: Instant::now(),
        });
        w.detail = detail.clone();
        w.ctx = ctx.clone();
        w.seen = Instant::now();
        w.wanted = desired.into_iter().filter(|i| !w.active.contains(i)).collect();
        drop(windows);
        self.wake.notify_all();
    }

    fn work(&self) {
        loop {
            let (id, i, detail, ctx) = self.next_job();
            let Some(t) = detail.ready().and_then(|d| d.tracks.get(i).cloned()) else {
                self.finish(&id, i);
                continue;
            };
            if t.source != "spotify" || t.unavailable || t.matched || !t.resolving {
                self.finish(&id, i);
                continue;
            }
            let path = match_path(&t);
            let answer = backend::get::<Match>(&path);
            let retry = match &answer {
                Ok(m) => m.retry,
                Err(_) => true,
            };
            if let State::Ready(d) = &mut *detail.lock() {
                if let Some(t) = Arc::make_mut(d).tracks.get_mut(i) {
                    match answer {
                        Ok(m) => match m.track {
                            // A source's page keeps the Spotify track; the import page becomes the YouTube songs it exports.
                            Some(_) if t.id.starts_with("spotify:") => (t.resolving, t.matched) = (false, true),
                            Some(yt) => *t = yt,
                            None => {
                                t.resolving = false;
                                t.unavailable = true;
                            }
                        },
                        Err(_) => {}
                    }
                }
            }
            if !retry {
                self.done.fetch_add(1, Ordering::Relaxed);
            }
            ctx.request_repaint();
            if retry {
                std::thread::sleep(Duration::from_secs(3));
            }
            self.finish(&id, i);
        }
    }

    fn next_job(&self) -> (String, usize, Arc<Remote<Detail>>, Context) {
        let mut windows = self.windows.lock().unwrap();
        loop {
            for (id, w) in windows.iter_mut() {
                if w.seen.elapsed() > Duration::from_secs(3) {
                    w.wanted.clear();
                }
                while let Some(i) = w.wanted.pop_first() {
                    if w.active.insert(i) {
                        return (id.clone(), i, w.detail.clone(), w.ctx.clone());
                    }
                }
            }
            windows = self.wake.wait(windows).unwrap();
        }
    }

    fn finish(&self, id: &str, i: usize) {
        if let Some(w) = self.windows.lock().unwrap().get_mut(id) {
            w.active.remove(&i);
        }
    }

    fn clear(&self) {
        self.windows.lock().unwrap().clear();
    }

    /// Lookups still queued or running.
    fn pending(&self) -> usize {
        self.windows.lock().unwrap().values().map(|w| w.wanted.len() + w.active.len()).sum()
    }
}

/// Query completions and the songs, albums and artists YouTube Music suggests for a half-typed search.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Suggest {
    pub queries: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Detail {
    pub item: Item,
    pub description: Option<String>,
    pub tracks: Vec<Track>,
    pub sections: Vec<Section>,
    /// Artists only: the channel subscriptions go through, whether the user is subscribed, and e.g. "1.2M monthly audience".
    pub channel_id: Option<String>,
    pub subscribed: bool,
    pub monthly_listeners: Option<String>,
}

fn fetch_library() -> Result<Vec<(usize, Item)>, String> {
    let parts: Vec<Result<Vec<Item>, String>> = std::thread::scope(|s| {
        let hs = ["playlists", "albums", "artists"].map(|kind| s.spawn(move || backend::get(&format!("/mix/library/{kind}"))));
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("library fetch panicked".into()))).collect()
    });
    let mut all = vec![];
    for (n, items) in (1..).zip(parts) {
        all.extend(items?.into_iter().map(|i| (n, i)));
    }
    Ok(all)
}

/// YouTube Music's liked songs. Its "library songs" also hold whatever saved albums brought along.
const YT_LIKED: &str = "LM";

fn from_youtube(i: &Item) -> bool {
    i.source.as_deref().is_none_or(|s| s == "yt")
}

/// Whether shuffling the library reads this playlist: the user's own, or their YouTube likes.
fn shuffled_playlist(i: &Item) -> bool {
    !i.unavailable && (i.editable || i.mine || (i.id == YT_LIKED && from_youtube(i)))
}

/// Blocking: one source's liked songs, the tracks of the playlists they made and of their saved albums, once each, handed
/// to `emit` in batches as they arrive so drawing from them needn't wait for all of it. `emit` returning false stops the
/// gathering. A playlist or album that fails to load is skipped; `Err` only when there is nothing at all.
pub fn gather_library(source: &str, emit: impl Fn(Vec<Track>) -> bool + Sync) -> Result<(), String> {
    let (seen, stop) = (Mutex::new(std::collections::HashSet::new()), AtomicBool::new(false));
    let send = |mut songs: Vec<Track>| {
        {
            let mut seen = seen.lock().unwrap();
            songs.retain(|t| !t.unavailable && !hidden(t.explicit, t.video) && seen.insert(t.id.clone()));
        }
        if !songs.is_empty() && !emit(songs) {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let (mut pages, mut error) = (vec![], None);
    let mut list = |kind: &str| match backend::get::<Vec<Item>>(&format!("/source/{source}/library/{kind}")) {
        Ok(v) => v.into_iter().filter(|i| !i.unavailable).collect(),
        Err(e) => {
            error = Some(e);
            vec![]
        }
    };
    send(list("songs").iter().filter(|i| !from_youtube(i)).map(|i| i.track()).collect());
    pages.extend(list("playlists").iter().filter(|i| shuffled_playlist(i)).map(|i| format!("/music/playlist/{}", i.id)));
    // YouTube's likes first: they are what starts playing when it is the only source.
    pages.sort_by_key(|p| !p.ends_with("/LM"));
    pages.extend(list("albums").iter().map(|i| format!("/music/album/{}", i.id)));
    // Four at a time, so a big library doesn't flood the source.
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let Some(path) = pages.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    if let Ok(d) = backend::get::<Detail>(path) {
                        send(d.clean().tracks);
                    }
                }
            });
        }
    });
    match error {
        Some(e) if seen.lock().unwrap().is_empty() => Err(e),
        _ => Ok(()),
    }
}

impl Detail {
    /// What playing this page plays: its track list, or for artists the songs on their shelves.
    fn clean(mut self) -> Self {
        self.tracks.retain(|t| !hidden(t.explicit, t.video));
        clean_sections(&mut self.sections);
        self
    }

    pub fn songs(&self) -> Vec<Track> {
        if !self.tracks.is_empty() {
            return self.tracks.clone();
        }
        self.sections.iter().flat_map(|s| &s.items).filter(|i| i.r#type == "song").map(|i| i.track()).collect()
    }
}

/// One counted play, as the daemon logged it.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Play {
    /// Epoch milliseconds.
    pub at: i64,
    pub track: Track,
}

/// Every logged play, oldest first.
#[derive(Default)]
pub struct Log(pub Vec<Play>);

/// How far back the History & stats page looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Range {
    Week,
    Month,
    Year,
    #[default]
    All,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Week, Range::Month, Range::Year, Range::All];

    pub fn label(self) -> &'static str {
        ["Week", "Month", "Year", "All time"][self as usize]
    }

    /// First local day of the range, matching the activity bars: the last 7 or 30 days including today, or the last 12 months
    /// including this one. Also the start of the period before it, for the change in the header.
    fn start(self, today: chrono::NaiveDate) -> Option<(chrono::NaiveDate, chrono::NaiveDate)> {
        use chrono::{Datelike, Days, Months};
        let back = |n: u64| today.checked_sub_days(Days::new(n - 1)).unwrap_or(today);
        match self {
            Range::Week => Some((back(7), back(14))),
            Range::Month => Some((back(30), back(60))),
            Range::Year => {
                let m = today.with_day(1).unwrap_or(today);
                Some((m.checked_sub_months(Months::new(11)).unwrap_or(m), m.checked_sub_months(Months::new(23)).unwrap_or(m)))
            }
            Range::All => None,
        }
    }
}

/// A source's share of the plays in range: id, plays, seconds.
pub type SourceShare = (String, usize, u32);

/// One step of the activity chart: its axis label (empty for unlabelled steps), a second line under it, and the name a tooltip uses.
#[derive(Default, Clone)]
pub struct Bar {
    pub label: String,
    pub sub: String,
    pub name: String,
    pub plays: usize,
}

/// Lowercased letters and digits of `s`, without credits and edition tags in brackets or after a dash, so the same song
/// matches across sources ("Song (feat. X)" on YouTube, "Song - Remastered 2011" on Spotify).
fn plain(s: &str) -> String {
    const TAGS: [&str; 12] = ["feat", "ft.", "with ", "prod", "remaster", "version", "edit", "official", "video", "audio", "lyric", "mv"];
    let lower = s.to_lowercase();
    let mut out = String::new();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find(['(', '[', '（', '【']) {
        out.push_str(&rest[..i]);
        let close = rest[i..].find([')', ']', '）', '】']).map_or(rest.len(), |j| i + j + rest[i + j..].chars().next().map_or(1, char::len_utf8));
        let inner = &rest[i..close];
        if !TAGS.iter().any(|t| inner.contains(t)) {
            out.push_str(inner);
        }
        rest = &rest[close..];
    }
    out.push_str(rest);
    if let Some(i) = out.find(" - ").filter(|&i| TAGS.iter().any(|t| out[i..].contains(t))) {
        out.truncate(i);
    }
    out.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The same song from any source: first artist and title, made plain. Falls back to the id when the title is empty.
pub fn song_key(t: &Track) -> String {
    let title = plain(&t.title);
    if title.is_empty() {
        return t.id.clone();
    }
    format!("{}\u{0}{title}", t.artists.first().map_or(String::new(), |a| plain(a)))
}

/// What the History & stats page shows for one range and source filter.
#[derive(Default)]
pub struct Stats {
    pub plays: usize,
    pub songs: usize,
    pub artists: usize,
    pub secs: u32,
    /// Name, browse id (known when they were a song's first artist) and plays.
    pub top_artists: Vec<(String, Option<String>, usize)>,
    pub top_songs: Vec<(Item, usize)>,
    /// Every source with plays in range (ignoring the source filter), most played first.
    pub sources: Vec<SourceShare>,
    /// Plays per day (week, month) or month (year, all time), oldest first.
    pub bars: Vec<Bar>,
    /// Listening time in the period just before this one (none for all time), for the change shown in the header.
    pub prev_secs: Option<u32>,
    /// Local days with at least one play.
    pub days_active: usize,
    /// Plays by local hour of day.
    pub hours: [usize; 24],
    /// Newest first, grouped by local day: label and the plays.
    pub days: Vec<(String, Vec<Play>)>,
}

fn day_label(at: i64, now: chrono::DateTime<chrono::Local>) -> String {
    use chrono::{Datelike, TimeZone};
    let d = chrono::Local.timestamp_millis_opt(at).single().unwrap_or(now).date_naive();
    match (now.date_naive() - d).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => d.format("%A").to_string(),
        _ if d.year() == now.year() => d.format("%-d %B").to_string(),
        _ => d.format("%-d %B %Y").to_string(),
    }
}

/// `plays` oldest first.
fn bars(plays: &[&Play], range: Range, now: chrono::DateTime<chrono::Local>) -> Vec<Bar> {
    use chrono::{Datelike, Days, Months, TimeZone};
    let today = now.date_naive();
    let monthly = matches!(range, Range::Year | Range::All);
    let ago = |at: i64| -> usize {
        let d = chrono::Local.timestamp_millis_opt(at).single().map_or(today, |t| t.date_naive());
        let n = if monthly { (today.year() - d.year()) as i64 * 12 + today.month() as i64 - d.month() as i64 } else { (today - d).num_days() };
        n.max(0) as usize
    };
    let n = match range {
        Range::Week => 7,
        Range::Month => 30,
        Range::Year => 12,
        Range::All => plays.first().map_or(1, |p| ago(p.at) + 1).clamp(1, 24),
    };
    let mut v = vec![0; n];
    for p in plays {
        if let Some(i) = n.checked_sub(1 + ago(p.at)) {
            v[i] += 1;
        }
    }
    (0..n)
        .map(|i| {
            let a = n - 1 - i;
            let d = if monthly { today.checked_sub_months(Months::new(a as u32)) } else { today.checked_sub_days(Days::new(a as u64)) }.unwrap_or(today);
            let (label, sub, name) = match range {
                Range::Week => (d.format("%a").to_string(), d.format("%-d").to_string(), d.format("%a %-d").to_string()),
                Range::Month => (if a % 5 == 0 { d.format("%-d").to_string() } else { String::new() }, if a % 5 == 0 { d.format("%b").to_string() } else { String::new() }, d.format("%-d %b").to_string()),
                _ => (if n <= 12 || a % 3 == 0 { d.format("%b").to_string() } else { String::new() }, String::new(), d.format("%B %Y").to_string()),
            };
            Bar { label, sub, name, plays: v[i] }
        })
        .collect()
}

/// What the play log says about one artist.
pub struct You {
    pub plays: usize,
    secs: u32,
    /// Epoch milliseconds of the first play.
    since: i64,
    place: usize,
    pub top: Track,
    pub top_plays: usize,
}

impl You {
    /// "Most played", "2nd most played"...
    pub fn rank(&self) -> String {
        let n = self.place;
        let th = match (n % 10, n % 100) { (_, 11..=13) => "th", (1, _) => "st", (2, _) => "nd", (3, _) => "rd", _ => "th" };
        if n == 1 { "Most played".into() } else { format!("{n}{th} most played") }
    }

    /// "8 hours since March 2025"
    pub fn time_since(&self) -> String {
        use chrono::TimeZone;
        let (n, unit) = if self.secs >= 3600 { (self.secs / 3600, "hour") } else { ((self.secs / 60).max(1), "minute") };
        let since = chrono::Local.timestamp_millis_opt(self.since).single().map(|d| d.format(" since %B %Y").to_string()).unwrap_or_default();
        format!("{n} {unit}{}{since}", if n == 1 { "" } else { "s" })
    }
}

impl Log {
    /// Your plays of the artist `name`, whichever source they were on; `None` without any.
    pub fn with_artist(&self, name: &str) -> Option<You> {
        let key = plain(name);
        // `plain` is slow and a log names the same few artists over and over.
        let mut keys: HashMap<&str, String> = HashMap::new();
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut songs: HashMap<String, (&Track, usize)> = HashMap::new();
        let (mut plays, mut secs, mut since) = (0, 0, 0);
        for p in &self.0 {
            let mut theirs = false;
            for a in &p.track.artists {
                let k = keys.entry(a).or_insert_with(|| plain(a));
                theirs |= *k == key;
                match counts.get_mut(k.as_str()) {
                    Some(n) => *n += 1,
                    None => { counts.insert(k.clone(), 1); }
                }
            }
            if theirs {
                if plays == 0 {
                    since = p.at;
                }
                plays += 1;
                secs += p.track.duration_sec.unwrap_or(0);
                songs.entry(song_key(&p.track)).or_insert((&p.track, 0)).1 += 1;
            }
        }
        let (top, top_plays) = songs.into_values().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.title.cmp(&a.0.title)))?;
        let mine = counts.get(&key).copied().unwrap_or(0);
        Some(You { plays, secs, since, place: 1 + counts.values().filter(|n| **n > mine).count(), top: top.clone(), top_plays })
    }

    /// Oldest first, whatever order the daemon sent.
    pub fn load(mut v: Vec<Play>) -> Self {
        v.sort_by_key(|p| p.at);
        Log(v)
    }

    pub fn stats(&self, range: Range, source: Option<&str>) -> Stats {
        let now = chrono::Local::now();
        let midnight = |d: chrono::NaiveDate| {
            use chrono::TimeZone;
            chrono::Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map_or(i64::MIN, |t| t.timestamp_millis())
        };
        let bounds = range.start(now.date_naive()).map(|(a, b)| (midnight(a), midnight(b)));
        let from = bounds.map_or(i64::MIN, |b| b.0);
        let in_range: Vec<&Play> = self.0.iter().filter(|p| p.at >= from).collect();
        let mut by_source: HashMap<&str, (usize, u32)> = HashMap::new();
        for p in &in_range {
            let e = by_source.entry(p.track.source.as_str()).or_default();
            e.0 += 1;
            e.1 += p.track.duration_sec.unwrap_or(0);
        }
        let mut sources: Vec<SourceShare> = by_source.into_iter().map(|(s, (n, t))| (s.into(), n, t)).collect();
        sources.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

        let shown: Vec<&Play> = in_range.into_iter().filter(|p| source.is_none_or(|s| p.track.source == s)).collect();
        // The same song or artist on two sources counts once; the first play with a cover names and pictures it.
        let mut songs: HashMap<String, (&Track, usize)> = HashMap::new();
        let mut artists: HashMap<String, (&str, Option<&str>, usize)> = HashMap::new();
        let (mut secs, mut hours, mut active) = (0, [0; 24], std::collections::HashSet::new());
        for p in &shown {
            use chrono::{TimeZone, Timelike};
            secs += p.track.duration_sec.unwrap_or(0);
            if let Some(t) = chrono::Local.timestamp_millis_opt(p.at).single() {
                hours[t.hour() as usize] += 1;
                active.insert(t.date_naive());
            }
            let e = songs.entry(song_key(&p.track)).or_insert((&p.track, 0));
            e.1 += 1;
            if e.0.thumbnail.is_none() {
                e.0 = &p.track;
            }
            for (i, a) in p.track.artists.iter().enumerate() {
                let e = artists.entry(plain(a)).or_insert((a, None, 0));
                e.2 += 1;
                if i == 0 && e.1.is_none() {
                    e.1 = p.track.artist_id.as_deref();
                }
            }
        }
        let mut top_artists: Vec<_> = artists.values().map(|(name, id, n)| (name.to_string(), id.map(String::from), *n)).collect();
        top_artists.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        top_artists.truncate(10);
        let (n_songs, n_artists) = (songs.len(), artists.len());
        let mut by_song: Vec<_> = songs.into_values().collect();
        by_song.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.title.cmp(&b.0.title)));
        let top_songs = by_song.into_iter().take(10).map(|(t, n)| (t.item(), n)).collect();
        let prev_secs = bounds.map(|(_, start)| {
            self.0.iter().filter(|p| (start..from).contains(&p.at) && source.is_none_or(|s| p.track.source == s)).map(|p| p.track.duration_sec.unwrap_or(0)).sum()
        });

        let mut days: Vec<(String, Vec<Play>)> = vec![];
        for p in shown.iter().rev() {
            let label = day_label(p.at, now);
            match days.last_mut() {
                Some((l, v)) if *l == label => v.push((*p).clone()),
                _ => days.push((label, vec![(*p).clone()])),
            }
        }
        let bars = bars(&shown, range, now);
        Stats { plays: shown.len(), songs: n_songs, artists: n_artists, secs, top_artists, top_songs, sources, bars, prev_secs, days_active: active.len(), hours, days }
    }
}

/// Bounded LRU cache keyed by string, evicting the least-recently-used entry past `cap`.
pub struct Cache<V> {
    map: HashMap<String, (u64, V)>,
    tick: u64,
    cap: usize,
}

impl<V> Cache<V> {
    pub fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, cap }
    }

    pub fn get(&mut self, key: &str) -> Option<&V> {
        let (used, v) = self.map.get_mut(key)?;
        self.tick += 1;
        *used = self.tick;
        Some(v)
    }

    pub fn get_or_insert_with(&mut self, key: String, f: impl FnOnce() -> V) -> V
    where
        V: Clone,
    {
        self.tick += 1;
        let t = self.tick;
        if let Some((used, v)) = self.map.get_mut(&key) {
            *used = t;
            return v.clone();
        }
        if self.cap > 0 && self.map.len() >= self.cap {
            if let Some(oldest) = self.map.iter().min_by_key(|(_, (u, _))| *u).map(|(k, _)| k.clone()) {
                self.map.remove(&oldest);
            }
        }
        let v = f();
        self.map.insert(key, (t, v.clone()));
        v
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        self.map.remove(key).map(|(_, v)| v)
    }

    pub fn retain(&mut self, mut f: impl FnMut(&str, &mut V) -> bool) {
        self.map.retain(|k, (_, v)| f(k, v));
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }
}

pub struct Data {
    pub status: Remote<backend::Status>,
    pub settings: Remote<crate::settings::Daemon>,
    pub home: Remote<Vec<Section>>,
    /// YouTube Music's explore shelves (new releases), for the empty Search page.
    pub explore: Remote<Vec<Section>>,
    pub history: Remote<Log>,
    /// Number of Spotify playlists (its listening history is not exposed).
    pub spotify: Remote<Vec<Item>>,
    /// Saved playlists, albums and artists for the sidebar, tagged with their filter index (1 playlist, 2 album, 3 artist).
    pub library: Remote<Vec<(usize, Item)>>,
    /// Bumped whenever `library` is edited in place, so the sidebar rebuilds its copy.
    pub lib_rev: AtomicUsize,
    /// Song search results by query.
    pub searches: Mutex<Cache<Arc<Remote<Vec<Track>>>>>,
    /// The exact song behind a pasted link and the search it turned into: it leads those results.
    pinned: Mutex<Option<(String, Item)>>,
    /// Album and artist search results by `type/query`.
    pub item_searches: Mutex<Cache<Arc<Remote<Vec<Item>>>>>,
    /// Artist discographies (each release with its tracks), by artist id.
    pub discos: Mutex<Cache<Arc<Remote<Vec<Detail>>>>>,
    /// Error from the last library save, shown on the album page.
    pub details: Mutex<Cache<Arc<Remote<Detail>>>>,
    /// Search suggestions by query.
    pub suggests: Mutex<Cache<Arc<Remote<Suggest>>>>,
    matcher: Arc<SpotifyMatcher>,
    exporting: Arc<AtomicBool>,
    /// A sign-in or sign-out finished: the sources list is out of date.
    pub account_changed: AtomicBool,
    /// Songs looked up by id, to learn which album a feed item sits on.
    pub song_infos: Mutex<Cache<Arc<Remote<Track>>>>,
    /// Likes and unlikes made here, by song id; they win over what the source sent, also before the liked list has loaded.
    pub provider_likes: Mutex<HashMap<String, bool>>,
    /// Prefixed ids of the favorites on SoundCloud, Jellyfin and Navidrome: SoundCloud never flags them on its tracks,
    /// and a queue restored from the last session has no flags at all.
    pub source_likes: Remote<HashSet<String>>,
    /// Ids on the loaded Liked songs page (`playlists/LM`), rebuilt when it reloads; the weak pointer pins its address.
    liked_ids: Mutex<(std::sync::Weak<Detail>, HashSet<String>)>,
    /// Set while a sign-in/out is in flight (the login window blocks), with the last error.
    pub busy: Arc<Mutex<(Option<&'static str>, Option<String>)>>,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Data {
    pub fn new() -> Self {
        Data {
            status: Remote::new(),
            settings: Remote::new(),
            home: Remote::new(),
            explore: Remote::new(),
            history: Remote::new(),
            spotify: Remote::new(),
            library: Remote::new(),
            lib_rev: AtomicUsize::new(0),
            searches: Mutex::new(Cache::new(if cfg!(target_os = "android") { 16 } else { 32 })),
            pinned: Mutex::new(None),
            item_searches: Mutex::new(Cache::new(if cfg!(target_os = "android") { 16 } else { 64 })),
            discos: Mutex::new(Cache::new(if cfg!(target_os = "android") { 12 } else { 24 })),
            details: Mutex::new(Cache::new(if cfg!(target_os = "android") { 32 } else { 48 })),
            suggests: Mutex::new(Cache::new(32)),
            matcher: SpotifyMatcher::start(),
            exporting: Default::default(),
            account_changed: Default::default(),
            song_infos: Mutex::new(Cache::new(48)),
            provider_likes: Default::default(),
            source_likes: Remote::new(),
            liked_ids: Default::default(),
            busy: Default::default(),
        }
    }

    /// `kind` is the endpoint segment: albums | artists | playlists, or `spotify` for an imported playlist.
    pub fn detail(&self, ctx: &Context, kind: &'static str, id: &str) -> Arc<Remote<Detail>> {
        let key = format!("{kind}/{id}");
        let r = self.details.lock().unwrap().get_or_insert_with(key.clone(), || Arc::new(Remote::new()));
        if kind == "spotify" {
            let path = format!("/spotify/playlists/{id}/tracks");
            let item = match &*self.spotify.lock() {
                State::Ready(v) => v.iter().find(|i| i.id == id).cloned(),
                _ => None,
            };
            let item = item.unwrap_or(Item { title: "Spotify playlist".into(), ..Default::default() });
            r.ensure_cached(ctx, &key, saved(key.clone(), move || {
                let tracks: Vec<Track> = backend::get(&path)?;
                Ok(Detail { item, tracks, ..Default::default() })
            }));
        } else {
            let path = format!("/music/{}/{id}", kind.trim_end_matches('s'));
            r.ensure_cached(ctx, &key, saved(key.clone(), move || backend::get::<Detail>(&path).map(Detail::clean)));
        }
        r
    }

    /// Queues the visible Spotify rows (± padding, filtered in page.rs) of the page `kind/id` for matching.
    pub fn want_spotify(&self, ctx: &Context, kind: &str, id: &str, rows: impl Iterator<Item = usize>) {
        let rows: Vec<usize> = rows.collect();
        if rows.is_empty() {
            return;
        }
        let detail = self.details.lock().unwrap().get(&format!("{kind}/{id}")).cloned();
        if let Some(detail) = detail {
            self.matcher.request(ctx, id, &detail, rows);
        }
    }

    /// Creates a YouTube Music playlist from the rows that already matched (unmatched rows are reported, not waited on).
    pub fn export_spotify(self: &Arc<Self>, ctx: &Context, title: &str, tracks: &[Track]) {
        if self.exporting.swap(true, Ordering::SeqCst) {
            crate::toast::info("An export is already running");
            return;
        }
        let video_ids: Vec<String> = tracks.iter().filter(|t| t.source == "youtube" && !t.id.is_empty()).map(|t| t.id.clone()).collect();
        if video_ids.is_empty() {
            self.exporting.store(false, Ordering::SeqCst);
            crate::toast::error("No matched tracks to export yet");
            return;
        }
        let title = if title.trim().is_empty() { "Spotify playlist" } else { title.trim() }.to_string();
        let total = tracks.len();
        crate::toast::info(format!("Exporting {} tracks to YouTube Music…", video_ids.len()));
        let exporting = self.exporting.clone();
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let req = ExportReq { title: &title, video_ids: &video_ids };
            match backend::post_json::<_, ExportRes>("/youtube/playlists", &req) {
                Ok(r) => {
                    let skipped = total.saturating_sub(r.added);
                    let msg = if skipped > 0 {
                        format!("Created “{title}” with {} of {total} tracks ({skipped} skipped)", r.added)
                    } else {
                        format!("Created “{title}” with {} tracks", r.added)
                    };
                    crate::toast::info(msg);
                    let item = Item { r#type: "playlist".into(), id: r.id, title: title.clone(), editable: true, ..Default::default() };
                    me.set_saved(1, item, true);
                    me.library.reset();
                }
                Err(e) => crate::toast::error(format!("Couldn't export the playlist: {e}")),
            }
            exporting.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// Edits a loaded page in place (no refetch, so no skeleton); returns the page as it was, for `put_detail`.
    fn patch_detail(&self, key: &str, f: impl FnOnce(&mut Detail)) -> Option<Arc<Detail>> {
        let r = self.details.lock().unwrap().get(key).cloned()?;
        let mut s = r.lock();
        let State::Ready(a) = &mut *s else { return None };
        let prev = a.clone();
        f(Arc::make_mut(a));
        Some(prev)
    }

    /// Puts back what `patch_detail` returned after a refused edit.
    fn put_detail(&self, key: &str, prev: Option<Arc<Detail>>) {
        let r = self.details.lock().unwrap().get(key).cloned();
        if let (Some(r), Some(prev)) = (r, prev) {
            r.replace(prev);
        }
    }

    /// Refetches a loaded page and swaps it in place when it arrives (blocking: call from a worker thread).
    fn refresh_detail(&self, kind: &str, id: &str) {
        let key = format!("{kind}s/{id}");
        let r = self.details.lock().unwrap().get(&key).cloned();
        if let Some(r) = r {
            if let Ok(d) = saved(key, || backend::get::<Detail>(&format!("/music/{kind}/{id}")).map(Detail::clean))() {
                r.replace(Arc::new(d));
            }
        }
    }

    /// Edits a playlist's sidebar entry in place.
    fn patch_library(&self, id: &str, f: impl FnOnce(&mut Item)) {
        if let State::Ready(v) = &mut *self.library.lock() {
            if let Some((_, i)) = Arc::make_mut(v).iter_mut().find(|(k, i)| *k == 1 && i.id == id) {
                f(i);
                self.lib_rev.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Creates a playlist on `source` holding `tracks` (which must come from that source).
    /// Puts `plan`'s songs on a playlist: `Some(id)` is an existing one, `None` makes a new one called `title`.
    /// Songs from other providers are first matched on YouTube Music, in the background; one toast says how it went.
    pub fn put_songs(self: &Arc<Self>, ctx: &Context, source: &str, existing: Option<&str>, title: String, plan: Plan) {
        let (me, ctx, source, existing) = (self.clone(), ctx.clone(), source.to_string(), existing.map(String::from));
        if !plan.convert.is_empty() {
            crate::toast::info(format!("Matching {} songs on YouTube Music…", plan.convert.len()));
        }
        std::thread::spawn(move || {
            let mut tracks = plan.direct;
            let mut missing = 0;
            for t in &plan.convert {
                match backend::get::<Match>(&match_path(t)) {
                    Ok(Match { track: Some(m), .. }) => tracks.push(m),
                    _ => missing += 1,
                }
            }
            let mut seen = HashSet::new();
            tracks.retain(|t| seen.insert(t.id.clone()));
            let mut note = String::new();
            if missing > 0 {
                note += &format!(" · {missing} not found on YouTube Music");
            }
            if plan.refused > 0 {
                note += &format!(" · {} can't go on a playlist here", plan.refused);
            }
            if tracks.is_empty() && existing.is_some() {
                crate::toast::error(format!("Nothing was added{note}"));
                return ctx.request_repaint();
            }
            match existing {
                Some(id) => me.edit_playlist(&ctx, &id, "add", tracks.clone(), format!("Added {} to “{title}”{note}", tracks.len()), "add to the playlist"),
                None => me.create_playlist(&ctx, &source, title, tracks, note),
            }
        });
    }

    fn create_playlist(self: &Arc<Self>, ctx: &Context, source: &str, title: String, tracks: Vec<Track>, note: String) {
        #[derive(Deserialize)]
        struct Created {
            #[allow(dead_code)]
            id: String,
        }
        let (me, ctx, source) = (self.clone(), ctx.clone(), source.to_string());
        std::thread::spawn(move || {
            let body = serde_json::json!({ "source": source, "title": title, "trackIds": tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>() });
            match backend::post_json::<_, Created>("/music/playlist", &body) {
                Ok(_) => {
                    crate::toast::info(format!("Created “{title}”{note}"));
                    me.refresh_library();
                }
                Err(e) => crate::toast::error(format!("Couldn't create the playlist: {e}")),
            }
            ctx.request_repaint();
        });
    }

    pub fn remove_from_playlist(self: &Arc<Self>, ctx: &Context, id: &str, tracks: &[Track]) {
        self.edit_playlist(ctx, id, "remove", tracks.to_vec(), "Removed from the playlist".into(), "remove it from the playlist");
    }

    /// The page changes at once; a refusal puts it back, success swaps in the daemon's version silently.
    fn edit_playlist(self: &Arc<Self>, ctx: &Context, id: &str, op: &'static str, tracks: Vec<Track>, done: String, what: &'static str) {
        let key = format!("playlists/{id}");
        // ponytail: removal drops every copy of the track from the cached page until the refresh corrects it.
        let prev = self.patch_detail(&key, |d| match op {
            "add" if ADD_TOP.load(Ordering::Relaxed) => d.tracks.splice(0..0, tracks.iter().cloned()).for_each(drop),
            "add" => d.tracks.extend(tracks.iter().cloned()),
            _ => d.tracks.retain(|t| !tracks.iter().any(|r| r.id == t.id)),
        });
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let body = serde_json::json!({ "trackIds": tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), "top": op == "add" && ADD_TOP.load(Ordering::Relaxed) });
            match backend::send_json_ok("POST", &format!("/music/playlist/{}/{op}", backend::enc(&id)), &body) {
                Ok(()) => {
                    crate::toast::info(done);
                    me.refresh_detail("playlist", &id);
                }
                Err(e) => {
                    me.put_detail(&key, prev);
                    crate::toast::error(format!("Couldn't {what}: {e}"));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn rename_playlist(self: &Arc<Self>, ctx: &Context, id: &str, new: String) {
        let key = format!("playlists/{id}");
        let old = self.library_item(id).map(|i| i.title);
        let prev = self.patch_detail(&key, |d| d.item.title = new.clone());
        self.patch_library(id, |i| i.title = new.clone());
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            match backend::send_json_ok("PUT", &format!("/music/playlist/{}", backend::enc(&id)), &serde_json::json!({ "title": new })) {
                Ok(()) => {
                    crate::toast::info("Playlist renamed");
                    me.refresh_detail("playlist", &id);
                }
                Err(e) => {
                    me.put_detail(&key, prev);
                    if let Some(old) = old {
                        me.patch_library(&id, |i| i.title = old);
                    }
                    crate::toast::error(format!("Couldn't rename the playlist: {e}"));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Sets the cover of a playlist, album or artist (`kind` is the singular) from an image file.
    pub fn set_image(self: &Arc<Self>, ctx: &Context, kind: &'static str, id: &str, path: std::path::PathBuf) {
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let sent = (|| {
                let mime = match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
                    Some("jpg" | "jpeg") => "image/jpeg",
                    Some("png") => "image/png",
                    Some("webp") => "image/webp",
                    _ => return Err("Use a JPEG, PNG or WebP image".to_string()),
                };
                let bytes = std::fs::read(&path).map_err(|e| format!("couldn't read the file: {e}"))?;
                backend::put_bytes(&format!("/music/image/{kind}/{}", backend::enc(&id)), mime, &bytes)
            })();
            match sent {
                Ok(()) => {
                    crate::toast::info("Image updated");
                    me.refresh_detail(kind, &id);
                    me.refresh_library();
                    me.home.reset();
                }
                Err(e) => crate::toast::error(format!("Couldn't change the image: {e}")),
            }
            ctx.request_repaint();
        });
    }

    /// Deletes a playlist the user owns. It leaves the sidebar at once; a refusal puts it back, success refreshes the library in place.
    pub fn delete_playlist(self: &Arc<Self>, ctx: &Context, id: &str) {
        let item = self.library_item(id).unwrap_or_else(|| self.known_item("playlists", id, "playlist"));
        self.set_saved(1, item.clone(), false);
        let (me, ctx) = (self.clone(), ctx.clone());
        let path = format!("/music/playlist/{}", backend::enc(id));
        std::thread::spawn(move || {
            match backend::delete(&path) {
                Ok(()) => {
                    crate::toast::info("Playlist deleted");
                    let key = format!("playlists/{}", item.id);
                    let _ = std::fs::remove_file(page_path(&pages_dir(), &key));
                    me.details.lock().unwrap().remove(&key);
                    me.refresh_library();
                }
                Err(e) => {
                    me.set_saved(1, item, true);
                    crate::toast::error(format!("Couldn't delete the playlist: {e}"));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn library_item(&self, id: &str) -> Option<Item> {
        match &*self.library.lock() {
            State::Ready(v) => v.iter().find(|(k, i)| *k == 1 && i.id == id).map(|(_, i)| i.clone()),
            _ => None,
        }
    }

    pub fn song_info(&self, ctx: &Context, id: &str) -> Arc<Remote<Track>> {
        let r = self.song_infos.lock().unwrap().get_or_insert_with(id.to_string(), || Arc::new(Remote::new()));
        let path = format!("/music/song/{}", backend::enc(id));
        r.ensure(ctx, move || backend::get(&path));
        r
    }

    pub fn search(&self, ctx: &Context, q: &str) -> Arc<Remote<Vec<Track>>> {
        let r = self.searches.lock().unwrap().get_or_insert_with(q.to_string(), || Arc::new(Remote::new()));
        let path = format!("/mix/search?q={}", backend::enc(q));
        let pin = self.pinned(q).map(|i| i.track());
        r.ensure(ctx, move || backend::get::<Vec<Track>>(&path).map(|mut v| {
            v.retain(|t| !hidden(t.explicit, t.video));
            if let Some(p) = pin {
                v.retain(|t| t.id != p.id);
                v.insert(0, p);
            }
            v
        }));
        r
    }

    fn pinned(&self, q: &str) -> Option<Item> {
        self.pinned.lock().unwrap().as_ref().filter(|p| p.0 == q).map(|p| p.1.clone())
    }

    /// Makes `it` the top result and first song of the search for `q`.
    pub fn pin(&self, q: &str, it: Item) {
        // Results already fetched for either the old pin or the new one are asked for again.
        let old = self.pinned.lock().unwrap().replace((q.to_string(), it));
        for q in old.iter().map(|p| p.0.as_str()).chain([q]) {
            self.searches.lock().unwrap().remove(q);
            for kind in ["top", "song"] {
                self.item_searches.lock().unwrap().remove(&format!("{kind}/0/{q}"));
            }
        }
    }

    pub fn suggest(&self, ctx: &Context, q: &str) -> Arc<Remote<Suggest>> {
        let r = self.suggests.lock().unwrap().get_or_insert_with(q.to_string(), || Arc::new(Remote::new()));
        let path = format!("/mix/suggest?q={}", backend::enc(q));
        r.ensure(ctx, move || backend::get::<Suggest>(&path).map(|mut s| {
            s.items.retain(|i| !hidden(i.explicit, i.video));
            s
        }));
        r
    }

    /// Starts loading the explore shelves, if it hasn't.
    pub fn ensure_explore(&self, ctx: &Context) {
        self.explore.ensure(ctx, || {
            let mut v: Vec<Section> = backend::get("/youtube/explore")?;
            v.iter_mut().for_each(|s| s.source = Some("youtube".into()));
            Ok(v)
        });
    }

    /// Starts loading the play log behind History & stats, if it hasn't.
    pub fn ensure_history(&self, ctx: &Context) {
        self.history.ensure(ctx, || Ok(Log::load(backend::get("/history/plays")?)));
    }

    /// Spotify rows still being matched to YouTube Music, and how many finished since `import_collect`.
    pub fn import_progress(&self) -> (usize, usize) {
        (self.matcher.done.load(Ordering::Relaxed), self.matcher.pending())
    }

    /// Takes the finished-lookup count, starting the next run from zero.
    pub fn import_collect(&self) -> usize {
        self.matcher.done.swap(0, Ordering::Relaxed)
    }

    /// Page `page` of the results of one type (`kind`: song | video | album | artist | top) matching `q`.
    pub fn search_items(&self, ctx: &Context, q: &str, kind: &'static str, page: usize) -> Arc<Remote<Vec<Item>>> {
        let r = self.item_searches.lock().unwrap().get_or_insert_with(format!("{kind}/{page}/{q}"), || Arc::new(Remote::new()));
        let path = format!("/mix/search/items?q={}&type={kind}&page={page}", backend::enc(q));
        // A Videos search is the user asking for videos, so "Hide video songs" must not empty it.
        let keep_video = kind == "video";
        let pin = self.pinned(q).filter(|_| page == 0 && matches!(kind, "top" | "song"));
        r.ensure(ctx, move || backend::get::<Vec<Item>>(&path).map(move |mut v| {
            v.retain(|i| !hidden(i.explicit, i.video && !keep_video));
            if let Some(p) = pin {
                v.retain(|i| i.id != p.id);
                v.insert(0, p);
            }
            v
        }));
        r
    }

    /// Every album, EP and single of an artist with its tracks, newest first.
    pub fn discography(&self, ctx: &Context, artist_id: &str) -> Arc<Remote<Vec<Detail>>> {
        let r = self.discos.lock().unwrap().get_or_insert_with(artist_id.to_string(), || Arc::new(Remote::new()));
        let path = format!("/music/discography/{}", backend::enc(artist_id));
        r.ensure(ctx, move || backend::get::<Vec<Detail>>(&path).map(|v| v.into_iter().map(Detail::clean).filter(|d| !d.tracks.is_empty()).collect()));
        r
    }

    /// Clears transient detail, discography, search, suggestion and song-info caches while keeping library, home, history and account state.
    pub fn trim_caches(&self) {
        self.searches.lock().unwrap().clear();
        self.item_searches.lock().unwrap().clear();
        self.suggests.lock().unwrap().clear();
        self.song_infos.lock().unwrap().clear();
        self.discos.lock().unwrap().clear();
        self.details.lock().unwrap().clear();
    }

    /// Drops what was fetched under the old content filters so it is fetched again (Spotify imports keep their match progress).
    pub fn refilter(&self) {
        self.discos.lock().unwrap().clear();
        self.home.reset();
        self.details.lock().unwrap().retain(|k, _| k.starts_with("spotify/"));
        self.searches.lock().unwrap().clear();
        self.item_searches.lock().unwrap().clear();
        self.suggests.lock().unwrap().clear();
    }

    pub fn load_spotify(&self, ctx: &Context) {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Pl {
            id: String,
            title: String,
            owner: Option<String>,
            thumbnail: Option<String>,
        }
        self.spotify.ensure(ctx, || {
            let v: Vec<Pl> = backend::get("/spotify/playlists")?;
            Ok(v.into_iter().map(|p| Item { r#type: "spotify".into(), id: p.id, title: p.title, subtitle: p.owner, thumbnail: p.thumbnail, ..Default::default() }).collect())
        });
    }

    pub fn load_library(&self, ctx: &Context) {
        self.library.ensure_cached(ctx, "library", saved("library".into(), fetch_library));
    }

    /// Refetches the library and swaps it in place (blocking: call from a worker thread).
    fn refresh_library(&self) {
        if let Ok(v) = saved("library".into(), fetch_library)() {
            self.library.replace(Arc::new(v));
            self.lib_rev.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn reset_content(&self) {
        self.status.reset();
        self.home.reset();
        self.history.reset();
        self.spotify.reset();
        self.library.reset();
        self.source_likes.reset();
        self.provider_likes.lock().unwrap().clear();
        self.trim_caches();
        self.matcher.clear();
        PAGES_GEN.fetch_add(1, Ordering::SeqCst);
        // Tests call this too; they must not wipe the real cache.
        if !cfg!(test) {
            let _ = std::fs::remove_dir_all(pages_dir());
        }
    }

    /// Adds or removes a sidebar entry (`n`: 1 playlist, 2 album, 3 artist) right away, without waiting on YouTube's eventually-consistent library.
    fn set_saved(&self, n: usize, item: Item, on: bool) {
        if let State::Ready(v) = &mut *self.library.lock() {
            let v = Arc::make_mut(v);
            v.retain(|(k, i)| !(*k == n && i.id == item.id));
            if on {
                v.insert(0, (n, item));
            }
            self.lib_rev.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The loaded page item for `kind/id`, else a bare one.
    fn known_item(&self, kind: &str, id: &str, r#type: &str) -> Item {
        let page = self.details.lock().unwrap().get(&format!("{kind}/{id}")).cloned();
        if let Some(p) = page {
            if let State::Ready(d) = &*p.lock() {
                return Item { r#type: r#type.into(), id: id.into(), ..d.item.clone() };
            }
        }
        Item { r#type: r#type.into(), id: id.into(), ..Default::default() }
    }

    /// Updates `saved` on a cached detail page (`kind/id`) and its matching `self.library` entry without removing it.
    fn set_item_saved(&self, kind: &str, id: &str, on: bool) {
        let key = format!("{kind}/{id}");
        let page = self.details.lock().unwrap().get(&key).cloned();
        if let Some(p) = page {
            if let State::Ready(d) = &mut *p.lock() {
                Arc::make_mut(d).item.saved = Some(on);
            }
        }
        let n = match kind {
            "playlists" => 1,
            "albums" => 2,
            "artists" => 3,
            _ => return,
        };
        if let State::Ready(v) = &mut *self.library.lock() {
            if v.iter().any(|(k, i)| *k == n && i.id == id) {
                for (k, i) in Arc::make_mut(v).iter_mut() {
                    if *k == n && i.id == id {
                        i.saved = Some(on);
                    }
                }
                self.lib_rev.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Adds or removes an album (`kind` albums) or playlist from the library or favorites. The UI and toast update at once; a refusal puts it back.
    pub fn save(self: &Arc<Self>, ctx: &Context, kind: &'static str, id: &str, on: bool) {
        if kind == "playlists" && (self.library_item(id).is_some_and(|i| i.editable || i.mine) || {
            let item = self.known_item(kind, id, "playlist");
            item.editable || item.mine
        }) {
            return;
        }
        let (toast, revert): (&'static str, Box<dyn FnOnce(&Data) + Send>) = if kind == "albums" && id.contains(":t-") {
            let track = self.details.lock().unwrap().get(&format!("albums/{id}")).cloned().and_then(|p| match &*p.lock() {
                State::Ready(d) => d.tracks.first().cloned(),
                _ => None,
            });
            if let Some(tr) = &track {
                self.mirror_like(tr.clone(), on);
            }
            (
                if on { "Added to liked songs" } else { "Removed from liked songs" },
                Box::new(move |me: &Data| {
                    if let Some(tr) = track {
                        me.mirror_like(tr, !on);
                    }
                }),
            )
        } else {
            let (n, ty) = if kind == "albums" { (2, "album") } else { (1, "playlist") };
            let item = self.known_item(kind, id, ty);
            if item.saved.is_some() || self.library_item(id).is_some_and(|i| i.saved.is_some()) {
                let id = id.to_string();
                self.set_item_saved(kind, &id, on);
                (
                    if on { "Added to favorites" } else { "Removed from favorites" },
                    Box::new(move |me: &Data| me.set_item_saved(kind, &id, !on)),
                )
            } else {
                self.set_saved(n, item.clone(), on);
                (
                    if on { "Saved to your library" } else { "Removed from your library" },
                    Box::new(move |me: &Data| me.set_saved(n, item, !on)),
                )
            }
        };
        crate::toast::info(toast);
        let (me, ctx) = (self.clone(), ctx.clone());
        let path = format!("/music/save/{kind}/{}?on={on}", backend::enc(id));
        std::thread::spawn(move || {
            if let Err(e) = backend::post(&path) {
                revert(&me);
                crate::toast::error(format!("Couldn't update your library: {e}"));
            }
            ctx.request_repaint();
        });
    }

    /// Whether the song is liked, from what has loaded so far.
    pub fn is_liked(&self, track: &Track) -> bool {
        if let Some(&on) = self.provider_likes.lock().unwrap().get(&track.id) {
            return on;
        }
        track.liked || self.source_likes.ready().is_some_and(|l| l.contains(&track.id)) || {
            let page = self.details.lock().unwrap().get("playlists/LM").cloned();
            page.is_some_and(|p| match &*p.lock() {
                State::Ready(d) => {
                    let mut ids = self.liked_ids.lock().unwrap();
                    if !std::ptr::eq(ids.0.as_ptr(), Arc::as_ptr(d)) {
                        *ids = (Arc::downgrade(d), d.tracks.iter().map(|t| t.id.clone()).collect());
                    }
                    ids.1.contains(&track.id)
                }
                _ => false,
            })
        }
    }

    /// Loads the liked songs of the given sources (their library page) once, so stars show what is already liked.
    pub fn load_source_likes(&self, ctx: &Context, sources: Vec<String>) {
        self.source_likes.ensure(ctx, move || {
            let mut ids = HashSet::new();
            // An unreachable server must not hide the others' favorites.
            for s in sources {
                ids.extend(backend::get::<Vec<Item>>(&format!("/source/{s}/library/songs")).into_iter().flatten().map(|i| i.id));
            }
            Ok(ids)
        });
    }

    /// Likes or unlikes a song from a list row: the star and Liked songs page change at once; a refusal puts it back.
    pub fn like(self: &Arc<Self>, ctx: &Context, track: Track, on: bool) {
        self.mirror_like(track.clone(), on);
        crate::toast::info(if on { "Added to liked songs" } else { "Removed from liked songs" });
        let (me, ctx) = (self.clone(), ctx.clone());
        let path = format!("/music/like/{}?on={on}", backend::enc(&track.id));
        std::thread::spawn(move || {
            if let Err(e) = backend::post(&path) {
                me.mirror_like(track, !on);
                crate::toast::error(format!("Couldn't update your likes: {e}"));
            }
            ctx.request_repaint();
        });
    }

    /// Records a like, and mirrors a YouTube one into the cached Liked songs page (`LM`) so it shows without a refetch.
    pub fn mirror_like(&self, track: Track, on: bool) {
        self.provider_likes.lock().unwrap().insert(track.id.clone(), on);
        if track.source != "youtube" {
            return;
        }
        for key in ["playlists/LM", "playlists/VLLM"] {
            let page = self.details.lock().unwrap().get(key).cloned();
            if let Some(p) = page {
                if let State::Ready(d) = &mut *p.lock() {
                    let d = Arc::make_mut(d);
                    d.tracks.retain(|t| t.id != track.id);
                    if on {
                        d.tracks.insert(0, track.clone());
                    }
                }
            }
        }
    }

    /// Subscribes to (or leaves) an artist's channel. The button, sidebar and toast update at once; a refusal puts it back.
    pub fn subscribe(self: &Arc<Self>, ctx: &Context, artist_id: &str, channel_id: &str, on: bool) {
        let (me, ctx) = (self.clone(), ctx.clone());
        let path = format!("/music/subscribe/{}?on={on}", backend::enc(channel_id));
        let key = format!("artists/{artist_id}");
        let artist_id = artist_id.to_string();
        let item = self.known_item("artists", &artist_id, "artist");
        let lib_backed = item.saved.is_some();
        let set = move |me: &Data, v: bool| {
            let page = me.details.lock().unwrap().get(&key).cloned();
            if let Some(d) = page {
                if let State::Ready(d) = &mut *d.lock() {
                    Arc::make_mut(d).subscribed = v;
                }
            }
            if lib_backed {
                me.set_item_saved("artists", &artist_id, v);
            } else {
                me.set_saved(3, item.clone(), v);
            }
        };
        set(&me, on);
        crate::toast::info(if on { "Subscribed" } else { "Unsubscribed" });
        std::thread::spawn(move || {
            if let Err(e) = backend::post(&path) {
                set(&me, !on);
                crate::toast::error(format!("Couldn't update the subscription: {e}"));
            }
            ctx.request_repaint();
        });
    }

    /// Runs the blocking sign-in/out on a worker, then drops every cached result so pages refetch.
    pub fn account(self: &Arc<Self>, ctx: &Context, svc: &'static str, sign_in: bool) {
        let (me, ctx) = (self.clone(), ctx.clone());
        *me.busy.lock().unwrap() = (Some(svc), None);
        std::thread::spawn(move || {
            let r = if sign_in { backend::sign_in(svc) } else { backend::sign_out(svc) };
            let err = r.as_ref().err().cloned();
            match r {
                Ok(()) => crate::toast::info(format!("{} {}", if sign_in { "Signed in to" } else { "Signed out of" }, if svc == "youtube" { "YouTube Music" } else { "Spotify" })),
                Err(e) => crate::toast::error(e),
            }
            *me.busy.lock().unwrap() = (None, err);
            me.account_changed.store(true, Ordering::SeqCst);
            me.reset_content();
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod like_tests {
    use super::*;

    #[test]
    fn one_artists_plays_count_across_sources_and_rank_among_the_rest() {
        let play = |at, id: &str, title: &str, artist: &str, source: &str| Play { at, track: Track { id: id.into(), title: title.into(), artists: vec![artist.into()], source: source.into(), duration_sec: Some(1800), ..Default::default() } };
        let log = Log::load(vec![
            play(5, "b", "Paper", "Kiko", "yt"),
            play(4, "x", "Glass", "Aurora", "spotify"),
            play(3, "a", "Glass", "Aurora", "yt"),
            play(2, "c", "Harbour", "Aurora", "yt"),
            play(6, "b", "Paper", "Kiko", "yt"),
        ]);
        let you = log.with_artist("Aurora").unwrap();
        assert_eq!((you.plays, you.secs, you.since, you.place), (3, 5400, 2, 1));
        assert_eq!((you.top.title.as_str(), you.top_plays), ("Glass", 2));
        assert_eq!(log.with_artist("Kiko").unwrap().rank(), "2nd most played");
        assert!(log.with_artist("Nobody").is_none());
    }

    #[test]
    fn like_shows_before_liked_songs_loads() {
        let d = Data::new();
        let t = Track { id: "a".into(), source: "youtube".into(), ..Default::default() };
        assert!(!d.is_liked(&t));
        d.mirror_like(t.clone(), true);
        assert!(d.is_liked(&t));
        d.reset_content();
        assert!(!d.is_liked(&t));
    }
}

#[cfg(test)]
mod page_cache_tests {
    use super::*;

    #[test]
    fn saved_page_reads_back_and_a_corrupt_one_is_dropped() {
        let dir = std::env::temp_dir().join(format!("serafin-pages-{}", std::process::id()));
        let d = Detail { item: Item { r#type: "playlist".into(), id: "LM".into(), ..Default::default() }, tracks: vec![Track { id: "a".into(), liked: true, ..Default::default() }], ..Default::default() };
        save_page(&dir, "playlists/spotify:favorites", &d);
        let back: Detail = read_page(&dir, "playlists/spotify:favorites").unwrap();
        assert_eq!((back.item.id.as_str(), back.tracks[0].id.as_str(), back.tracks[0].liked), ("LM", "a", true));
        std::fs::write(page_path(&dir, "home-0"), "{not json").unwrap();
        assert!(read_page::<Vec<Section>>(&dir, "home-0").is_none());
        assert!(!page_path(&dir, "home-0").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    #[test]
    fn unknown_artist() {
        let it = |ty: &str, sub: Option<&str>| Item { r#type: ty.into(), subtitle: sub.map(Into::into), ..Default::default() };
        assert_eq!(it("song", None).sub(), UNKNOWN_ARTIST);
        assert_eq!(it("album", Some("")).sub(), UNKNOWN_ARTIST);
        assert_eq!(it("album", Some("Me")).sub(), "Me");
        assert_eq!(it("playlist", None).sub(), "");
        assert_eq!(it("artist", None).sub(), "");
        assert!(!real_artist("") && !real_artist(" ") && !real_artist(UNKNOWN_ARTIST) && real_artist("A"));
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn refresh_keeps_the_old_value_until_the_new_one_lands() {
        let (r, ctx) = (Remote::new(), Context::default());
        r.replace(Arc::new(1));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        r.refresh(&ctx, move || rx.recv().map(|_| 2).map_err(|e| e.to_string()));
        assert_eq!(r.ready().as_deref(), Some(&1));
        tx.send(()).unwrap();
        for _ in 0..200 {
            if r.ready().as_deref() == Some(&2) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("new value never arrived");
    }

    #[test]
    fn is_refreshing_tracks_in_flight_refresh() {
        let (r, ctx) = (Remote::new(), Context::default());
        assert!(!r.is_refreshing());
        r.replace(Arc::new(1));
        assert!(!r.is_refreshing());
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        r.refresh(&ctx, move || rx.recv().map(|_| 2).map_err(|e| e.to_string()));
        assert!(r.is_refreshing());
        tx.send(()).unwrap();
        for _ in 0..200 {
            if !r.is_refreshing() && r.ready().as_deref() == Some(&2) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("refresh never finished");
    }

    #[test]
    fn ensure_retries_a_failed_load_after_backoff() {
        let (r, ctx) = (Remote::<i32>::new(), Context::default());
        let settle = |r: &Remote<i32>| {
            for _ in 0..200 {
                if !matches!(*r.lock(), State::Loading) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            false
        };
        r.ensure(&ctx, || Err("offline".into()));
        assert!(settle(&r) && matches!(*r.lock(), State::Failed(_)));
        r.ensure(&ctx, || Ok(1));
        assert!(matches!(*r.lock(), State::Failed(_)), "retried before the backoff");
        r.2.store(1, Ordering::Relaxed);
        r.ensure(&ctx, || Ok(1));
        for _ in 0..200 {
            if r.ready().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(r.ready().as_deref(), Some(&1));
    }
}

#[cfg(test)]
mod shuffle_tests {
    use super::{shuffled_playlist, Item};

    #[test]
    fn only_own_playlists_and_likes_are_shuffled() {
        let p = |id: &str, source: &str| Item { id: id.into(), source: Some(source.into()), ..Default::default() };
        assert!(shuffled_playlist(&p("LM", "yt")));
        assert!(shuffled_playlist(&Item { editable: true, ..p("a", "yt") }));
        assert!(shuffled_playlist(&Item { mine: true, ..p("b", "spotify") }));
        assert!(!shuffled_playlist(&p("someone-elses", "yt")));
        assert!(!shuffled_playlist(&Item { editable: true, unavailable: true, ..p("c", "yt") }));
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    #[test]
    fn stats_scope_by_range_and_source() {
        let day = 86_400_000;
        let now = chrono::Local::now().timestamp_millis();
        let play = |id: &str, src: &str, ago: i64| Play { at: now - ago * day, track: Track { id: id.into(), title: id.into(), artists: vec!["A".into()], duration_sec: Some(60), source: src.into(), ..Default::default() } };
        let log = Log(vec![play("old", "yt", 400), play("a", "yt", 3), play("a", "jf", 2), play("b", "jf", 0)]);
        let all = log.stats(Range::All, None);
        assert_eq!((all.plays, all.songs, all.secs), (4, 3, 240));
        let week = log.stats(Range::Week, None);
        assert_eq!((week.plays, week.sources.len()), (3, 2));
        let jf = log.stats(Range::Week, Some("jf"));
        assert_eq!((jf.plays, jf.sources.len(), jf.days[0].0.as_str()), (2, 2, "Today"));
    }

    #[test]
    fn same_song_on_two_sources_counts_once() {
        let now = chrono::Local::now().timestamp_millis();
        let play = |id: &str, title: &str, artist: &str, src: &str| Play { at: now - 3_600_000, track: Track { id: id.into(), title: title.into(), artists: vec![artist.into()], source: src.into(), ..Default::default() } };
        let log = Log(vec![
            play("yt1", "Dash of Miku (feat. Hatsune Miku)", "ilyeucli", "yt"),
            play("sp1", "Dash of Miku", "Ilyeucli", "spotify"),
            play("jf1", "Dash Of Miku - Remastered 2024", "ilyeucli", "jf"),
            play("yt2", "スープを盗む（うた：琴葉茜）", "電ǂ鯨", "yt"),
            play("yt3", "Dash of Miku 2", "ilyeucli", "yt"),
        ]);
        let st = log.stats(Range::Week, None);
        assert_eq!((st.plays, st.songs, st.artists), (5, 3, 2));
        assert_eq!((st.top_songs[0].1, st.top_artists[0].2), (3, 4));
        assert_eq!(plain("スープを盗む（うた：琴葉茜）"), "スープを盗む うた 琴葉茜");
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn lru_evicts_oldest_and_bumps_on_hit() {
        let mut c = Cache::new(2);
        assert_eq!(c.get_or_insert_with("a".into(), || 1), 1);
        assert_eq!(c.get_or_insert_with("b".into(), || 2), 2);
        // Hit "a" so "b" becomes the least recently used.
        assert_eq!(c.get("a"), Some(&1));
        assert_eq!(c.get_or_insert_with("c".into(), || 3), 3);
        assert_eq!(c.get("a"), Some(&1));
        assert_eq!(c.get("b"), None);
        assert_eq!(c.get("c"), Some(&3));
    }

    #[test]
    fn trim_caches_clears_transient_maps_only() {
        let d = Data::new();
        d.library.replace(Arc::new(vec![]));
        d.details.lock().unwrap().get_or_insert_with("albums/1".into(), || Arc::new(Remote::new()));
        d.searches.lock().unwrap().get_or_insert_with("q".into(), || Arc::new(Remote::new()));
        d.trim_caches();
        assert!(d.details.lock().unwrap().get("albums/1").is_none());
        assert!(d.searches.lock().unwrap().get("q").is_none());
        assert!(d.library.ready().is_some());
    }
}
