//! Remote data the pages show: each `Remote` fetches once on a worker thread, then serves the cached result.

use crate::backend;
use crate::sources::SERAFIN;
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

/// Cheap, for drawing from: whatever is drawn may need the lock itself.
impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        match self {
            State::Idle => State::Idle,
            State::Loading => State::Loading,
            State::Ready(v) => State::Ready(v.clone()),
            State::Failed(e) => State::Failed(e.clone()),
        }
    }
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
        self.ensure_then(ctx, load, |_| {})
    }

    /// [`ensure`](Self::ensure), then `then` on the same thread once a loaded value is on show, with its [`generation`](Self::generation).
    fn ensure_then(&self, ctx: &Context, load: impl FnOnce() -> Result<T, String> + Send + 'static, then: impl FnOnce(u64) + Send + 'static) {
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
            let mut shown = false;
            if gens.load(Ordering::SeqCst) == gen {
                shown = r.is_ok();
                failed.store(if r.is_err() { now_secs() } else { 0 }, Ordering::Relaxed);
                if r.is_err() {
                    ctx.request_repaint_after(Duration::from_secs(RETRY_SECS));
                }
                *g = r.map_or_else(State::Failed, |v| State::Ready(Arc::new(v)));
            }
            drop(g);
            ctx.request_repaint();
            if shown {
                then(gen);
            }
        });
    }

    /// Changes whenever the value is replaced, reloaded or reset.
    pub fn generation(&self) -> u64 {
        self.1.load(Ordering::SeqCst)
    }

    /// Changes the loaded value if it is still that of `generation`; `None` from `f` leaves it.
    fn patch(&self, generation: u64, f: impl FnOnce(&T) -> Option<T>) {
        let mut g = self.lock();
        if let State::Ready(v) = &*g {
            if self.generation() == generation {
                if let Some(v) = f(v) {
                    *g = State::Ready(Arc::new(v));
                }
            }
        }
    }

    /// [`replace`](Self::replace) with a value made from the one on show, under one lock. Returns the new generation.
    fn swap(&self, f: impl FnOnce(Option<&T>) -> T) -> u64 {
        let mut g = self.lock();
        let v = f(match &*g {
            State::Ready(v) => Some(v),
            _ => None,
        });
        self.3.store(false, Ordering::Relaxed);
        *g = State::Ready(Arc::new(v));
        self.1.fetch_add(1, Ordering::SeqCst) + 1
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
    pub artist_ids: Vec<String>,
    /// Songs only: the album they sit on (`None` for singles).
    pub album: Option<String>,
    pub album_id: Option<String>,
    /// Playlist pages only: who made it, and their picture.
    pub author: Option<String>,
    pub author_avatar: Option<String>,
    /// Songs only: marked explicit / a music video rather than the studio track.
    pub explicit: bool,
    pub video: bool,
    /// A podcast show or one of its episodes.
    pub podcast: bool,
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
    /// Albums/releases only: "Album", "Single", "EP", or "Compilation" when known from the source.
    pub release_kind: Option<String>,
}

/// Content filters from the settings page (upstream `HideExplicitKey` / `HideVideoSongsKey`); applied as responses arrive.
pub static HIDE_EXPLICIT: AtomicBool = AtomicBool::new(false);
pub static HIDE_VIDEO: AtomicBool = AtomicBool::new(false);

/// Set for both Auto and Never: a video is traded for its song wherever YouTube Music has one.
static SWAP_VIDEO: AtomicBool = AtomicBool::new(false);

/// The "Video songs" setting: Never is `hide`, Auto is `swap` without it, Always is neither.
pub fn set_video_songs(hide: bool, swap: bool) {
    HIDE_VIDEO.store(hide, Ordering::Relaxed);
    SWAP_VIDEO.store(hide || swap, Ordering::Relaxed);
}

fn on_youtube(source: &str) -> bool {
    matches!(source, "yt" | "youtube")
}

/// Blocking: the song version of each `(id, title, artist)` video.
fn song_versions(videos: &[(&str, &str, String)]) -> Vec<Option<Track>> {
    if videos.is_empty() || !SWAP_VIDEO.load(Ordering::Relaxed) {
        return vec![];
    }
    let body: Vec<_> = videos.iter().map(|(id, title, artist)| serde_json::json!({ "id": id, "title": title, "artist": artist })).collect();
    backend::post_json("/youtube/songs", &body).unwrap_or_else(|e: String| {
        eprintln!("video songs: {e}");
        vec![]
    })
}

/// Blocking: trades each video for its song, where there is one.
pub fn swap_videos(tracks: &mut [Track]) {
    let mut videos: Vec<&mut Track> = tracks.iter_mut().filter(|t| t.video && on_youtube(&t.source)).collect();
    let found = song_versions(&videos.iter().map(|t| (t.id.as_str(), t.title.as_str(), t.artists.join(", "))).collect::<Vec<_>>());
    for (t, song) in videos.iter_mut().zip(found) {
        if let Some(song) = song {
            **t = Track { source: std::mem::take(&mut t.source), added_by: std::mem::take(&mut t.added_by), ..song };
        }
    }
}

/// [`swap_videos`] for a queue, where a video and its song must not both play.
pub fn swap_queue(tracks: &mut Vec<Track>) {
    swap_videos(tracks);
    let mut seen = HashSet::new();
    tracks.retain(|t| seen.insert(t.id.clone()));
}

/// Blocking: the same for the song rows of a page's shelves. A shelf of nothing but videos is there for the videos.
fn swap_shelf_videos(sections: &mut [Section]) {
    for s in sections.iter_mut().filter(|s| s.items.iter().any(|i| !i.video)) {
        let mut videos: Vec<&mut Item> = s.items.iter_mut().filter(|i| i.video && i.r#type == "song" && i.source.as_deref().is_none_or(on_youtube)).collect();
        let found = song_versions(&videos.iter().map(|i| (i.id.as_str(), i.title.as_str(), i.subtitle.clone().unwrap_or_default())).collect::<Vec<_>>());
        for (i, song) in videos.iter_mut().zip(found) {
            if let Some(song) = song {
                **i = Item { source: i.source.take(), ..song.item() };
            }
        }
    }
}

pub(crate) fn hidden(explicit: bool, video: bool) -> bool {
    explicit && HIDE_EXPLICIT.load(Ordering::Relaxed) || video && HIDE_VIDEO.load(Ordering::Relaxed)
}

/// Home shelves the user hid, as `HOME_*` bits; applied to the feed as it arrives (shelf titles are all the daemon gives).
pub static HOME_HIDE: AtomicU8 = AtomicU8::new(0);
pub const HOME_SHELVES: [(u8, &[&str]); 4] = [(1, &["listen again", "recent"]), (2, &["mood", "genre"]), (4, &["quick picks", "top picks"]), (8, &["short"])];
pub const HOME_NO_PODCASTS: u8 = 16;

/// The "Hide podcasts" setting (saved as `music_only`, its old name).
pub(crate) fn hide_podcasts() -> bool {
    HOME_HIDE.load(Ordering::Relaxed) & HOME_NO_PODCASTS != 0
}

/// A podcast show or one of its episodes.
fn is_podcast(i: &Item) -> bool {
    i.podcast || i.r#type == "podcast"
}

pub fn clean_home(v: &mut Vec<Section>) {
    let m = HOME_HIDE.load(Ordering::Relaxed);
    v.retain(|s| {
        let t = s.title.to_lowercase();
        !HOME_SHELVES.iter().any(|(bit, words)| m & bit != 0 && words.iter().any(|w| t.contains(w))) && (m & HOME_NO_PODCASTS == 0 || !["podcast", "episode"].iter().any(|w| t.contains(w)))
    });
    if m & HOME_NO_PODCASTS != 0 {
        v.iter_mut().for_each(|s| s.items.retain(|i| !is_podcast(i)));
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
            artist_ids: self.artist_ids.clone(),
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
    /// The party member who queued it; empty outside a party.
    pub added_by: String,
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
    /// One per artist, in the same order ("" for one without a page).
    pub artist_ids: Vec<String>,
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

/// A credited artist: name and the id of their page, if known.
pub type Credit = (String, Option<String>);

/// Pairs each name with its `artist_ids` entry ("" for no page). `first` is the song's `artist_id`, all an older saved song has.
pub fn credits<'a>(names: impl Iterator<Item = &'a str>, ids: &[String], first: Option<&str>) -> Vec<Credit> {
    let names: Vec<&str> = names.collect();
    let paired = ids.len() == names.len();
    names.iter().enumerate().filter(|(_, n)| !n.is_empty()).map(|(i, n)| {
        let id = paired.then(|| ids[i].as_str()).filter(|id| !id.is_empty()).or(first.filter(|_| i == 0));
        (n.to_string(), id.map(String::from))
    }).collect()
}

pub fn credit_line(all: &[Credit]) -> String {
    all.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", ")
}

/// The page a queue was started from. Two are the same page whatever it is titled.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Origin {
    /// A detail endpoint ("albums", "playlists", "spotify", "artists") or a page of the app (see `App::open_origin`).
    pub kind: String,
    pub id: String,
    pub title: String,
}

impl Origin {
    pub fn new(kind: &str, id: impl Into<String>, title: impl Into<String>) -> Self {
        Origin { kind: kind.into(), id: id.into(), title: title.into() }
    }

    /// Whether there is a page to go to.
    pub fn opens(&self) -> bool {
        !matches!(self.kind.as_str(), "search" | "shuffle")
    }
}

impl PartialEq for Origin {
    fn eq(&self, o: &Self) -> bool {
        (&self.kind, &self.id) == (&o.kind, &o.id)
    }
}

impl Track {
    pub fn credits(&self) -> Vec<Credit> {
        credits(self.artists.iter().map(String::as_str), &self.artist_ids, self.artist_id.as_deref())
    }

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
            artist_ids: self.artist_ids.clone(),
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

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub handle: Option<String>,
    pub avatar: Option<String>,
    pub selected: bool,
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
        "/youtube/match?id={}&title={}&artist={}&duration={}&album={}&no={}",
        backend::enc(&t.id),
        backend::enc(&t.title),
        backend::enc(&t.artists.join(", ")),
        t.duration_sec.map_or(String::new(), |d| d.to_string()),
        backend::enc(t.album.as_deref().unwrap_or("")),
        t.track_no.filter(|_| t.disc.unwrap_or(1) == 1).map_or(String::new(), |n| n.to_string()),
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
}

impl SpotifyMatcher {
    fn start() -> Arc<Self> {
        let this = Arc::new(Self { windows: Default::default(), wake: Condvar::new() });
        for _ in 0..2 {
            let this = this.clone();
            std::thread::spawn(move || this.work());
        }
        this
    }

    fn request(&self, ctx: &Context, id: &str, detail: &Arc<Remote<Detail>>, rows: Vec<usize>) {
        let mut desired = BTreeSet::new();
        if let State::Ready(d) = &mut *detail.lock() {
            let mut fresh = vec![];
            for i in rows {
                let Some(t) = d.tracks.get(i) else { continue };
                // Direct playback needs no match; the import page (bare ids) still does.
                if t.source != "spotify" || t.unavailable || t.matched || (crate::spotify::direct() && t.id.starts_with("spotify:")) {
                    continue;
                }
                if !t.resolving {
                    fresh.push(i);
                }
                desired.insert(i);
            }
            // The page holds the list too, so changing it copies all of it: only when a row is new, as this runs every frame.
            if !fresh.is_empty() {
                let d = Arc::make_mut(d);
                fresh.into_iter().for_each(|i| d.tracks[i].resolving = true);
                ctx.request_repaint();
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

/// A radio is shown as a playlist page under an id no service has.
pub fn is_radio(id: &str) -> bool {
    id.starts_with("radio:")
}

/// What a radio page was started from.
#[derive(Clone)]
pub struct RadioSeed {
    /// song | album | artist | playlist
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub thumbnail: Option<String>,
    /// Song radios only: the song itself, listed first.
    pub track: Option<Track>,
}

/// The daemon's radio route. A Spotify song is asked for by its own id, not its YouTube match's.
pub(crate) fn radio_path(kind: &str, id: &str, title: &str, artist: &str) -> String {
    format!("/music/radio/{}?kind={kind}&title={}&artist={}", backend::enc(id), backend::enc(title), backend::enc(artist))
}

pub(crate) fn seed_id(source: &str, id: &str, vid: &str) -> String {
    match source {
        "spotify" if !id.is_empty() && !id.starts_with("spotify:") => format!("spotify:{id}"),
        "spotify" => id.to_string(),
        _ => vid.to_string(),
    }
}

/// A refreshed radio: songs of `new` and then `more` that weren't in `old`, topped up to 25 with the rest of `new`.
fn freshen(old: &[Track], new: Vec<Track>, more: Vec<Vec<Track>>) -> Vec<Track> {
    let mut seen: HashSet<String> = old.iter().map(|t| t.id.clone()).collect();
    let (known, mut out): (Vec<Track>, Vec<Track>) = new.into_iter().partition(|t| !seen.insert(t.id.clone()));
    let mut more: Vec<_> = more.into_iter().map(|v| v.into_iter()).collect();
    loop {
        let row: Vec<Track> = more.iter_mut().filter_map(|v| v.next()).collect();
        if row.is_empty() {
            break;
        }
        out.extend(row.into_iter().filter(|t| seen.insert(t.id.clone())));
    }
    out.truncate(49);
    let room = 25usize.saturating_sub(out.len());
    out.extend(known.into_iter().take(room));
    out
}

/// Blocking: the radios of three random songs of `old`.
fn nearby(old: &[Track]) -> Vec<Vec<Track>> {
    let mut picks: Vec<&Track> = old.iter().collect();
    for i in 0..picks.len().min(3) {
        let j = i + getrandom::u64().unwrap_or(0) as usize % (picks.len() - i);
        picks.swap(i, j);
    }
    std::thread::scope(|s| {
        let hs: Vec<_> = picks.iter().take(3).map(|t| s.spawn(|| backend::get(&radio_path("song", &seed_id(&t.source, &t.id, &t.id), &t.title, &t.artists.join(", "))))).collect();
        hs.into_iter().filter_map(|h| h.join().ok()?.ok()).collect()
    })
}

/// Blocking: a fresh radio for `seed` as the page `page`, still without a cover. `old` is the list it replaces, if any.
fn load_radio(seed: Option<RadioSeed>, page: &str, old: &[Track]) -> Result<Detail, String> {
    let seed = seed.ok_or("This radio is gone. Start it again.")?;
    let title = if seed.kind == "song" { seed.title.as_str() } else { "" };
    let mut tracks: Vec<Track> = backend::get(&radio_path(seed.kind, &seed.id, title, &seed.artist))?;
    // Services answer the same song with nearly the same list every time.
    if tracks.iter().filter(|t| old.iter().any(|o| o.id == t.id)).count() * 2 > tracks.len() {
        tracks = freshen(old, tracks, nearby(old));
    }
    swap_queue(&mut tracks);
    tracks.retain(|t| !hidden(t.explicit, t.video));
    if tracks.is_empty() {
        return Err("No radio for this".into());
    }
    // Asked for by name, so it stays even where songs like it are hidden.
    if let Some(first) = &seed.track {
        let key = song_key(first);
        tracks.retain(|t| t.id != first.id && song_key(t) != key);
        tracks.insert(0, first.clone());
    }
    let item = Item { r#type: "playlist".into(), id: page.into(), title: format!("{} Radio", seed.title), author: Some("Serafin".into()), author_avatar: Some(icon!("serafin").into()), ..Default::default() };
    Ok(Detail { item, tracks, ..Default::default() })
}

/// Blocking: the picture files at `urls`, all at once.
fn pictures(urls: &[String]) -> Vec<Option<Vec<u8>>> {
    std::thread::scope(|s| {
        let hs: Vec<_> = urls.iter().map(|u| s.spawn(move || match u.strip_prefix("file://") {
            Some(p) => std::fs::read(p).ok(),
            None => crate::covers::fetch(u).ok(),
        })).collect();
        hs.into_iter().map(|h| h.join().ok().flatten()).collect()
    })
}

/// Blocking: gives Wrapped's playlists covers made of their own songs', each led by one that no cover before it has.
fn wrapped_covers(lists: &mut [Item]) {
    let mut led: Vec<String> = vec![];
    for i in lists {
        let Some(need) = crate::wrapped_cover::needs(&i.id) else { continue };
        let Ok(d) = backend::get::<Detail>(&format!("/music/playlist/{}", backend::enc(&i.id))) else { continue };
        let mut urls: Vec<String> = vec![];
        for u in d.tracks.iter().filter_map(|t| t.thumbnail.as_deref()) {
            let u = crate::gfx::sized_url(u, 544);
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
        if need < 4 {
            // Stable: the rest keep their order behind the new ones.
            urls.sort_by_key(|u| led.contains(u));
        }
        urls.truncate(need);
        if need < 4 {
            led.extend(urls.iter().cloned());
        }
        i.thumbnail = crate::wrapped_cover::url(&i.id, &urls, pictures);
    }
}

/// Blocking: draws and stores a cover from the first three different pictures, the seed's ahead of the songs'. With no songs yet it
/// is the first cover: the seed's picture in front of sleeves that are still loading.
fn radio_cover_url(seed: Option<&str>, tracks: &[Track], page: &str) -> Option<String> {
    let mut urls: Vec<String> = vec![];
    for u in seed.into_iter().chain(tracks.iter().filter_map(|t| t.thumbnail.as_deref())) {
        let u = crate::gfx::sized_url(u, 544);
        if !urls.contains(&u) {
            urls.push(u);
        }
        if urls.len() == 3 {
            break;
        }
    }
    let covers: Vec<Vec<u8>> = pictures(&urls).into_iter().flatten().collect();
    if tracks.is_empty() && covers.is_empty() {
        return None;
    }
    crate::radio_cover::draw(&covers, page, tracks.is_empty()).and_then(|art| crate::radio_cover::store(&art)).ok()
}

fn with_cover(d: &Detail, url: String) -> Detail {
    Detail { item: Item { thumbnail: Some(url), ..d.item.clone() }, ..d.clone() }
}

/// What radio pages' covers are up to, shared with the threads that draw them.
#[derive(Default)]
struct RadioCovers {
    /// First covers by page id: on show until the whole one is drawn.
    first: Mutex<HashMap<String, String>>,
    /// Pages whose whole cover is being drawn, with the token of the newest drawing.
    drawing: Mutex<HashMap<String, u64>>,
}

impl RadioCovers {
    fn first(&self, id: &str) -> Option<String> {
        self.first.lock().unwrap().get(id).cloned()
    }

    /// Blocking: draws the whole cover for the list of `generation` on `page` and swaps it in, unless another list has come since.
    fn finish(&self, ctx: &Context, page: &Remote<Detail>, generation: u64, token: u64, id: &str, seed: Option<&str>) {
        // The first cover may have come while the songs were on their way to the page.
        if let Some(u) = self.first(id) {
            page.patch(generation, |d| d.item.thumbnail.is_none().then(|| with_cover(d, u)));
            ctx.request_repaint();
        }
        if let Some(d) = page.ready() {
            let drawn = radio_cover_url(seed, &d.tracks, id);
            page.patch(generation, |d| drawn.or_else(|| seed.filter(|_| d.item.thumbnail.is_none()).map(Into::into)).map(|u| with_cover(d, u)));
        }
        let mut drawing = self.drawing.lock().unwrap();
        if drawing.get(id) == Some(&token) {
            drawing.remove(id);
        }
        ctx.request_repaint();
    }
}

fn drawing_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A playlist whose service would not take its radio cover shows the one kept here.
fn keep_cover(i: &mut Item) {
    if i.r#type == "playlist" {
        if let Some(u) = crate::radio_cover::kept(&i.id) {
            i.thumbnail = Some(u);
        }
    }
}

impl Detail {
    /// The playlist's description on one line.
    pub fn about(&self) -> Option<String> {
        Some(self.description.as_deref()?.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty())
    }
}

/// The fewest moves that bring the songs `from` into the order `to`: each in front of the one it now precedes, last one first.
pub fn moves(from: &[Track], to: &[Track]) -> Vec<(String, Option<String>)> {
    let mut at: HashMap<&str, std::collections::VecDeque<usize>> = HashMap::new();
    from.iter().enumerate().for_each(|(i, t)| at.entry(&t.id).or_default().push_back(i));
    let was: Vec<Option<usize>> = to.iter().map(|t| at.get_mut(t.id.as_str()).and_then(|q| q.pop_front())).collect();
    // The longest run still in its old order stays put: `ends[n]` ends the best run of n + 1, `before` links each back.
    let (mut ends, mut before): (Vec<usize>, Vec<Option<usize>>) = (vec![], vec![None; to.len()]);
    for (i, w) in was.iter().enumerate().filter(|(_, w)| w.is_some()) {
        let n = ends.partition_point(|&e| was[e] < *w);
        before[i] = n.checked_sub(1).map(|n| ends[n]);
        if n == ends.len() { ends.push(i) } else { ends[n] = i }
    }
    let mut stays = HashSet::new();
    let mut next = ends.last().copied();
    while let Some(i) = next {
        stays.insert(i);
        next = before[i];
    }
    (0..to.len()).rev().filter(|i| was[*i].is_some() && !stays.contains(i)).map(|i| (to[i].id.clone(), to.get(i + 1).map(|t| t.id.clone()))).collect()
}

/// "Al · 12 songs" with `by` more of them; `None` when it gives no number.
fn recount(sub: &str, by: i64) -> Option<String> {
    let mut words: Vec<String> = sub.split(' ').map(Into::into).collect();
    let at = (1..words.len()).find(|&i| (words[i].starts_with("song") || words[i].starts_with("track")) && words[i - 1].replace(',', "").parse::<i64>().is_ok())?;
    let n = (words[at - 1].replace(',', "").parse::<i64>().ok()? + by).max(0);
    let noun = if words[at].starts_with("song") { "song" } else { "track" };
    words[at - 1] = n.to_string();
    words[at] = format!("{noun}{}", if n == 1 { "" } else { "s" });
    Some(words.join(" "))
}

/// Blocking: a new playlist on `source`; returns its id and how many songs it took.
fn create_on(source: &str, title: &str, description: Option<&str>, tracks: &[Track]) -> Result<(String, usize), String> {
    let mut body = serde_json::json!({ "source": source, "title": title, "description": description });
    if source == SERAFIN {
        body["tracks"] = serde_json::to_value(tracks).map_err(|e| e.to_string())?;
    } else {
        body["trackIds"] = tracks.iter().map(|t| t.id.as_str()).collect();
    }
    let made: serde_json::Value = backend::post_json("/music/playlist", &body)?;
    Ok((made["id"].as_str().ok_or("it has no id")?.into(), made["added"].as_u64().unwrap_or_default() as usize))
}

fn new_item(source: &str, id: String, title: String, thumbnail: Option<String>) -> Item {
    Item { r#type: "playlist".into(), id, title, thumbnail, source: Some(source.into()), editable: true, mine: true, ..Default::default() }
}

/// Notes a like for undo.
pub fn note_like(track: &Track, on: bool) {
    let what = format!("{} {}", if on { "Liked" } else { "Unliked" }, track.title);
    let track = track.clone();
    crate::undo::did(what, move |app, ctx, again| {
        app.data.clone().like(ctx, track.clone(), on == again);
        true
    });
}

/// Whether Serafin keeps the playlist `id` itself.
pub fn is_own(id: &str) -> bool {
    id.strip_prefix(SERAFIN).is_some_and(|r| r.starts_with(':'))
}

/// Blocking: puts a playlist's songs in order.
fn send_order(id: &str, moves: &[(String, Option<String>)]) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    let (songs, before): (Vec<&str>, Vec<&str>) = moves.iter().map(|(s, b)| (s.as_str(), b.as_deref().unwrap_or(""))).unzip();
    backend::send_json_ok("POST", &format!("/music/playlist/{}/order", backend::enc(id)), &serde_json::json!({ "trackIds": songs, "before": before }))
}

/// How long a playlist write is trusted over what the service answers: YouTube's library and playlist pages lag behind it.
const LAG: Duration = Duration::from_secs(120);

/// One playlist's recent writes, laid over everything fetched about it until the service has caught up.
#[derive(Default)]
struct Written {
    at: Option<Instant>,
    /// Made here: its library entry, which the service may not list (or have a page for) yet.
    created: Option<Item>,
    deleted: bool,
    title: Option<String>,
    about: Option<String>,
    /// The songs' ids as they were put in order.
    order: Vec<String>,
    added: Vec<Track>,
    /// `added` goes to the top of the list rather than the end.
    top: bool,
    removed: HashSet<String>,
}

type Writes = Arc<Mutex<HashMap<String, Written>>>;

impl Written {
    fn fresh(&self) -> bool {
        self.at.is_some_and(|t| t.elapsed() < LAG)
    }

    fn add(&mut self, tracks: &[Track], top: bool) {
        self.added.retain(|a| !tracks.iter().any(|t| t.id == a.id));
        self.added.extend_from_slice(tracks);
        for t in tracks {
            self.removed.remove(&t.id);
        }
        self.top = top;
    }

    fn remove(&mut self, tracks: &[Track]) {
        self.added.retain(|a| !tracks.iter().any(|t| t.id == a.id));
        self.removed.extend(tracks.iter().map(|t| t.id.clone()));
    }

    /// Changes nothing on a page that already shows the writes.
    fn page(&self, d: &mut Detail) {
        if let Some(c) = &self.created {
            d.item.editable |= c.editable;
            if d.item.title.is_empty() {
                d.item.title = c.title.clone();
            }
            d.item.thumbnail = d.item.thumbnail.take().or_else(|| c.thumbnail.clone());
        }
        if let Some(t) = &self.title {
            d.item.title = t.clone();
        }
        d.tracks.retain(|t| !self.removed.contains(&t.id));
        let missing: Vec<Track> = self.added.iter().filter(|a| !d.tracks.iter().any(|t| t.id == a.id)).cloned().collect();
        let at = if self.top { 0 } else { d.tracks.len() };
        d.tracks.splice(at..at, missing);
        if let Some(a) = &self.about {
            d.description = Some(a.clone()).filter(|a| !a.is_empty());
        }
        if !self.order.is_empty() {
            let at: HashMap<&str, usize> = self.order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
            let new = if self.top { -1 } else { i64::MAX };
            d.tracks.sort_by_key(|t| at.get(t.id.as_str()).map_or(new, |&i| i as i64));
        }
    }
}

/// A fetched page of playlist `id` with its recent writes on it; a playlist made here has one before the service does.
fn settle_page(writes: &Writes, id: &str, got: Result<Detail, String>) -> Result<Detail, String> {
    // Serafin's own never lag, and another device may have changed them since. That one's files can't be played here.
    if is_own(id) || id.starts_with("wrapped:") {
        return got.map(|mut d| {
            d.tracks.iter_mut().filter(|t| t.source == crate::local::SOURCE).for_each(|t| t.unavailable = !std::path::Path::new(&t.id).is_file());
            d
        });
    }
    let writes = writes.lock().unwrap();
    let Some(w) = writes.get(id).filter(|w| w.fresh()) else { return got };
    let mut d = got.or_else(|e| w.created.clone().map(|item| Detail { item, ..Default::default() }).ok_or(e))?;
    w.page(&mut d);
    Ok(d)
}

/// The same for the library list: what was made stays listed, what was deleted stays gone.
fn settle_library(writes: &Writes, v: &mut Vec<(usize, Item)>) {
    for (id, w) in writes.lock().unwrap().iter().filter(|(_, w)| w.fresh()) {
        if w.deleted {
            v.retain(|(k, i)| !(*k == 1 && i.id == *id));
            continue;
        }
        if let Some(c) = w.created.as_ref().filter(|_| !v.iter().any(|(k, i)| *k == 1 && i.id == *id)) {
            v.insert(0, (1, c.clone()));
        }
        if let (Some(t), Some((_, i))) = (&w.title, v.iter_mut().find(|(k, i)| *k == 1 && i.id == *id)) {
            i.title = t.clone();
        }
    }
}

/// How many suggested songs a playlist shows at once.
pub const SUGGESTED: usize = 10;

/// The songs of `pool` that may be suggested for a playlist holding `have`: none of those, by id or by name, none twice,
/// and none the content settings hide.
pub fn fit(pool: &[Track], have: &[Track]) -> Vec<Track> {
    let mut ids: HashSet<String> = have.iter().map(|t| t.id.clone()).collect();
    let mut names: HashSet<String> = have.iter().map(song_key).collect();
    pool.iter().filter(|t| !t.unavailable && !hidden(t.explicit, t.video) && ids.insert(t.id.clone()) && names.insert(song_key(t))).cloned().collect()
}

/// Blocking: candidates from the radios of a few of `songs`, taking turns. With `shown` to get away from, finding none is an error.
fn load_suggestions(songs: &[Track], shown: &[Track]) -> Result<Vec<Track>, String> {
    let radios = nearby(songs);
    if radios.is_empty() {
        return Err("Couldn't get suggestions".into());
    }
    let mut radios: Vec<_> = radios.into_iter().map(Vec::into_iter).collect();
    let mut pool = vec![];
    loop {
        let row: Vec<Track> = radios.iter_mut().filter_map(Iterator::next).collect();
        if row.is_empty() {
            break;
        }
        pool.extend(row);
    }
    pool.retain(|t| !shown.iter().any(|s| s.id == t.id));
    let pool = fit(&pool, songs);
    if pool.is_empty() && !shown.is_empty() {
        return Err("No other suggestions".into());
    }
    Ok(pool)
}

fn fetch_library(writes: &Writes) -> Result<Vec<(usize, Item)>, String> {
    let parts: Vec<Result<Vec<Item>, String>> = std::thread::scope(|s| {
        let hs = ["playlists", "albums", "artists"].map(|kind| s.spawn(move || backend::get(&format!("/mix/library/{kind}"))));
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("library fetch panicked".into()))).collect()
    });
    let mut all = vec![];
    for (n, items) in (1..).zip(parts) {
        all.extend(items?.into_iter().map(|mut i| {
            keep_cover(&mut i);
            (n, i)
        }));
    }
    settle_library(writes, &mut all);
    Ok(all)
}

/// YouTube Music's liked songs. Its "library songs" also hold whatever saved albums brought along.
const YT_LIKED: &str = "LM";

#[derive(Deserialize, Default)]
#[serde(default)]
struct Likes {
    liked: HashSet<String>,
    /// Still liked on a read-only account, but not shown as that.
    hidden: HashSet<String>,
}

/// A like changed what [`Data::likes_changed`] loads.
pub static LIKES_STALE: AtomicBool = AtomicBool::new(false);

/// Blocking: likes or unlikes a song, on its account or in Serafin.
pub fn send_like(track: &Track, on: bool) -> Result<(), String> {
    let said: serde_json::Value = backend::post_json(&format!("/music/like/{}?on={on}", backend::enc(&track.id)), track)?;
    if let Some(account) = said["stillOn"].as_str() {
        crate::toast::info(format!("Removed in Serafin. Still liked on {account}"));
    }
    LIKES_STALE.store(true, Ordering::SeqCst);
    Ok(())
}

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
        // Your own lists stay as saved: removing and reordering name the songs by these ids.
        if !(self.item.editable || self.item.mine || self.item.id == YT_LIKED) {
            swap_videos(&mut self.tracks);
            swap_shelf_videos(&mut self.sections);
        }
        self.tracks.retain(|t| !hidden(t.explicit, t.video));
        clean_sections(&mut self.sections);
        keep_cover(&mut self.item);
        self
    }

    pub fn songs(&self) -> Vec<Track> {
        if !self.tracks.is_empty() {
            return self.tracks.clone();
        }
        let mut seen = HashSet::new();
        self.sections.iter().flat_map(|s| &s.items).filter(|i| i.r#type == "song" && seen.insert(i.id.as_str())).map(|i| i.track()).collect()
    }
}

/// One counted play, as the daemon logged it.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Play {
    /// Epoch milliseconds.
    pub at: i64,
    pub track: Track,
    /// Heard in a listening party.
    pub party: bool,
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

fn plain(s: &str) -> String {
    serafin_engine::wrapped::plain(s)
}

/// The same song from any source, see [`serafin_engine::wrapped::song_key`].
pub fn song_key(t: &Track) -> String {
    serafin_engine::wrapped::song_key(&t.id, &t.title, t.artists.first().map(String::as_str))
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

pub(crate) fn day_label(at: i64, now: chrono::DateTime<chrono::Local>) -> String {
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

    pub fn peek(&self, key: &str) -> Option<&V> {
        self.map.get(key).map(|(_, v)| v)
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
    /// The YouTube account's channels.
    pub channels: Remote<Vec<Channel>>,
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
    /// What was just done to playlists, by id.
    writes: Writes,
    /// Candidates for each playlist page's suggested songs, by playlist id.
    picks: Mutex<HashMap<String, Arc<Remote<Vec<Track>>>>>,
    /// A playlist just made from the library's button, for the app to open.
    pub open_new: Mutex<Option<String>>,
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
    /// What Serafin itself says about likes (`GET /likes`).
    likes: Remote<Likes>,
    /// Ids on the loaded Liked songs page (`playlists/LM`), rebuilt when it reloads; the weak pointer pins its address.
    liked_ids: Mutex<(std::sync::Weak<Detail>, HashSet<String>)>,
    /// Set while a sign-in/out is in flight (the login window blocks), with the last error.
    pub busy: Arc<Mutex<(Option<&'static str>, Option<String>)>>,
    /// What each radio page of this run was started from, by page id.
    radios: Mutex<HashMap<String, RadioSeed>>,
    /// Radio pages with a refresh in flight.
    refreshing_radios: Mutex<HashSet<String>>,
    radio_covers: Arc<RadioCovers>,
    /// The radio page being saved.
    saving_radio: Mutex<Option<String>>,
    /// Wrapped's playlists on their way into the library.
    claiming: Mutex<HashSet<String>>,
    /// What came into the library since the app last looked, oldest first.
    pub(crate) added: Mutex<Vec<String>>,
    /// A radio that was just saved: its page id and the new playlist's, for the app to move over to.
    pub saved_radio: Mutex<Option<(String, String)>>,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Data {
    pub fn new() -> Self {
        Data {
            status: Remote::new(),
            channels: Remote::new(),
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
            writes: Default::default(),
            picks: Default::default(),
            open_new: Default::default(),
            matcher: SpotifyMatcher::start(),
            exporting: Default::default(),
            account_changed: Default::default(),
            song_infos: Mutex::new(Cache::new(48)),
            provider_likes: Default::default(),
            source_likes: Remote::new(),
            likes: Remote::new(),
            liked_ids: Default::default(),
            busy: Default::default(),
            radios: Default::default(),
            refreshing_radios: Default::default(),
            radio_covers: Default::default(),
            saving_radio: Default::default(),
            claiming: Default::default(),
            added: Default::default(),
            saved_radio: Default::default(),
        }
    }

    /// Returns an already-tracked detail handle without starting a fetch or perturbing LRU order.
    pub fn peek_detail(&self, kind: &'static str, id: &str) -> Option<Arc<Remote<Detail>>> {
        let key = format!("{kind}/{id}");
        self.details.lock().unwrap().peek(&key).cloned()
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
        } else if is_radio(id) {
            // Never cached on disk or refreshed by itself: the list must not change behind the user's back.
            // ponytail: an evicted page (48 others since) loads a new list; pin radios in the cache if that is noticed.
            if matches!(*r.lock(), State::Idle | State::Failed(_)) {
                let (seed, id) = (self.radios.lock().unwrap().get(id).cloned(), id.to_string());
                let picture = seed.as_ref().and_then(|s| s.thumbnail.clone());
                let (covers, token, page, repaint) = (self.radio_covers.clone(), drawing_token(), r.clone(), ctx.clone());
                let (before, at) = (covers.clone(), id.clone());
                let load = move || {
                    let mut d = load_radio(seed, &at, &[])?;
                    d.item.thumbnail = before.first(&at);
                    before.drawing.lock().unwrap().insert(at, token);
                    Ok(d)
                };
                r.ensure_then(ctx, load, move |generation| covers.finish(&repaint, &page, generation, token, &id, picture.as_deref()));
            }
        } else if kind == "playlists" {
            let (writes, id) = (self.writes.clone(), id.to_string());
            r.ensure_cached(ctx, &key, saved(key.clone(), move || settle_page(&writes, &id, backend::get::<Detail>(&format!("/music/playlist/{id}")).map(Detail::clean))));
        } else {
            let path = format!("/music/{}/{id}", kind.trim_end_matches('s'));
            r.ensure_cached(ctx, &key, saved(key.clone(), move || backend::get::<Detail>(&path).map(Detail::clean)));
        }
        r
    }

    /// Starts loading a new radio for `seed`, dropping an earlier one of the same thing; returns its page id (kind `playlists`).
    pub fn start_radio(&self, ctx: &Context, seed: RadioSeed) -> String {
        let page = format!("radio:{}:{}", seed.kind, seed.id);
        let picture = seed.thumbnail.clone();
        self.radios.lock().unwrap().insert(page.clone(), seed);
        self.radio_covers.first.lock().unwrap().remove(&page);
        self.details.lock().unwrap().remove(&format!("playlists/{page}"));
        let shown = self.detail(ctx, "playlists", &page);
        if let Some(picture) = picture {
            let (covers, ctx, id) = (self.radio_covers.clone(), ctx.clone(), page.clone());
            std::thread::spawn(move || {
                if let Some(url) = radio_cover_url(Some(&picture), &[], &id) {
                    covers.first.lock().unwrap().insert(id, url.clone());
                    shown.patch(shown.generation(), |d| d.item.thumbnail.is_none().then(|| with_cover(d, url)));
                    ctx.request_repaint();
                }
            });
        }
        page
    }

    /// The first cover of a radio page, for before its songs are in.
    pub fn radio_cover(&self, id: &str) -> Option<String> {
        self.radio_covers.first(id)
    }

    pub fn refreshing_radio(&self, id: &str) -> bool {
        self.refreshing_radios.lock().unwrap().contains(id)
    }

    pub fn saving_radio(&self, id: &str) -> bool {
        self.saving_radio.lock().unwrap().as_deref() == Some(id)
    }

    /// Loads the radio again and swaps the page in place; the old list stays meanwhile.
    pub fn refresh_radio(self: &Arc<Self>, ctx: &Context, id: &str) {
        let page = self.details.lock().unwrap().get(&format!("playlists/{id}")).cloned();
        let Some((page, old)) = page.and_then(|p| p.ready().map(|d| (p, d))) else { return };
        if !self.refreshing_radios.lock().unwrap().insert(id.to_string()) {
            return;
        }
        let seed = self.radios.lock().unwrap().get(id).cloned();
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let picture = seed.as_ref().and_then(|s| s.thumbnail.clone());
            let loaded = load_radio(seed, &id, &old.tracks).map(|mut d| {
                let token = drawing_token();
                me.radio_covers.drawing.lock().unwrap().insert(id.clone(), token);
                // The new songs go up at once under the cover on show.
                let generation = page.swap(|shown| {
                    d.item.thumbnail = shown.and_then(|s| s.item.thumbnail.clone()).or_else(|| me.radio_cover(&id));
                    d
                });
                (generation, token)
            });
            me.refreshing_radios.lock().unwrap().remove(&id);
            ctx.request_repaint();
            match loaded {
                Ok((generation, token)) => me.radio_covers.finish(&ctx, &page, generation, token, &id, picture.as_deref()),
                Err(e) => crate::toast::error(format!("Couldn't refresh the radio: {e}")),
            }
        });
    }

    /// Saves the radio page `id` as a playlist, kept by Serafin.
    pub fn save_radio(self: &Arc<Self>, ctx: &Context, id: &str) {
        let remote = self.details.lock().unwrap().get(&format!("playlists/{id}")).cloned();
        let Some((remote, page)) = remote.and_then(|r| r.ready().map(|d| (r, d))) else { return };
        let generation = remote.generation();
        {
            let mut saving = self.saving_radio.lock().unwrap();
            if saving.is_some() {
                return crate::toast::info("A radio is already being saved");
            }
            *saving = Some(id.to_string());
        }
        let seed = self.radios.lock().unwrap().get(id).map_or_else(|| page.item.title.clone(), |s| s.title.clone());
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let (title, tracks) = (page.item.title.clone(), page.tracks.clone());
            let description = format!("Radio from {seed}, made with Serafin");
            let new = match create_on(SERAFIN, &title, Some(&description), &tracks) {
                Ok((id, _)) => id,
                Err(e) => {
                    crate::toast::error(format!("Couldn't save the radio: {e}"));
                    *me.saving_radio.lock().unwrap() = None;
                    return ctx.request_repaint();
                }
            };
            // The whole cover may still be on its way.
            let until = Instant::now() + Duration::from_secs(10);
            while me.radio_covers.drawing.lock().unwrap().contains_key(&id) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            // A list refreshed meanwhile has another cover than the songs saved.
            let latest = remote.ready().filter(|_| remote.generation() == generation).unwrap_or_else(|| page.clone());
            let cover = latest.item.thumbnail.clone();
            let cover = match cover.as_deref().and_then(|u| Some((u, u.strip_prefix("file://")?))) {
                Some((url, path)) => {
                    let sent = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| backend::set_image("playlist", &new, "image/jpeg", &b)).is_ok();
                    if sent { Some(url.to_string()) } else { crate::radio_cover::keep(url, &new).ok().or_else(|| cover.clone()) }
                }
                None => cover,
            };
            me.created(new_item(SERAFIN, new.clone(), title.clone(), cover), Some(description), tracks);
            crate::sync::lists_changed();
            *me.saved_radio.lock().unwrap() = Some((id, new.clone()));
            crate::toast::info(format!("Saved “{title}”"));
            *me.saving_radio.lock().unwrap() = None;
            ctx.request_repaint();
            me.refresh_library();
            me.refresh_detail("playlist", &new);
            ctx.request_repaint();
        });
    }

    /// Wrapped's playlists of `year`, once they are worked out.
    pub(crate) fn wrapped_lists(&self, ctx: &Context, year: i32) -> Arc<std::sync::OnceLock<Vec<Item>>> {
        let (slot, ctx) = (Arc::new(std::sync::OnceLock::new()), ctx.clone());
        let to = slot.clone();
        std::thread::spawn(move || {
            let mut lists = backend::get::<Vec<Item>>("/music/wrapped").unwrap_or_else(|e| {
                eprintln!("wrapped playlists: {e}");
                vec![]
            });
            lists.retain(|i| i.id.ends_with(&format!(":{year}")));
            wrapped_covers(&mut lists);
            let _ = to.set(lists);
            ctx.request_repaint();
        });
        slot
    }

    /// Whether Wrapped's playlist is being kept right now, and whether it is in the library already. By its name, so that
    /// this holds on every device, and no longer once the playlist is deleted.
    pub(crate) fn claimed(&self, item: &Item) -> (bool, bool) {
        let kept = matches!(&*self.library.lock(), State::Ready(l) if l.iter().any(|(k, i)| *k == 1 && i.source.as_deref() == Some(SERAFIN) && i.title == item.title));
        (self.claiming.lock().unwrap().contains(&item.id), kept)
    }

    /// Keeps one of Wrapped's playlists as an ordinary one in the library, with its cover.
    pub(crate) fn claim(self: &Arc<Self>, ctx: &Context, item: &Item) {
        if self.claimed(item).1 || !self.claiming.lock().unwrap().insert(item.id.clone()) {
            return;
        }
        let (me, ctx, item) = (self.clone(), ctx.clone(), item.clone());
        std::thread::spawn(move || {
            let about = "From Serafin Wrapped";
            let made = backend::get::<Detail>(&format!("/music/playlist/{}", backend::enc(&item.id))).map(Detail::clean).and_then(|d| Ok((create_on(SERAFIN, &item.title, Some(about), &d.tracks)?.0, d.tracks)));
            match made {
                Ok((new, tracks)) => {
                    let cover = item.thumbnail.as_deref().and_then(|u| {
                        let sent = std::fs::read(u.strip_prefix("file://")?).map_err(|e| e.to_string()).and_then(|b| backend::set_image("playlist", &new, "image/jpeg", &b)).is_ok();
                        if sent { Some(u.to_string()) } else { crate::radio_cover::keep(u, &new).ok() }
                    });
                    me.created(new_item(SERAFIN, new.clone(), item.title.clone(), cover), Some(about.into()), tracks);
                    crate::sync::lists_changed();
                    me.claiming.lock().unwrap().remove(&item.id);
                    ctx.request_repaint();
                    me.refresh_library();
                }
                Err(e) => {
                    me.claiming.lock().unwrap().remove(&item.id);
                    crate::toast::error(format!("Couldn't keep “{}”: {e}", item.title));
                }
            }
            ctx.request_repaint();
        });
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
        let tracks_in: Vec<Track> = tracks.iter().filter(|t| t.source == "youtube" && !t.id.is_empty()).cloned().collect();
        let video_ids: Vec<String> = tracks_in.iter().map(|t| t.id.clone()).collect();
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
                    let item = Item { r#type: "playlist".into(), id: r.id, title: title.clone(), source: Some("yt".into()), editable: true, mine: true, ..Default::default() };
                    let mut tracks = tracks_in;
                    let mut seen = HashSet::new();
                    tracks.retain(|t| seen.insert(t.id.clone()));
                    let all_in = r.added >= tracks.len();
                    me.created(item, None, if all_in { tracks } else { vec![] });
                    me.refresh_library();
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
            let load = || {
                let got = backend::get::<Detail>(&format!("/music/{kind}/{id}")).map(Detail::clean);
                if kind == "playlist" { settle_page(&self.writes, id, got) } else { got }
            };
            if let Ok(d) = saved(key, load)() {
                r.replace(Arc::new(d));
            }
        }
    }

    /// Records a write the service has accepted, see [`Written`].
    fn wrote(&self, id: &str, f: impl FnOnce(&mut Written)) {
        if is_own(id) {
            crate::sync::lists_changed();
        }
        let mut writes = self.writes.lock().unwrap();
        writes.retain(|_, w| w.fresh());
        let w = writes.entry(id.to_string()).or_default();
        w.at = Some(Instant::now());
        f(w);
    }

    /// Lists a playlist just made and puts up its page, holding `tracks`, without waiting for the service to show either.
    fn created(&self, item: Item, description: Option<String>, tracks: Vec<Track>) -> Arc<Remote<Detail>> {
        self.wrote(&item.id, |w| {
            w.created = Some(item.clone());
            w.added = tracks.clone();
        });
        let page = self.details.lock().unwrap().get_or_insert_with(format!("playlists/{}", item.id), || Arc::new(Remote::new()));
        page.replace(Arc::new(Detail { item: item.clone(), description, tracks, ..Default::default() }));
        self.set_saved(1, item, true);
        page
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

    /// Puts `tracks` on the playlist `id`, which left `out` songs it can't hold.
    pub fn put_songs(self: &Arc<Self>, ctx: &Context, id: &str, title: String, tracks: Vec<Track>, out: usize, quiet: bool) {
        let songs = |n: usize| if n == 1 { "song" } else { "songs" };
        let note = if out > 0 { format!(" · {out} {} from elsewhere left out", songs(out)) } else { String::new() };
        let done = if quiet && out == 0 { String::new() } else { format!("Added {} {} to “{title}”{note}", tracks.len(), songs(tracks.len())) };
        self.edit_playlist(ctx, id, "add", tracks, done);
    }

    /// Has what another linked device changed about Serafin's playlists shown.
    pub fn lists_tick(self: &Arc<Self>, ctx: &Context) {
        let ids = crate::sync::take_changed_lists();
        if ids.is_empty() {
            return;
        }
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            ids.iter().for_each(|id| me.refresh_detail("playlist", id));
            if ids.iter().any(|id| id == crate::live::SERAFIN_LIKED) {
                me.likes_changed(&ctx);
            }
            me.refresh_library();
            ctx.request_repaint();
        });
    }

    /// Takes songs just ticked off a playlist without a word.
    pub fn take_songs(self: &Arc<Self>, ctx: &Context, id: &str, tracks: &[Track]) {
        self.edit_playlist(ctx, id, "remove", tracks.to_vec(), String::new());
    }

    /// Makes a playlist on `source`. One made empty is opened, to be filled; one made from songs leaves the user where they are.
    pub fn create_playlist(self: &Arc<Self>, ctx: &Context, source: &str, title: String, tracks: Vec<Track>, picture: Option<std::path::PathBuf>) {
        let (me, ctx, source) = (self.clone(), ctx.clone(), source.to_string());
        std::thread::spawn(move || {
            match create_on(&source, &title, None, &tracks) {
                Ok((id, added)) => {
                    let left = tracks.len().saturating_sub(added);
                    if tracks.is_empty() {
                        *me.open_new.lock().unwrap() = Some(id.clone());
                    } else {
                        crate::toast::info(format!("Created “{title}”{}", if left > 0 { format!(" · {left} not accepted") } else { String::new() }));
                    }
                    let thumbnail = tracks.first().and_then(|t| t.thumbnail.clone());
                    // With songs left out only the service can say which are on it.
                    me.created(new_item(&source, id.clone(), title, thumbnail), None, if left > 0 { vec![] } else { tracks });
                    if let Some(p) = picture {
                        me.set_image(&ctx, "playlist", &id, p);
                    }
                    if left > 0 {
                        me.refresh_detail("playlist", &id);
                    }
                    ctx.request_repaint();
                    me.refresh_library();
                }
                Err(e) => crate::toast::error(format!("Couldn't create the playlist: {e}")),
            }
            ctx.request_repaint();
        });
    }

    /// Copies the playlist `id` to one kept by Serafin, with `more` songs after its own, and opens it.
    pub fn copy_playlist(self: &Arc<Self>, ctx: &Context, id: &str, title: &str, more: Vec<Track>) {
        let (me, ctx, id, title) = (self.clone(), ctx.clone(), id.to_string(), title.to_string());
        std::thread::spawn(move || {
            let made = backend::get::<Detail>(&format!("/music/playlist/{}", backend::enc(&id))).map(Detail::clean).and_then(|d| {
                let about = d.about();
                let mut tracks = d.tracks;
                tracks.extend(more);
                let new = create_on(SERAFIN, &title, about.as_deref(), &tracks)?.0;
                me.created(new_item(SERAFIN, new.clone(), title.clone(), d.item.thumbnail), about, tracks);
                Ok(new)
            });
            match made {
                Ok(new) => {
                    crate::toast::info(format!("Copied “{title}” to Serafin"));
                    *me.open_new.lock().unwrap() = Some(new);
                    ctx.request_repaint();
                    me.refresh_library();
                }
                Err(e) => crate::toast::error(format!("Couldn't copy the playlist: {e}")),
            }
            ctx.request_repaint();
        });
    }

    /// The candidates for suggested songs under playlist `id`, holding `songs`; loads them the first time.
    pub fn suggestions(&self, ctx: &Context, id: &str, songs: &[Track]) -> Arc<Remote<Vec<Track>>> {
        let r = self.picks.lock().unwrap().entry(id.to_string()).or_insert_with(|| Arc::new(Remote::new())).clone();
        if matches!(*r.lock(), State::Idle | State::Failed(_)) {
            let songs = songs.to_vec();
            r.ensure(ctx, move || load_suggestions(&songs, &[]));
        }
        r
    }

    /// Gets a new set in place of `shown`, which stays until it arrives.
    pub fn refresh_suggestions(&self, ctx: &Context, id: &str, songs: &[Track], shown: Vec<Track>) {
        let r = self.suggestions(ctx, id, songs);
        if !r.is_refreshing() {
            let songs = songs.to_vec();
            r.refresh(ctx, move || load_suggestions(&songs, &shown));
        }
    }

    pub fn add_to_playlist(self: &Arc<Self>, ctx: &Context, id: &str, title: &str, track: Track) {
        self.edit_playlist(ctx, id, "add", vec![track], format!("Added to “{title}”"));
        ctx.request_repaint();
    }

    pub fn remove_from_playlist(self: &Arc<Self>, ctx: &Context, id: &str, tracks: &[Track]) {
        let what = if tracks.len() == 1 { "Removed".to_string() } else { format!("Removed {} songs", tracks.len()) };
        let from = self.library_item(id).map_or_else(|| "the playlist".into(), |i| format!("“{}”", i.title));
        self.edit_playlist(ctx, id, "remove", tracks.to_vec(), format!("{what} from {from}"));
    }

    /// Puts songs just removed back where they were on the page `prev`.
    fn put_back(self: &Arc<Self>, ctx: &Context, id: &str, tracks: Vec<Track>, prev: Arc<Detail>) {
        let key = format!("playlists/{id}");
        let mut at_end = vec![];
        self.patch_detail(&key, |d| {
            at_end = d.tracks.iter().chain(&tracks).cloned().collect();
            // Songs added in the meantime stay, at the end.
            let new = d.tracks.iter().filter(|t| !prev.tracks.iter().any(|p| p.id == t.id)).cloned().collect::<Vec<_>>();
            d.tracks = prev.tracks.iter().cloned().chain(new).collect();
        });
        self.patch_library(id, |i| i.subtitle = i.subtitle.take().map(|s| recount(&s, tracks.len() as i64).unwrap_or(s)));
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let sent = me.send_songs(&id, "add", &tracks, false).and_then(|()| send_order(&id, &moves(&at_end, &prev.tracks)));
            me.wrote(&id, |w| {
                w.add(&tracks, false);
                w.order = prev.tracks.iter().map(|t| t.id.clone()).collect();
            });
            if let Err(e) = sent {
                crate::toast::error(format!("Couldn't put it back: {e}"));
                me.writes.lock().unwrap().remove(&id);
            }
            me.refresh_detail("playlist", &id);
            ctx.request_repaint();
        });
    }

    fn send_songs(&self, id: &str, op: &str, tracks: &[Track], top: bool) -> Result<(), String> {
        let mut body = serde_json::json!({ "trackIds": tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), "top": top });
        if is_own(id) {
            // The services know their songs by id; this one has to be told what they are.
            body["tracks"] = serde_json::to_value(tracks).map_err(|e| e.to_string())?;
        }
        backend::send_json_ok("POST", &format!("/music/playlist/{}/{op}", backend::enc(id)), &body)
    }

    /// Everything the edit page changed about `old`, sent as one: the page shows it at once, and goes back if it is refused.
    pub fn save_edit(self: &Arc<Self>, ctx: &Context, id: &str, old: Arc<Detail>, title: String, about: Option<String>, tracks: Vec<Track>) {
        let title = Some(title).filter(|t| !t.is_empty() && *t != old.item.title);
        let about_text = about.clone();
        let about = about.filter(|a| a != old.description.as_deref().unwrap_or(""));
        let keep: HashSet<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
        let (kept, gone): (Vec<Track>, Vec<Track>) = old.tracks.iter().cloned().partition(|t| keep.contains(t.id.as_str()));
        let had: HashSet<&str> = old.tracks.iter().map(|t| t.id.as_str()).collect();
        let fresh: Vec<Track> = tracks.iter().filter(|t| !had.contains(t.id.as_str())).cloned().collect();
        let sent_as: Vec<Track> = kept.iter().chain(&fresh).cloned().collect();
        let order = moves(&sent_as, &tracks);
        if title.is_none() && about.is_none() && gone.is_empty() && fresh.is_empty() && order.is_empty() {
            return;
        }
        let key = format!("playlists/{id}");
        let prev = self.patch_detail(&key, |d| {
            d.tracks = tracks.clone();
            if let Some(t) = &title {
                d.item.title = t.clone();
            }
            if let Some(a) = &about {
                d.description = Some(a.clone()).filter(|a| !a.is_empty());
            }
        });
        let listed = self.library_item(id);
        self.patch_library(id, |i| {
            if let Some(t) = &title {
                i.title = t.clone();
            }
            i.subtitle = i.subtitle.take().map(|s| recount(&s, fresh.len() as i64 - gone.len() as i64).unwrap_or(s));
        });
        if !crate::undo::running() {
            let (id, about) = (id.to_string(), about.is_some());
            let side = |title: &str, d: Option<&str>, tracks: &[Track]| (title.to_string(), about.then(|| d.unwrap_or("").to_string()), tracks.to_vec());
            let before = side(&old.item.title, old.description.as_deref(), &old.tracks);
            let after = side(title.as_deref().unwrap_or(&old.item.title), about_text.as_deref(), &tracks);
            crate::undo::did(format!("Edited “{}”", after.0), move |app, ctx, again| {
                let Some(now) = app.data.detail(ctx, "playlists", &id).ready() else { return false };
                let (title, about, tracks) = if again { after.clone() } else { before.clone() };
                app.data.clone().save_edit(ctx, &id, now, title, about, tracks);
                true
            });
        }
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            let sent = (|| {
                if title.is_some() || about.is_some() {
                    backend::send_json_ok("PUT", &format!("/music/playlist/{}", backend::enc(&id)), &serde_json::json!({ "title": title, "description": about }))?;
                }
                if !gone.is_empty() {
                    me.send_songs(&id, "remove", &gone, false)?;
                }
                if !fresh.is_empty() {
                    me.send_songs(&id, "add", &fresh, false)?;
                }
                send_order(&id, &order)
            })();
            match sent {
                Ok(()) => me.wrote(&id, |w| {
                    w.title = title.or(w.title.take());
                    w.about = about.or(w.about.take());
                    w.remove(&gone);
                    w.add(&fresh, false);
                    w.order = tracks.iter().map(|t| t.id.clone()).collect();
                }),
                Err(e) => {
                    me.put_detail(&key, prev);
                    if let Some(old) = listed {
                        me.patch_library(&id, |i| *i = old);
                    }
                    crate::toast::error(format!("Couldn't save the playlist: {e}"));
                }
            }
            // After a failure too: part of it may have gone through.
            me.refresh_detail("playlist", &id);
            ctx.request_repaint();
        });
    }

    /// The page changes at once; a refusal puts it back, success swaps in the daemon's version silently.
    fn edit_playlist(self: &Arc<Self>, ctx: &Context, id: &str, op: &'static str, tracks: Vec<Track>, done: String) {
        let key = format!("playlists/{id}");
        let top = op == "add" && ADD_TOP.load(Ordering::Relaxed);
        let mut done = done;
        let noting = !crate::undo::running();
        let mut fresh = vec![];
        // ponytail: removal drops every copy of the track from the page, which is what YouTube does; a server that keeps
        // the other copies shows them again with the refresh.
        let mut by = if op == "add" { tracks.len() as i64 } else { -(tracks.len() as i64) };
        let prev = self.patch_detail(&key, |d| {
            if op != "add" {
                return d.tracks.retain(|t| !tracks.iter().any(|r| r.id == t.id));
            }
            let mut new = tracks.clone();
            // YouTube and Serafin skip a song they already have.
            if d.item.source.as_deref().is_none_or(|s| matches!(s, "yt" | SERAFIN)) {
                new.retain(|n| !d.tracks.iter().any(|t| t.id == n.id));
                if new.is_empty() {
                    done = format!("Already in “{}”", d.item.title);
                }
                by = new.len() as i64;
            }
            fresh = new.clone();
            let at = if top { 0 } else { d.tracks.len() };
            d.tracks.splice(at..at, new);
        });
        let listed = self.library_item(id).and_then(|i| i.subtitle);
        self.patch_library(id, |i| i.subtitle = i.subtitle.take().map(|s| recount(&s, by).unwrap_or(s)));
        let (me, ctx, id) = (self.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            match me.send_songs(&id, op, &tracks, top) {
                Ok(()) => {
                    me.wrote(&id, |w| if op == "add" { w.add(&tracks, top) } else { w.remove(&tracks) });
                    // Without the page there is no telling which songs were on it already, or where.
                    let step = prev.filter(|_| noting && (op != "add" || !fresh.is_empty())).map(|prev| {
                        let what = match (&done, op) {
                            (d, _) if !d.is_empty() => d.clone(),
                            (_, "add") => format!("Added to “{}”", prev.item.title),
                            _ => format!("Removed from “{}”", prev.item.title),
                        };
                        let (id, songs) = (id.clone(), if op == "add" { fresh } else { tracks });
                        crate::undo::did(what, move |app, ctx, again| {
                            let d = app.data.clone();
                            match (op == "add", again) {
                                (false, false) => d.put_back(ctx, &id, songs.clone(), prev.clone()),
                                (add, again) => d.edit_playlist(ctx, &id, if add == again { "add" } else { "remove" }, songs.clone(), String::new()),
                            }
                            true
                        })
                    });
                    match step {
                        _ if done.is_empty() => {}
                        Some(n) if op != "add" => crate::toast::undo(done, move || crate::undo::press(n)),
                        _ => crate::toast::info(done),
                    }
                    me.refresh_detail("playlist", &id);
                }
                Err(e) => {
                    me.put_detail(&key, prev);
                    me.patch_library(&id, |i| i.subtitle = listed);
                    let what = if op == "add" { "add to" } else { "remove it from" };
                    crate::toast::error(format!("Couldn't {what} the playlist: {e}"));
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
                if is_own(&id) {
                    backend::set_image(kind, &id, "image/jpeg", &crate::radio_cover::shrunk(&bytes)?)?;
                    crate::sync::lists_changed();
                    return Ok(());
                }
                backend::set_image(kind, &id, mime, &bytes)
            })();
            match sent {
                Ok(()) => {
                    crate::toast::info("Image updated");
                    if kind == "playlist" {
                        crate::radio_cover::forget(&id);
                    }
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
                    crate::radio_cover::forget(&item.id);
                    let key = format!("playlists/{}", item.id);
                    let _ = std::fs::remove_file(page_path(&pages_dir(), &key));
                    me.details.lock().unwrap().remove(&key);
                    me.picks.lock().unwrap().remove(&item.id);
                    me.wrote(&item.id, |w| (w.deleted, w.created) = (true, None));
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
            s.items.retain(|i| !hidden(i.explicit, i.video) && !(hide_podcasts() && is_podcast(i)));
            s
        }));
        r
    }

    /// Starts loading the explore shelves, if it hasn't.
    pub fn ensure_explore(&self, ctx: &Context) {
        self.explore.ensure(ctx, || {
            let mut v: Vec<Section> = backend::get("/youtube/explore")?;
            v.iter_mut().for_each(|s| s.source = Some("youtube".into()));
            if hide_podcasts() {
                v.iter_mut().for_each(|s| s.items.retain(|i| !is_podcast(i)));
            }
            clean_sections(&mut v);
            Ok(v)
        });
    }

    /// Starts loading the play log behind History & stats, if it hasn't.
    pub fn ensure_history(&self, ctx: &Context) {
        self.history.ensure(ctx, || Ok(Log::load(backend::get("/history/plays")?)));
    }

    /// Page `page` of the results of one type (`kind`: song | video | album | artist | top) matching `q`.
    pub fn search_items(&self, ctx: &Context, q: &str, kind: &'static str, page: usize) -> Arc<Remote<Vec<Item>>> {
        let r = self.item_searches.lock().unwrap().get_or_insert_with(format!("{kind}/{page}/{q}"), || Arc::new(Remote::new()));
        let path = format!("/mix/search/items?q={}&type={kind}&page={page}", backend::enc(q));
        // A Videos search is the user asking for videos, so "Hide video songs" must not empty it.
        let keep_video = kind == "video";
        let pin = self.pinned(q).filter(|_| page == 0 && matches!(kind, "top" | "song"));
        r.ensure(ctx, move || backend::get::<Vec<Item>>(&path).map(move |mut v| {
            v.retain(|i| !hidden(i.explicit, i.video && !keep_video) && !(hide_podcasts() && is_podcast(i)));
            if let Some(p) = pin {
                v.retain(|i| i.id != p.id);
                v.insert(0, p);
            }
            v
        }));
        r
    }

    /// Every album, EP and single of an artist, newest first (album tracks load lazily as they scroll into view).
    pub fn discography(&self, ctx: &Context, artist_id: &str) -> Arc<Remote<Vec<Detail>>> {
        let r = self.discos.lock().unwrap().get_or_insert_with(artist_id.to_string(), || Arc::new(Remote::new()));
        let path = format!("/music/releases/{}", backend::enc(artist_id));
        r.ensure(ctx, move || backend::get::<Vec<Detail>>(&path).map(|v| v.into_iter().map(Detail::clean).collect()));
        r
    }

    /// Clears transient detail, discography, search, suggestion and song-info caches while keeping library, home, history and account state.
    pub fn trim_caches(&self) {
        self.searches.lock().unwrap().clear();
        self.item_searches.lock().unwrap().clear();
        self.suggests.lock().unwrap().clear();
        self.song_infos.lock().unwrap().clear();
        self.picks.lock().unwrap().clear();
        self.discos.lock().unwrap().clear();
        // A radio dropped here would come back as a different list.
        self.details.lock().unwrap().retain(|k, _| k.starts_with("playlists/radio:"));
    }

    /// Drops what was fetched under the old content filters so it is fetched again (Spotify imports keep their match progress).
    pub fn refilter(&self) {
        PAGES_GEN.fetch_add(1, Ordering::SeqCst);
        if !cfg!(test) {
            if let Ok(rd) = std::fs::read_dir(pages_dir()) {
                for entry in rd.flatten() {
                    let keep = entry.file_name().to_str().is_some_and(|n| n == "library.json" || n.starts_with("spotify%2F"));
                    if !keep {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
        self.discos.lock().unwrap().clear();
        self.home.reset();
        self.explore.reset();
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
        let writes = self.writes.clone();
        self.library.ensure_cached(ctx, "library", saved("library".into(), move || fetch_library(&writes)));
    }

    /// Refetches the library and swaps it in place (blocking: call from a worker thread).
    fn refresh_library(&self) {
        if let Ok(v) = saved("library".into(), || fetch_library(&self.writes))() {
            self.library.replace(Arc::new(v));
            self.lib_rev.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn reset_content(&self) {
        // The saved pages first: a page asked for in between would come back from disk with the old account's content.
        PAGES_GEN.fetch_add(1, Ordering::SeqCst);
        // Tests call this too; they must not wipe the real cache.
        if !cfg!(test) {
            let _ = std::fs::remove_dir_all(pages_dir());
        }
        self.status.reset();
        self.channels.reset();
        self.home.reset();
        self.history.reset();
        self.spotify.reset();
        self.library.reset();
        self.writes.lock().unwrap().clear();
        self.source_likes.reset();
        self.likes.reset();
        self.provider_likes.lock().unwrap().clear();
        self.trim_caches();
        self.matcher.clear();
    }

    /// Adds or removes a sidebar entry (`n`: 1 playlist, 2 album, 3 artist) right away, without waiting on YouTube's eventually-consistent library.
    fn set_saved(&self, n: usize, item: Item, on: bool) {
        if let State::Ready(v) = &mut *self.library.lock() {
            let v = Arc::make_mut(v);
            v.retain(|(k, i)| !(*k == n && i.id == item.id));
            if on {
                self.added.lock().unwrap().push(item.id.clone());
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
        if !crate::undo::running() {
            crate::toast::info(toast);
            let id = id.to_string();
            crate::undo::did(toast, move |app, ctx, again| {
                app.data.clone().save(ctx, kind, &id, on == again);
                true
            });
        }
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
        if let Some(l) = self.likes.ready() {
            if l.hidden.contains(&track.id) {
                return false;
            }
            if l.liked.contains(&track.id) {
                return true;
            }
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

    pub fn load_likes(&self, ctx: &Context) {
        self.likes.ensure(ctx, || backend::get("/likes"));
    }

    /// Reloads what shows likes, after one changed here, on another device or in what is combined.
    pub fn likes_changed(self: &Arc<Self>, ctx: &Context) {
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Ok(l) = backend::get::<Likes>("/likes") {
                let some = !l.liked.is_empty();
                me.likes.replace(Arc::new(l));
                // Outside of the combined list, Serafin's own shows up with its first song and leaves with its last.
                let listed = me.library_item(crate::live::SERAFIN_LIKED).is_some();
                if some != listed {
                    me.refresh_library();
                }
            }
            me.refresh_detail("playlist", crate::live::SERAFIN_LIKED);
            ctx.request_repaint();
        });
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
        if !crate::undo::running() {
            note_like(&track, on);
            crate::toast::info(if on { "Added to liked songs" } else { "Removed from liked songs" });
        }
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = send_like(&track, on) {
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
        let artist_ref = artist_id.to_string();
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
        if !crate::undo::running() {
            let what = if on { "Subscribed" } else { "Unsubscribed" };
            crate::toast::info(what);
            let (a, c) = (artist_ref.clone(), channel_id.to_string());
            crate::undo::did(what, move |app, ctx, again| {
                app.data.clone().subscribe(ctx, &a, &c, on == again);
                true
            });
        }
        std::thread::spawn(move || {
            if let Err(e) = backend::post(&path) {
                set(&me, !on);
                crate::toast::error(format!("Couldn't update the subscription: {e}"));
            }
            ctx.request_repaint();
        });
    }

    /// Acts as another channel of the signed-in YouTube account from here on.
    pub fn pick_channel(self: &Arc<Self>, ctx: &Context, id: String) {
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = backend::post_json::<_, serde_json::Value>("/youtube/channel", &serde_json::json!({ "id": id })) {
                crate::toast::error(e);
            }
            me.account_changed.store(true, Ordering::SeqCst);
            me.reset_content();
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
                _ if crate::onboarding::active() => {}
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
        let play = |at, id: &str, title: &str, artist: &str, source: &str| Play { at, party: false, track: Track { id: id.into(), title: title.into(), artists: vec![artist.into()], source: source.into(), duration_sec: Some(1800), ..Default::default() } };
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
        let play = |id: &str, src: &str, ago: i64| Play { party: false, at: now - ago * day, track: Track { id: id.into(), title: id.into(), artists: vec!["A".into()], duration_sec: Some(60), source: src.into(), ..Default::default() } };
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
        let play = |id: &str, title: &str, artist: &str, src: &str| Play { party: false, at: now - 3_600_000, track: Track { id: id.into(), title: title.into(), artists: vec![artist.into()], source: src.into(), ..Default::default() } };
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
mod radio_tests {
    use super::*;

    #[test]
    fn few_moves_bring_a_playlist_into_order() {
        let list = |ids: &str| ids.chars().map(|i| Track { id: i.to_string(), ..Default::default() }).collect::<Vec<_>>();
        for (from, to, most) in [("abcde", "abcde", 0), ("abcde", "bcdea", 1), ("abcde", "eabcd", 1), ("abcde", "edcba", 4), ("abcdef", "acbdfe", 2)] {
            let (mut now, to) = (list(from), list(to));
            let m = moves(&now, &to);
            assert!(m.len() <= most, "{from}: {m:?}");
            for (song, before) in m {
                let t = now.remove(now.iter().position(|t| t.id == song).unwrap());
                let at = before.map_or(now.len(), |b| now.iter().position(|t| t.id == b).unwrap());
                now.insert(at, t);
            }
            assert_eq!(now.iter().map(|t| &t.id).collect::<Vec<_>>(), to.iter().map(|t| &t.id).collect::<Vec<_>>());
        }
        assert_eq!(recount("Al · 1,002 songs", -1).as_deref(), Some("Al · 1001 songs"));
        assert_eq!(recount("2 tracks", -1).as_deref(), Some("1 track"));
        assert_eq!(recount("Playlist", 1), None);
    }

    #[test]
    fn a_refreshed_radio_leads_with_songs_not_seen_before() {
        let list = |ids: &[&str]| ids.iter().map(|i| Track { id: i.to_string(), ..Default::default() }).collect::<Vec<_>>();
        let got = freshen(&list(&["a", "b"]), list(&["a", "b", "c"]), vec![list(&["d", "a", "e"]), list(&["d", "f"])]);
        assert_eq!(got.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["c", "d", "f", "e", "a", "b"]);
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

#[cfg(test)]
mod credit_tests {
    #[test]
    fn every_artist_gets_their_own_page() {
        let ids = ["a".to_string(), String::new(), "c".to_string()];
        let all = super::credits(["One", "Two, The Second", "Three"].into_iter(), &ids, Some("a"));
        assert_eq!(all.iter().map(|c| c.1.as_deref()).collect::<Vec<_>>(), [Some("a"), None, Some("c")]);
        // An older saved song has only the first artist's page.
        let old = super::credits(["One", "Two"].into_iter(), &[], Some("a"));
        assert_eq!(old.iter().map(|c| c.1.as_deref()).collect::<Vec<_>>(), [Some("a"), None]);
    }
}

#[cfg(test)]
mod hide_podcasts_tests {
    #[test]
    fn keeps_songs_and_drops_videos_and_podcasts() {
        let it = |kind: &str, video, podcast| super::Item { r#type: kind.into(), video, podcast, ..Default::default() };
        assert!(!super::is_podcast(&it("song", false, false)) && !super::is_podcast(&it("song", true, false)));
        // A show (typed as a playlist) and an episode (typed as a song).
        assert!([it("playlist", false, true), it("song", false, true)].iter().all(super::is_podcast));
    }
}

#[cfg(test)]
mod playlist_tests {
    use super::*;

    fn song(id: &str, title: &str) -> Track {
        Track { id: id.into(), title: title.into(), ..Default::default() }
    }

    fn ids(t: &[Track]) -> Vec<&str> {
        t.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn a_fresh_playlist_survives_a_stale_refetch() {
        let data = Data::new();
        let item = Item { r#type: "playlist".into(), id: "PL1".into(), title: "Mine".into(), editable: true, ..Default::default() };
        data.wrote("PL1", |w| (w.created, w.added) = (Some(item), vec![song("a", "A")]));
        // No page yet, then an empty one.
        for got in [Err("not found".into()), Ok(Detail::default())] {
            let d = settle_page(&data.writes, "PL1", got).unwrap();
            assert_eq!((d.item.title.as_str(), d.item.editable, ids(&d.tracks)), ("Mine", true, vec!["a"]));
        }
        let mut library = vec![];
        settle_library(&data.writes, &mut library);
        assert_eq!(library.len(), 1);
        // An old list after an add and a remove.
        data.wrote("PL1", |w| w.add(&[song("b", "B")], false));
        data.wrote("PL1", |w| w.remove(&[song("a", "A")]));
        let old = Detail { tracks: vec![song("a", "A")], ..Default::default() };
        assert_eq!(ids(&settle_page(&data.writes, "PL1", Ok(old)).unwrap().tracks), ["b"]);
        data.wrote("PL1", |w| (w.deleted, w.created) = (true, None));
        settle_library(&data.writes, &mut library);
        assert!(library.is_empty());
    }

    #[test]
    fn suggestions_leave_out_songs_already_there() {
        let pool = [song("a", "One"), song("b", "Two"), song("c", "Three"), song("c", "Three"), song("d", "Four")];
        // `x` is another upload of "Two".
        assert_eq!(ids(&fit(&pool, &[song("a", "One"), song("x", "Two")])), ["c", "d"]);
    }
}
