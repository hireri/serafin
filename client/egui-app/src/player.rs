//! Right sidebar: blurred-cover backdrop, cover/lyrics/queue switcher and transport.
//! Laid out at a fixed 308px from the slot's left edge, so closing just slides it out behind the clip.

use crate::gfx::Hold as _;
use crate::gfx::Calm;
use crate::tip::Tip;
use crate::app::{App, PlayerView};
use crate::audio;
use crate::backend::{self, Lyrics};
use crate::data::{radio_path, seed_id, Origin, Track};
use crate::gfx::*;
use crate::menu::{Item, Target};
use crate::theme::{mix, oklch, Theme};
use eframe::egui::{self, lerp, pos2, vec2, Align2, Color32, CornerRadius, Rect, Sense};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) mod cinema;
pub(crate) mod immersive;
pub use immersive::Immersive;

#[derive(Clone)]
pub struct Song {
    /// Track id as the daemon reports it (Spotify tracks carry a Spotify id here).
    id: String,
    /// YouTube id the stream and lyrics come from; empty for a Spotify song until its first search.
    vid: String,
    pub title: String,
    pub artist: String,
    /// The names `artist` joins: a name may hold a comma itself.
    artists: Vec<String>,
    pub album: String,
    dur: u32,
    pub thumbnail: Option<String>,
    pub artist_id: Option<String>,
    pub artist_ids: Vec<String>,
    pub album_id: Option<String>,
    pub(crate) explicit: bool,
    source: String,
    /// Appended by endless mode rather than queued by the user.
    auto: bool,
    /// Queued by hand, so it isn't part of the page the queue was started from.
    added: bool,
    added_by: String,
}

/// Songs kept in the History tab.
const PLAYED_MAX: usize = 150;

/// Seconds the queue takes to slide after a skip.
const QSLIDE: f64 = 0.45;

/// In a party, who queued a row: drawn ahead of its artists, returning where they start.
#[allow(clippy::too_many_arguments)]
fn blame(p: &egui::Painter, at: egui::Pos2, room: f32, me: Option<&str>, added_by: &str, size: f32, ink: Color32, dim: Color32) -> f32 {
    let Some(me) = me.filter(|_| !added_by.is_empty()) else { return at.x };
    let who = if added_by == me { "Added by you".to_string() } else { format!("Added by {added_by}") };
    let x = trunc(p, at, room, &who, font_w(size, Weight::Semi), ink).max.x;
    trunc(p, pos2(x, at.y), size * 2., " · ", font(size), dim).max.x
}


fn short(title: &str) -> String {
    match title.char_indices().nth(28) {
        Some((i, _)) => format!("{}…", title[..i].trim_end()),
        None => title.to_string(),
    }
}

/// Where a removed song goes back into `order`, which starts at the playing song: behind the last there of those that were
/// ahead of it, or next up if they have all gone.
fn restore_at(order: &[&str], ahead: &[String]) -> usize {
    order.iter().rposition(|id| ahead.iter().any(|a| a == id)).map_or(1, |i| i + 1).min(order.len())
}

fn of_page(auto: bool, added_by: &str, me: Option<&str>) -> bool {
    !auto && me.is_none_or(|me| added_by.is_empty() || added_by == me)
}

/// Share of its width a queue row is swiped before letting go removes it.
const SWIPE_REMOVE: f32 = 0.35;

/// Top of queue row `j` below the list's top while `c` plays: the first upcoming row sits 28 down (room for its heading), the
/// current song and those before it stack up out of sight (the header shows the current one), and endless mode's own heading
/// opens a gap before its first row.
/// `auto` is `first_auto` for `c`, found once by the caller: searching the queue for every row is quadratic.
fn qpos(auto: Option<usize>, j: usize, c: usize) -> f32 {
    let gap = j > c && auto.is_some_and(|a| a > c + 1 && j >= a);
    28. + (j as f32 - c as f32 - 1.) * 54. + if gap { 26. } else { 0. }
}

/// Index of the first endless mode song after `c`.
fn first_auto(queue: &[Song], c: usize) -> Option<usize> {
    queue.iter().enumerate().skip(c + 1).find(|(_, s)| s.auto).map(|(i, _)| i)
}

/// The compact header's cover on a phone.
const PHONE_THUMB: f32 = 54.;

/// Where a song's cover and two text lines sit, so one can travel between the header and a queue row.
#[derive(Clone, Copy)]
struct Place {
    art: Rect,
    tx: f32,
    title_y: f32,
    artist_y: f32,
    title_size: f32,
    artist_size: f32,
    right: f32,
}

impl Place {
    /// `a` is the cover's width over height (1 unless it is a wide video thumbnail).
    fn header(x0: f32, x1: f32, top: f32, a: f32, phone: bool) -> Place {
        let (h, room) = if phone { (PHONE_THUMB, 88.) } else { (46., 72.) };
        let art = Rect::from_min_size(pos2(x0, top), vec2(h * a, h));
        Place { art, tx: art.max.x + 10., title_y: top + h / 2. - 9., artist_y: top + h / 2. + 10., title_size: 15., artist_size: 13., right: x1 - room }
    }

    /// A list row's layout; History rows have no grip or remove button, so they sit closer to the edges.
    fn row(x0: f32, x1: f32, top: f32, a: f32, hist: bool) -> Place {
        let (dx, rm) = if hist { (19., 8.) } else { (37., 33.) };
        let art = Rect::from_center_size(pos2(x0 + dx, top + 26.), vec2(38., 38. / a));
        Place { art, tx: art.center().x + 29., title_y: top + 18., artist_y: top + 35., title_size: 13., artist_size: 12., right: x1 - rm }
    }

    fn lerp(self, to: Place, k: f32) -> Place {
        let f = |a: f32, b: f32| a + (b - a) * k;
        Place {
            art: Rect::from_min_max(self.art.min.lerp(to.art.min, k), self.art.max.lerp(to.art.max, k)),
            tx: f(self.tx, to.tx),
            title_y: f(self.title_y, to.title_y),
            artist_y: f(self.artist_y, to.artist_y),
            title_size: f(self.title_size, to.title_size),
            artist_size: f(self.artist_size, to.artist_size),
            right: f(self.right, to.right),
        }
    }

    /// Moved by what lies between `b` and `a`, scaled by `k`: what is left of one queue jump.
    fn plus(self, a: Place, b: Place, k: f32) -> Place {
        let f = |v: f32, a: f32, b: f32| v + (a - b) * k;
        Place {
            art: Rect::from_min_max(self.art.min + (a.art.min - b.art.min) * k, self.art.max + (a.art.max - b.art.max) * k),
            tx: f(self.tx, a.tx, b.tx),
            title_y: f(self.title_y, a.title_y, b.title_y),
            artist_y: f(self.artist_y, a.artist_y, b.artist_y),
            title_size: f(self.title_size, a.title_size, b.title_size),
            artist_size: f(self.artist_size, a.artist_size, b.artist_size),
            right: f(self.right, a.right, b.right),
        }
    }

    fn up(self, dy: f32) -> Place {
        Place { art: self.art.translate(vec2(0., -dy)), title_y: self.title_y - dy, artist_y: self.artist_y - dy, ..self }
    }
}

/// What is at `at(cur)` once the queue is at rest, plus what is left of each jump still sliding (`from`, `to`, progress).
/// The jumps add up, so a new one starts from exactly what is on screen.
fn in_flight(flight: &[(usize, usize, f32)], cur: usize, at: impl Fn(usize) -> f32) -> f32 {
    flight.iter().fold(at(cur), |v, &(from, to, e)| v + (at(from) - at(to)) * (1. - e))
}

fn song_of(t: &Track) -> Song {
    let vid = if t.source == "spotify" { String::new() } else { t.id.clone() };
    Song {
        id: t.id.clone(),
        vid,
        title: t.title.clone(),
        artist: t.artists.join(", "),
        artists: t.artists.clone(),
        album: t.album.clone().unwrap_or_default(),
        dur: t.duration_sec.unwrap_or(0),
        thumbnail: t.thumbnail.clone(),
        artist_id: t.artist_id.clone(),
        artist_ids: t.artist_ids.clone(),
        album_id: t.album_id.clone(),
        explicit: t.explicit,
        source: t.source.clone(),
        auto: false,
        added: false,
        added_by: t.added_by.clone(),
    }
}

/// Whether the URL's host is one Discord can't reach: loopback, a private or link-local IP, a dotless name, or `.local`/`.lan`.
pub fn private_host(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url).split(['/', '?']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => host.split(':').next().unwrap_or(host),
    };
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Err(_) => { let h = host.to_ascii_lowercase(); !h.contains('.') || h.ends_with(".local") || h.ends_with(".lan") }
    }
}

impl Song {
    /// Id of the source it came from (`yt` for YouTube Music).
    pub fn source(&self) -> &str {
        if self.source == "youtube" { "yt" } else { &self.source }
    }

    /// Its cover is a public URL, safe to hand to Discord. Jellyfin's is too (its images need no auth) unless the server is on a private address; other servers' covers carry a token or point at a LAN address.
    pub fn public_cover(&self) -> bool {
        match self.source().split('-').next() {
            Some("yt" | "soundcloud" | "spotify" | "bandcamp") => true,
            Some("jellyfin") => self.thumbnail.as_deref().is_some_and(|u| !private_host(u)),
            _ => false,
        }
    }

    /// The artist credit as shown: the placeholder when the song has none.
    pub fn artist_line(&self) -> &str {
        if self.artist.is_empty() { crate::data::UNKNOWN_ARTIST } else { &self.artist }
    }

    pub fn credits(&self) -> Vec<crate::data::Credit> {
        crate::data::credits(self.artists.iter().map(String::as_str), &self.artist_ids, self.artist_id.as_deref())
    }

    /// YouTube id the stream comes from; empty until a Spotify song is matched.
    pub fn vid(&self) -> &str {
        &self.vid
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Length in seconds; 0 until known.
    pub fn secs(&self) -> u32 {
        self.dur
    }

    /// Back to the track it came from, for menus and the song page.
    pub fn track(&self) -> Track {
        Track {
            id: self.id.clone(),
            title: self.title.clone(),
            artists: self.artists.clone(),
            album: (!self.album.is_empty()).then(|| self.album.clone()),
            duration_sec: (self.dur > 0).then_some(self.dur),
            thumbnail: self.thumbnail.clone(),
            source: self.source.clone(),
            artist_id: self.artist_id.clone(),
            artist_ids: self.artist_ids.clone(),
            album_id: self.album_id.clone(),
            added_by: self.added_by.clone(),
            ..Default::default()
        }
    }
}

enum Lyr {
    Idle,
    Loading,
    Done(Option<Lyrics>),
    Failed(String),
}

/// (queue index, request counter, resolved YouTube id and stream) from a worker.
type Resolved = (usize, u64, Result<(String, audio::StreamInfo), String>);

/// Player state. `engine` decodes and outputs audio; the queue, transport and lyrics live here.
pub struct Player {
    pub engine: audio::Engine,
    /// Bumped by every playback control the user uses (play/pause, skip, seek, queue edits), never by the player itself.
    pub touches: u32,
    /// Codec and bitrate of the loaded stream, e.g. ("OPUS", 160) kbps.
    pub quality: Option<(String, u32)>,
    queue: Vec<Song>,
    cur: usize,
    /// The page the queue was started from.
    pub from: Option<Origin>,
    /// In a party: this member's name, stamped on what they queue, and what the party is called.
    pub party: Option<(String, String)>,
    /// The queue row being swiped on a touch screen: its place, how far it has gone, and whether it was let go to leave.
    qswipe: Option<(usize, f32, bool)>,
    /// A row was just removed here: the rows from there on slide up into its place, timed from the next frame.
    qclose: Option<(usize, Option<f64>)>,
    /// A row was just put back here: it grows from nothing, pushing those after it down.
    qopen: Option<(usize, Option<f64>)>,
    /// Songs removed by hand, each with the ids that were ahead of it, for Undo.
    removed: Vec<(Vec<String>, Song)>,
    /// The queue view shows played songs (its History tab) instead of upcoming ones.
    pub hist: bool,
    /// What this client actually played, newest first: the History tab. Unlike `queue[..cur]` it is never rewritten by a new queue.
    pub played: std::collections::VecDeque<Song>,
    /// When the newest entry joined `played`, for the slide.
    /// When songs last joined `played`, newest first: the History rows slide down as they do.
    pushed: Vec<f64>,
    /// The queue ran out; the end-to-end runs have no audio, so they use this to tell a finished queue from a playing one.
    #[cfg(feature = "testctl")]
    pub halted: bool,
    /// When the Queue/History tab last changed, for the slide-in of the list.
    tab_t: f64,
    /// Songs dropped by the last clear, with the id of the song they followed, for undo.
    cleared: Option<(String, Vec<Song>)>,
    pub playing: bool,
    /// Mirror mode: the id of the linked device that plays (see `remote.rs`). The queue and playhead are its, the engine stays idle,
    /// and the transport controls send it commands instead of acting here.
    pub remote: Option<String>,
    /// Mirror mode: the speaker is loading, so the playhead waits.
    mwait: bool,
    /// Taking over from a device that plays on meanwhile: where its playhead was and when (seconds at epoch ms). The stream starts
    /// where that has got to once it is loaded.
    chase: Option<(f32, i64)>,
    /// Mirror mode: the speaker's playhead in seconds at its epoch ms, and where its queue's current song sits in its whole queue.
    mpos: (f32, i64),
    /// The id of the last command sent to the speaker.
    sent: std::cell::Cell<u64>,
    /// Mirror mode: what a command changed here before the speaker confirmed it; frames that disagree are stale until then.
    hold: Option<Hold>,
    /// Mirror mode: shuffle, repeat and endless as the user just set them here, until the speaker shows the same.
    mode_hold: Option<ModeHold>,
    /// Mirror mode: the queue was just edited here; the speaker's older queue is ignored until it acknowledges this command.
    queue_hold: Option<(Instant, u64)>,
    /// Playhead in seconds. Read from the engine while a stream is loaded; while resolving, where playback will start.
    pub pos: f32,
    /// True when the engine holds the current song's stream.
    loaded: bool,
    /// The scrubber is being dragged, so the engine position is not read back over the pointer.
    pub scrub: bool,
    /// Bumped by every seek, so the video reopens at the new spot.
    pub seeks: u32,
    /// Counts songs that ran out by themselves, as opposed to being skipped.
    pub ends: u32,
    /// Stream lookup in flight for the current song.
    pending: Option<Receiver<Resolved>>,
    req: u64,
    /// The current song has already been re-resolved once after an engine error.
    retried: bool,
    /// Last stream or like failure, shown on the player's muted line.
    pub error: Option<String>,
    pub shuffle: bool,
    /// 0 off, 1 repeat the queue, 2 repeat the current song.
    pub repeat: u8,
    /// Endless mode: when the queue is about to run out, YouTube Music's radio for its last song is appended.
    pub endless: bool,
    /// A party guest: endless shows as on, but the host adds the songs.
    pub radio_off: bool,
    /// Adding a song that is already queued does nothing (a setting).
    pub no_dupes: bool,
    /// A song that fails to play is skipped (a setting), up to `fails` times in a row.
    pub skip_on_error: bool,
    /// (source id, reason) for each source that is turned off or unreachable; set by the app. Their songs stay queued but are skipped.
    pub off: Vec<(String, String)>,
    /// Stand-ins for queued songs whose source is off, by song id; `None` means no other source has it.
    alts: std::collections::HashMap<String, Option<Track>>,
    alt_job: Option<(String, Receiver<Result<Option<Track>, String>>)>,
    alt_wait: Option<Instant>,
    pub in_party: bool,
    pub party_failed: Option<(String, String)>,
    pub party_matching: Option<String>,
    resolve_matching: Option<(u64, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    fails: usize,
    /// Songs YouTube said it cannot play, this session: greyed out and skipped like ones whose source is off.
    dead: std::collections::HashSet<String>,
    /// Queue row being dragged by its handle (queue index).
    qdrag: Option<usize>,
    /// Bumped on every reorder so the rows' slide animations restart from their new places instead of replaying.
    qgen: u32,
    /// How many times a new queue has been started, so a late result can tell it has been overtaken.
    pub starts: u32,
    /// Where on the dragged row the pointer took hold (px from its top), so it follows the pointer from there.
    qgrab: f32,
    /// Recent jumps (skip, back, or a click in the queue): from, to and when, oldest first, so the queue can slide.
    qjump: Vec<(usize, usize, f64)>,
    /// Row just let go of: queue index, `qgen`, how far from its slot it was released (px) and when.
    qsettle: Option<(usize, u32, f32, f64)>,
    /// Radio lookup in flight for a seed song, and the last seed asked about (so an empty or failed one is not retried in a loop).
    more: Option<Receiver<Result<Vec<Track>, String>>>,
    seeded: String,
    /// The current song's like as the star shows it; `App` refreshes it from the loaded likes every frame.
    pub liked: bool,
    /// Like request in flight: the value it asked for, and the daemon's answer.
    like: Option<(bool, Track, Receiver<Result<(), String>>)>,
    /// A like change for `App` to mirror into the cached Liked songs page (applied the frame it happens).
    pub like_event: Option<(Track, bool)>,
    pub(crate) scroll: f32,
    pub(crate) qscroll: f32,
    /// How many lyric lines have had their glyphs rasterised ahead of the lyrics view.
    lyr_warm: usize,
    lyr_anim: LyrAnim,
    pub(crate) card_scroll: f32,
    lyr: Lyr,
    /// The other providers' lyrics for the current song, in cycling order (see `cycle_lyrics`).
    lyr_alts: Vec<Lyrics>,
    /// Lyrics arriving from the worker: the list so far (richest first) and whether it is the last.
    lyr_rx: Option<Receiver<Result<(Vec<Lyrics>, bool), String>>>,
    /// The user switched provider for this song, so later arrivals no longer replace what is shown.
    lyr_touched: bool,
    /// Ask every provider and open the richest, unless the user chose one for this song.
    pub lyr_best: bool,
    /// Provider chosen with the chevrons, by `data::song_key`.
    pub lyr_pick: std::collections::HashMap<String, String>,
    romaji: bool,
    /// Lyrics size factor (0.85 / 1 / 1.25), set from the settings.
    pub lyr_size: f32,
    shown: (PlayerView, f64),
    /// Stream of the next song, looked up while this one plays: (song id, lookup).
    ahead: Option<(String, Receiver<Result<(String, audio::StreamInfo), String>>)>,
    /// The upcoming song whose stream the engine holds to continue into, and what to show once it is playing.
    queued: Option<Queued>,
}

pub(crate) fn clock(s: f32) -> String {
    format!("{}:{:02}", s as u32 / 60, s as u32 % 60)
}

/// Fisher-Yates driven by a time-seeded xorshift64; no RNG crate needed for a queue order.
/// Songs of a queue that other devices see; a longer queue is cut here.
pub const QUEUE_MAX: usize = 600;

/// Where the shared slice of a `cur`-deep queue starts: the current song sits in the middle of the slice, so a queue
/// longer than the slice still travels with the song that is playing.
fn window_start(cur: usize) -> usize {
    cur.saturating_sub(QUEUE_MAX / 2)
}

/// FNV-1a over the shared ids, each followed by a zero so `["ab", "c"]` and `["a", "bc"]` differ. Not `DefaultHasher`:
/// this value is compared between devices and Rust releases, and only this one is the same everywhere. Never zero.
fn queue_hash<'a>(ids: impl Iterator<Item = &'a str>) -> u64 {
    ids.fold(0xcbf2_9ce4_8422_2325, |h, id| {
        id.as_bytes().iter().chain(&[0u8]).fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3))
    })
    .max(1)
}

/// Where in `ids` a jump to place `i` goes when it means the song `id`: there, or to the nearest copy if the queue has changed since.
fn jump_place<'a>(ids: impl Iterator<Item = &'a str>, i: usize, id: &str) -> Option<usize> {
    ids.enumerate().filter(|(n, s)| if id.is_empty() { *n == i } else { *s == id }).map(|(n, _)| n).min_by_key(|n| n.abs_diff(i))
}

/// A new id for a command to another device. It starts at the clock, so ids stay ahead of any seen from an earlier run.
pub(crate) fn cmd_id() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = (crate::sync::epoch_ms() as u64 * 1000).max(SEQ.load(std::sync::atomic::Ordering::Relaxed) + 1);
    SEQ.store(id, std::sync::atomic::Ordering::Relaxed);
    id
}

/// How long the speaker has to confirm a command before its frames count again.
const HOLD: Duration = Duration::from_secs(4);

/// A mirror's expectation after a command: the song, whether it plays, and where the playhead should be (seconds at epoch ms).
struct Hold {
    until: Instant,
    /// The command whose result this expects; the speaker confirms it by acknowledging this id.
    cmd: u64,
    id: Option<String>,
    playing: bool,
    pos: Option<(f32, i64)>,
}

struct Queued {
    id: String,
    vid: String,
    quality: (String, u32),
    dur: u32,
}

/// A mode changed here while mirroring, shown at once and kept until the speaker's frame carries it.
struct ModeHold {
    /// `Player::modes()` as the user left it.
    modes: u32,
    /// The command it was sent as; the speaker acknowledges it in `Now::ack`.
    cmd: u64,
    until: Instant,
}

/// A time-seeded xorshift64: `below(n)` is a number under `n`.
pub(crate) fn rng() -> impl FnMut(usize) -> usize {
    let mut x = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
    move |n| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    }
}

fn shuffle_in_place<T>(songs: &mut [T]) {
    let mut below = rng();
    for i in (1..songs.len()).rev() {
        songs.swap(i, below(i + 1));
    }
}

const NO_COPY: &str = "No other source has this song";
/// The daemon's words for a video YouTube will not serve to anyone here (`Main.kt`); trying again cannot help.
const UNAVAILABLE: &str = "This track isn't available on YouTube";

/// Blocking: the stream for a song. A Spotify song has no YouTube id until the daemon matches it.
/// `off` is set when the song's own source is turned off, holding its stand-in if one is already known.
pub fn stream(vid: &str, track: &Track, off: Option<Option<Track>>) -> Result<(String, audio::StreamInfo), String> {
    stream_with_match(vid, track, off, None, None)
}

fn stream_with_match(
    vid: &str,
    track: &Track,
    off: Option<Option<Track>>,
    known_alt: Option<Option<Track>>,
    on_match: Option<&dyn Fn()>,
) -> Result<(String, audio::StreamInfo), String> {
    if let Some(info) = crate::downloads::stream(track) {
        return Ok((vid.to_string(), info));
    }
    if let Some(known) = off {
        let m = match known {
            Some(m) => m,
            None => {
                if let Some(cb) = on_match {
                    cb();
                }
                find_copy(track, true)?.ok_or(NO_COPY)?
            }
        };
        let info = copy_stream(&m)?;
        let yt = matches!(m.source.as_str(), "youtube" | "yt");
        return Ok((if vid.is_empty() && yt { m.id } else { vid.to_string() }, info));
    }
    if track.source == "spotify" && crate::spotify::direct() {
        // The match is still wanted for lyrics and likes, but a song without one plays all the same.
        let vid = if vid.is_empty() { crate::data::youtube_match(track).unwrap_or_default() } else { vid.to_string() };
        return Ok((vid, audio::StreamInfo::spotify(&track.id, track.duration_sec)));
    }
    let vid = if vid.is_empty() { crate::data::youtube_match(track)? } else { vid.to_string() };
    let mut info: audio::StreamInfo = backend::get(&format!("/music/stream/{}", backend::enc(&vid))).or_else(|e| match track.source.as_str() {
        "youtube" if crate::party::fallback() => match known_alt {
            Some(Some(m)) => copy_stream(&m).map_err(|_| e),
            Some(None) => Err(e),
            None => {
                if let Some(cb) = on_match {
                    cb();
                }
                own_copy(track).ok_or(e)
            }
        },
        _ => Err(e),
    })?;
    if info.cache_key.is_empty() {
        info.cache_key = format!("{vid}-{}-{}", info.bitrate.unwrap_or(0), info.mime_type);
    }
    Ok((vid, info))
}

/// Blocking: the same song on one of the user's other enabled sources. `youtube` allows YouTube Music to be it.
fn find_copy(t: &Track, youtube: bool) -> Result<Option<Track>, String> {
    let path = format!(
        "/mix/match?title={}&artist={}&duration={}&spotify={}&youtube={youtube}",
        backend::enc(&t.title),
        backend::enc(&t.artists.join(", ")),
        t.duration_sec.map_or(String::new(), |d| d.to_string()),
        crate::spotify::direct(),
    );
    Ok(backend::get::<Vec<Track>>(&path)?.into_iter().next())
}

fn copy_stream(m: &Track) -> Result<audio::StreamInfo, String> {
    if m.source == "spotify" {
        return Ok(audio::StreamInfo::spotify(&m.id, m.duration_sec));
    }
    let mut info: audio::StreamInfo = backend::get(&format!("/music/stream/{}", backend::enc(&m.id)))?;
    if info.cache_key.is_empty() {
        info.cache_key = format!("{}-{}-{}", m.id, info.bitrate.unwrap_or(0), info.mime_type);
    }
    Ok(info)
}

/// A party's song that YouTube failed to play, from elsewhere. The YouTube id stays, so the room still knows it.
fn own_copy(t: &Track) -> Option<audio::StreamInfo> {
    let m = find_copy(t, false).ok()??;
    let info = copy_stream(&m).ok()?;
    eprintln!("party: “{}” is unavailable on YouTube, playing it from {}", t.title, m.source);
    Some(info)
}

impl Player {
    pub fn new(engine: audio::Engine) -> Self {
        Player { engine, touches: 0, quality: None, queue: vec![], cur: 0, from: None, party: None, qswipe: None, qclose: None, qopen: None, removed: vec![], hist: false, played: Default::default(), pushed: vec![], #[cfg(feature = "testctl")] halted: false, tab_t: f64::NEG_INFINITY, cleared: None, playing: false, remote: None, mwait: false, chase: None, mpos: (0., 0), sent: Default::default(), hold: None, mode_hold: None, queue_hold: None, pos: 0., loaded: false, scrub: false, seeks: 0, ends: 0, pending: None, req: 0, retried: false, error: None, shuffle: false, repeat: 0, endless: false, radio_off: false, no_dupes: false, skip_on_error: false, off: vec![], alts: Default::default(), alt_job: None, alt_wait: None, in_party: false, party_failed: None, party_matching: None, resolve_matching: None, fails: 0, dead: Default::default(), qdrag: None, qgen: 0, starts: 0, qgrab: 26., qjump: vec![], qsettle: None, more: None, seeded: String::new(), liked: false, like: None, like_event: None, scroll: 0., qscroll: 0., lyr_warm: 0, lyr_anim: LyrAnim::default(), card_scroll: 0., lyr: Lyr::Idle, lyr_alts: vec![], lyr_rx: None, lyr_touched: false, lyr_best: false, lyr_pick: Default::default(), romaji: false, lyr_size: 1., shown: (PlayerView::Art, f64::NEG_INFINITY), ahead: None, queued: None }
    }

    /// Drops every stored egui timestamp. A new window's `Context` restarts its clock near zero, so times taken from the
    /// old one would read as in the future and freeze the animations they drive (the queue body stuck invisible).
    pub fn reset_clock(&mut self) {
        self.shown.1 = f64::NEG_INFINITY;
        self.qjump.clear();
        self.pushed.clear();
        self.qsettle = None;
        self.lyr_anim = LyrAnim::default();
    }

    /// The jumps the queue is still sliding through, oldest first: from, to and eased progress.
    pub(crate) fn qflight(&self, now: f64) -> Vec<(usize, usize, f32)> {
        let n = self.queue.len();
        if reduced_motion() || self.qjump.last().is_none_or(|j| j.1 != self.cur) {
            return vec![];
        }
        let live = self.qjump.iter().filter(|&&(from, to, t0)| from < n && to < n && now - t0 < QSLIDE);
        live.map(|&(from, to, t0)| (from, to, ease_out_soft(((now - t0) / QSLIDE) as f32))).collect()
    }

    pub fn song(&self) -> Option<&Song> {
        self.queue.get(self.cur)
    }

    /// Sends the speaker a command when mirroring; true if it did.
    fn ask(&self, op: &str, arg: f64) -> bool {
        let Some(to) = &self.remote else { return false };
        let id = cmd_id();
        self.sent.set(id);
        let track = if op == "jump" { self.queue.get(arg as usize).map(|s| s.id.clone()).unwrap_or_default() } else { String::new() };
        crate::sync::send_msg(crate::sync::Msg::Cmd { to: to.clone(), op: op.into(), arg, id, track, queue: vec![] });
        true
    }

    /// Mirror mode: tells the speaker what now comes after the current song, once it has been edited here.
    fn send_upcoming(&mut self) {
        let (Some(to), Some(at)) = (&self.remote, self.song()) else { return };
        let (id, track) = (cmd_id(), at.id.clone());
        let queue = self.queue[self.cur + 1..].iter().map(Song::track).collect();
        crate::sync::send_msg(crate::sync::Msg::Cmd { to: to.clone(), op: "queue".into(), arg: 0., id, track, queue });
        self.queue_hold = Some((Instant::now() + HOLD, id));
    }

    /// Another device's edit of the songs after `after`. Songs past the shared slice, which it never saw, stay.
    pub fn apply_upcoming(&mut self, after: &str, tracks: &[Track]) {
        let Some(now) = self.song().map(|s| s.id.clone()) else { return };
        // A song or more may have gone by since it was sent: those are no longer upcoming.
        let tracks = if now == after {
            tracks
        } else {
            let Some(i) = tracks.iter().position(|t| t.id == now) else { return };
            &tracks[i + 1..]
        };
        self.touches = self.touches.wrapping_add(1);
        let mut old = self.queue.split_off(self.cur + 1);
        let beyond = old.split_off((self.slice_start() + QUEUE_MAX).saturating_sub(self.cur + 1).min(old.len()));
        for t in tracks {
            let song = old.iter().position(|s| s.id == t.id).map_or_else(|| song_of(t), |i| old.remove(i));
            self.queue.push(song);
        }
        self.queue.extend(beyond);
        self.qjump.clear();
        self.qgen += 1;
    }

    /// Where this queue's shared slice starts; see `window_start`.
    fn slice_start(&self) -> usize {
        window_start(self.cur)
    }

    /// Hash of the songs the shared slice holds: what the devices compare to know they hold the same queue.
    pub fn queue_key(&self) -> u64 {
        queue_hash(self.queue.iter().skip(self.slice_start()).take(QUEUE_MAX).map(|s| s.id.as_str()))
    }

    /// The songs a device shares of its queue: all of it, or the slice around the current one when it is longer.
    pub fn shared_queue(&self) -> Vec<Track> {
        self.queue.iter().skip(self.slice_start()).take(QUEUE_MAX).map(Song::track).collect()
    }

    /// The current song's index inside `shared_queue`, which is what goes on the wire.
    pub fn shared_index(&self) -> usize {
        self.cur - self.slice_start()
    }

    /// Plays the song `id` that another device tapped at place `i` of the slice it was sent.
    pub fn jump_shared(&mut self, ctx: &egui::Context, i: usize, id: &str) {
        if let Some(i) = jump_place(self.queue.iter().map(|s| s.id.as_str()), self.slice_start() + i, id) {
            self.play_index(ctx, i);
        }
    }

    /// The device this song came from plays on until it is loaded here: start where that has got to, not where it was.
    pub fn catch_up(&mut self, pos: f32, at_ms: i64) {
        self.chase = self.pending.is_some().then_some((pos, at_ms));
    }

    /// Follows `dev`'s playback: its queue, playhead and modes replace what is here, and local audio stops. A frame without a
    /// queue (`n.qkey` says it is unchanged) keeps the queue held here; false if that is not the queue the speaker means.
    pub fn mirror(&mut self, ctx: &egui::Context, dev: &str, n: &crate::sync::Now) -> bool {
        let edited = self.queue_hold.is_some_and(|(until, cmd)| until > Instant::now() && n.ack < cmd);
        if !edited && n.queue.is_empty() && n.qkey != self.queue_key() {
            return false;
        }
        if let Some(h) = self.hold.take().filter(|h| h.until > Instant::now()) {
            let now = crate::sync::epoch_ms();
            let at = crate::remote::extrapolate(n.pos_ms as f32 / 1000., n.at_ms, now, n.running());
            let agrees = n.track.as_ref().map(|t| &t.id) == h.id.as_ref()
                && n.playing == h.playing
                && h.pos.is_none_or(|(p, t)| (at - crate::remote::extrapolate(p, t, now, n.running())).abs() < 3.);
            // The speaker has not caught up with the command yet: keep what the user already sees. One that never acknowledges
            // (an older version) is trusted again once its frames agree or the hold runs out.
            if n.ack < h.cmd && !agrees {
                self.hold = Some(h);
                return true;
            }
        }
        if self.remote.is_none() {
            self.retire(ctx, None);
            self.engine.stop();
            self.engine.pause();
            (self.pending, self.queued, self.ahead, self.loaded, self.quality) = (None, None, None, false, None);
            self.req += 1;
        }
        self.remote = Some(dev.into());
        let was = self.song().map(|s| s.id.clone());
        if !edited && !n.queue.is_empty() {
            self.queue = n.queue.iter().map(song_of).collect();
        }
        self.from = n.from.clone();
        let cur = n.cur_index.min(self.queue.len().saturating_sub(1));
        if self.queue.get(cur).map(|s| &s.id) != was.as_ref() {
            self.enter(ctx, cur);
        }
        self.cur = cur;
        (self.playing, self.mwait) = (n.playing, n.loading);
        // A mode changed here shows at once: an older frame from the speaker must not flip it back before its answer lands.
        let shown = n.shuffle as u32 | (n.repeat.min(2) as u32) << 1 | (n.endless as u32) << 3;
        let held = self.mode_hold.as_ref().filter(|h| h.until > Instant::now() && n.ack < h.cmd).map(|h| h.modes);
        if held.is_none_or(|m| m == shown) {
            self.mode_hold = None;
            self.set_modes(shown);
        }
        self.mpos = (n.pos_ms as f32 / 1000., n.at_ms);
        self.pos = self.mirror_pos();
        true
    }

    /// Records what a command just changed here, for `mirror` to hold until the speaker reports the same.
    fn optimistic(&mut self, pos: Option<f32>) {
        self.hold = Some(Hold { until: Instant::now() + HOLD, cmd: self.sent.get(), id: self.song().map(|s| s.id.clone()), playing: self.playing, pos: pos.map(|p| (p, crate::sync::epoch_ms())) });
    }

    /// Mirror mode: shows queue item `i` playing from the start while the speaker is still being asked to go there.
    fn mirror_step(&mut self, ctx: &egui::Context, i: usize) {
        if i >= self.queue.len() {
            return;
        }
        self.enter(ctx, i);
        // The speaker says when it has sound.
        (self.playing, self.mwait) = (true, true);
        self.pos = 0.;
        self.mpos = (0., crate::sync::epoch_ms());
        self.optimistic(Some(0.));
    }

    fn mirror_pos(&self) -> f32 {
        let at = crate::remote::extrapolate(self.mpos.0, self.mpos.1, crate::sync::epoch_ms(), self.playing && !self.mwait);
        let d = self.dur();
        if d > 0. { at.min(d) } else { at }
    }

    /// Stops mirroring and keeps the queue, paused, at the last known playhead.
    pub fn leave_remote(&mut self) {
        self.hold = None;
        self.mode_hold = None;
        self.queue_hold = None;
        self.mwait = false;
        if self.remote.take().is_some() {
            self.playing = false;
        }
    }

    /// Mirror mode's way out for a new queue started here.
    fn unmirror(&mut self) {
        self.remote = None;
        self.playing = false;
        self.mwait = false;
        // The hold describes a command sent to the speaker; nothing is answering it any more.
        self.hold = None;
        self.mode_hold = None;
        self.queue_hold = None;
    }

    /// Becomes the speaker again from the mirrored song and playhead, without asking the other device.
    pub fn resume_here(&mut self, ctx: &egui::Context) {
        let (at, was) = (self.mirror_pos(), self.playing);
        self.leave_remote();
        if self.song().is_some() {
            self.play_at(ctx, self.cur, at);
            if !was {
                self.toggle(ctx);
            }
        }
    }

    /// Plays the `n`th song after the current one (1 is the next).
    pub fn play_upcoming(&mut self, ctx: &egui::Context, n: usize) {
        self.play_index(ctx, self.cur + n);
    }

    /// The current song's lyrics, or why there are none (and whether they are still loading).
    pub fn lyrics_now(&self) -> Result<&crate::backend::Lyrics, (&'static str, bool)> {
        match &self.lyr {
            Lyr::Done(Some(l)) if !l.lines.is_empty() => Ok(l),
            Lyr::Done(_) => Err(("No lyrics for this song", false)),
            Lyr::Failed(_) => Err(("Lyrics unavailable", false)),
            _ => Err(("Loading lyrics", true)),
        }
    }

    /// Position of the current song in the queue.
    pub fn cur_index(&self) -> usize {
        self.cur
    }

    /// The next song that can play: songs from a source that is turned off stay queued but are passed over.
    #[cfg(feature = "testctl")]
    pub fn dump(&self) -> String {
        let ids = |it: Vec<&str>| it.join(",");
        format!("cur={} ids={} played={}", self.cur, ids(self.queue.iter().map(|s| s.id.as_str()).collect()), ids(self.played.iter().map(|s| s.id.as_str()).collect()))
    }

    /// There is no audio in the end-to-end runs: a song counts as heard as soon as it is current.
    #[cfg(feature = "testctl")]
    pub fn test_sound(&mut self) {
        self.engine.pause();
        (self.pending, self.loaded, self.playing) = (None, true, true);
    }

    #[cfg(feature = "testctl")]
    pub fn test_loaded(&mut self) {
        self.loaded = !self.halted && self.song().is_some();
    }

    /// Saves and reloads the queue and the log the way a restart would.
    #[cfg(feature = "testctl")]
    pub fn test_roundtrip(&mut self) {
        let ((q, cur), played) = (self.snapshot(), self.played_tracks());
        self.queue.clear();
        self.played.clear();
        self.restore(&q, cur, 0.);
        self.restore_played(&played);
    }

    pub fn next_song(&self) -> Option<&Song> {
        self.queue.iter().skip(self.cur + 1).find(|s| self.off_of(s).is_none())
    }

    /// Why `s` cannot play, if so: YouTube refused it, or its source is off and no other source has it. Until that is known it counts as playable.
    pub fn off_of(&self, s: &Song) -> Option<&str> {
        if self.dead.contains(&s.id) {
            return Some(UNAVAILABLE);
        }
        self.source_off(s).filter(|_| matches!(self.alts.get(&s.id), Some(None)))
    }

    fn source_off(&self, s: &Song) -> Option<&str> {
        self.off.iter().find(|(o, _)| o == s.source()).map(|(_, r)| r.as_str())
    }

    /// What `stream` needs to know about `s`'s source being off.
    fn off_copy(&self, s: &Song) -> Option<Option<Track>> {
        self.source_off(s).map(|_| self.alts.get(&s.id).cloned().flatten())
    }

    /// Ids of the sources the queue's songs come from.
    /// The loaded stream's quality as (icon, text), for under the transport.
    pub fn quality_label(&self) -> Option<(&'static str, String)> {
        let song = self.song()?;
        let (codec, kbps) = self.quality.as_ref()?;
        let (ic, tier) = if *kbps >= 256 { (icon!("aqh"), "High") } else { (icon!("aqs"), "Standard") };
        let label = if *kbps == 0 { codec.clone() } else { format!("{tier} · {codec} · {kbps} kbps") };
        // A Spotify song playing its match says where the audio is really from (only the direct stream is Vorbis).
        Some((ic, if codec != "VORBIS" && song.source() == "spotify" { format!("From YouTube Music · {label}") } else { label }))
    }

    pub fn queued_sources(&self) -> std::collections::BTreeSet<String> {
        let mut ids = std::collections::BTreeSet::new();
        for s in &self.queue {
            if !ids.contains(s.source()) {
                ids.insert(s.source().to_string());
            }
        }
        ids
    }

    /// Which sources can play changed: everything looked up against the old set is stale.
    pub fn set_off(&mut self, ctx: &egui::Context, off: Vec<(String, String)>) {
        if self.off != off {
            self.off = off;
            self.alts.clear();
            self.alt_job = None;
            self.alt_wait = None;
            self.ahead = None;
            if self.queued.take().is_some() {
                self.engine.clear_next();
            }
            // A song stalled on a server that went away carries on from a stand-in.
            if self.playing && self.buffering() && self.song().is_some_and(|s| self.source_off(s).is_some()) {
                self.resolve(ctx, self.pos);
            }
        }
    }

    /// Looks up stand-ins for queued songs whose source is off (and upcoming party tracks when party fallback is enabled), one at a time.
    fn match_off(&mut self, ctx: &egui::Context) {
        if let Some((id, rx)) = &self.alt_job {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Ok(found)) => {
                    self.alts.insert(id.clone(), found);
                }
                // ponytail: a failing lookup holds up the ones behind it; track retries per song if that bites.
                _ => self.alt_wait = Some(Instant::now()),
            }
            self.alt_job = None;
        }
        let want_party = self.in_party && (!self.off.is_empty() || crate::party::fallback());
        if (self.off.is_empty() && !want_party) || self.alt_wait.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        let at = self.cur.min(self.queue.len());
        let picked = self.queue[at..]
            .iter()
            .chain(&self.queue[..at])
            .find(|s| self.source_off(s).is_some() && !self.alts.contains_key(&s.id))
            .map(|s| (s, true))
            .or_else(|| {
                want_party
                    .then(|| self.queue.iter().skip(at + 1).take(2).find(|s| !self.alts.contains_key(&s.id)).map(|s| (s, self.source_off(s).is_some())))
                    .flatten()
            });
        let Some((s, allow_yt)) = picked else { return };
        let (id, track) = (s.id.clone(), s.track());
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(find_copy(&track, allow_yt));
            ctx.request_repaint();
        });
        self.alt_job = Some((id, rx));
    }

    /// True when the engine holds the current song's stream.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// The current song could sound the moment it is told to play.
    pub fn primed(&self) -> bool {
        self.loaded && self.engine.primed()
    }

    /// Fills in what a bare track (a party's or a restored queue's: title, artist and maybe a thumbnail) lacks from a full lookup of the same song.
    pub fn fill_track(&mut self, t: &Track) {
        for s in &mut self.queue {
            if s.vid != t.id {
                continue;
            }
            if t.thumbnail.is_some() {
                s.thumbnail = t.thumbnail.clone();
            }
            if s.album.is_empty() {
                s.album = t.album.clone().unwrap_or_default();
            }
            s.artist_id = s.artist_id.take().or_else(|| t.artist_id.clone());
            s.album_id = s.album_id.take().or_else(|| t.album_id.clone());
            if s.artist_ids.len() != s.artists.len() && t.artist_ids.len() == s.artists.len() {
                s.artist_ids = t.artist_ids.clone();
            }
        }
    }

    /// The current song, with up to `before` songs behind it and `after` ahead.
    pub fn window(&self, before: usize, after: usize) -> (&[Song], Option<&Song>, &[Song]) {
        let n = self.queue.len();
        let at = self.cur.min(n);
        (&self.queue[at.saturating_sub(before)..at], self.queue.get(self.cur), &self.queue[(self.cur + 1).min(n)..(self.cur + 1 + after).min(n)])
    }

    /// Puts the first `window` upcoming songs in the order of `ids`, dropping those left out; songs beyond it stay.
    pub fn reorder_upcoming(&mut self, ids: &[String], window: usize) {
        if self.remote.is_some() {
            return;
        }
        let from = (self.cur + 1).min(self.queue.len());
        let to = (from + window).min(self.queue.len());
        let mut old: Vec<Song> = self.queue.drain(from..to).collect();
        let kept: Vec<Song> = ids.iter().filter_map(|id| old.iter().position(|s| &s.id == id).map(|i| old.remove(i))).collect();
        self.queue.splice(from..from, kept);
        self.qgen += 1;
    }

    /// Queue index of the first upcoming song with this id.
    pub fn upcoming_index(&self, id: &str) -> Option<usize> {
        (self.cur + 1..self.queue.len()).find(|&i| self.queue[i].id == id)
    }

    /// The page whose queue is playing, also during a song queued by hand; none once endless mode has taken over, or
    /// during a song someone else put in a party's queue.
    pub fn playing_from(&self) -> Option<&Origin> {
        let me = self.party.as_ref().map(|p| p.0.as_str());
        self.song().filter(|s| of_page(s.auto, &s.added_by, me)).and(self.from.as_ref())
    }

    /// What the player's top row says, and where tapping it goes.
    pub fn from_label(&self) -> Option<(&'static str, String, FromTap)> {
        let s = self.song()?;
        if let Some((_, party)) = &self.party {
            return Some(("LISTENING TOGETHER", party.clone(), FromTap::Party));
        }
        let page = self.from.as_ref().map(|o| if o.opens() { FromTap::Origin } else { FromTap::Nothing });
        if s.auto {
            let after = self.from.as_ref().map_or_else(|| "similar songs".to_string(), |o| format!("after {}", o.title));
            return Some(("AUTOPLAY", after, page.unwrap_or(FromTap::Nothing)));
        }
        if s.added {
            return Some(("PLAYING FROM", "your queue".into(), FromTap::Nothing));
        }
        self.from.as_ref().map(|o| ("PLAYING FROM", o.title.clone(), page.unwrap_or(FromTap::Nothing)))
    }

    /// `play_tracks` from `at` seconds into the song, optionally left paused.
    pub fn play_from(&mut self, ctx: &egui::Context, tracks: &[Track], start: usize, at: f32, paused: bool, from: Option<Origin>) {
        if start >= tracks.len() {
            return;
        }
        self.unmirror();
        self.starts += 1;
        self.retire(ctx, tracks.get(start).map(|t| t.id.clone()));
        self.queue = tracks.iter().map(song_of).collect();
        self.removed.clear();
        self.from = from;
        self.play_at(ctx, start, at);
        self.qjump.clear();
        if paused && self.playing {
            self.toggle(ctx);
        }
    }

    /// How many songs are queued after the current one.
    pub fn left(&self) -> usize {
        self.queue.len().saturating_sub(self.cur + 1)
    }

    /// Adds songs at the end as autoplay ones: songs the user queues by hand still go ahead of them.
    pub fn append_auto(&mut self, tracks: &[Track]) {
        self.queue.extend(tracks.iter().map(|t| Song { auto: true, ..song_of(t) }));
    }

    /// The `n`th song after the current one.
    pub fn upcoming(&self, n: usize) -> Option<Track> {
        self.track_at(self.cur + n)
    }

    pub fn track_at(&self, i: usize) -> Option<Track> {
        self.queue.get(i).map(Song::track)
    }

    /// Adds `tracks` right after the current song (`next`) or at the end of the queued songs; with an empty queue they start playing.
    pub fn enqueue(&mut self, ctx: &egui::Context, tracks: &[Track], next: bool) {
        self.touches = self.touches.wrapping_add(1);
        if self.queue.is_empty() {
            return self.play_tracks(ctx, tracks, 0, false, None);
        }
        // Without duplicates, "play next" moves an already queued copy up instead of doing nothing.
        if next && self.no_dupes {
            for i in (self.cur + 1..self.queue.len()).rev() {
                if tracks.iter().any(|t| t.id == self.queue[i].id) {
                    self.remove_at(i);
                }
            }
        }
        let fresh: Vec<Song> = tracks.iter().filter(|t| !self.no_dupes || !self.queue[self.cur.min(self.queue.len())..].iter().any(|s| s.id == t.id)).map(|t| Song { added: true, added_by: self.party.as_ref().map_or_else(String::new, |p| p.0.clone()), ..song_of(t) }).collect();
        // "Add to queue" goes ahead of endless mode's songs, which stay last.
        let at = if next { self.cur + 1 } else { (self.cur + 1..self.queue.len()).find(|&i| self.queue[i].auto).unwrap_or(self.queue.len()) };
        self.queue.splice(at..at, fresh);
        self.send_upcoming();
    }

    /// [`Self::remove_at`] by hand: a toast offers it back.
    pub fn remove_with_undo(&mut self, i: usize) {
        let Some(song) = self.queue.get(i).filter(|_| i > self.cur).cloned() else { return };
        // The order as it was before anything was taken out, so songs undone in any order find their places.
        let mut order: Vec<&str> = self.queue[self.cur..].iter().map(|s| s.id.as_str()).collect();
        for (ahead, gone) in self.removed.iter().rev() {
            order.insert(restore_at(&order, ahead), &gone.id);
        }
        let ahead: Vec<String> = order.iter().take_while(|id| **id != song.id).map(|id| id.to_string()).collect();
        let what = format!("Removed {}", short(&song.title));
        // Taken off again on redo it is a new removal; the step follows it by the song.
        let id = song.id.clone();
        let n = crate::undo::did(what.clone(), move |app, _, again| {
            let pl = &mut app.pl;
            if again {
                return pl.upcoming_index(&id).map(|i| pl.remove_with_undo(i)).is_some();
            }
            pl.restore_removed(&id)
        });
        if n > 0 {
            crate::toast::undo(what, move || crate::undo::press(n));
        }
        self.removed.push((ahead, song));
        if self.removed.len() > 50 {
            self.removed.remove(0);
        }
        self.cleared = None;
        self.remove_at(i);
    }

    /// Puts the song `id`, the last one removed by hand with that id, back where it was.
    fn restore_removed(&mut self, id: &str) -> bool {
        let Some(k) = self.removed.iter().rposition(|r| r.1.id == id).filter(|_| !self.queue.is_empty()) else { return false };
        let (ahead, song) = self.removed.remove(k);
        let next: Vec<&str> = self.queue[self.cur..].iter().map(|s| s.id.as_str()).collect();
        let at = self.cur + restore_at(&next, &ahead);
        self.queue.insert(at, song);
        (self.qopen, self.qclose) = (Some((at, None)), None);
        self.queue_changed();
        true
    }

    fn queue_changed(&mut self) {
        self.qgen += 1;
        self.touches = self.touches.wrapping_add(1);
        self.send_upcoming();
    }

    /// Runs a change of the upcoming songs' order, or one that adds to them, and notes it for undo as `what`.
    pub fn noted(&mut self, what: String, change: impl FnOnce(&mut Self)) {
        let ids = |pl: &Self| pl.queue.iter().skip(pl.cur + 1).map(|s| s.id.clone()).collect::<Vec<_>>();
        let was = ids(self);
        let song = self.song().map(|s| s.id.clone());
        change(self);
        let now = ids(self);
        if was == now || song.is_none() || song != self.song().map(|s| s.id.clone()) {
            return;
        }
        let added: Vec<Song> = self.queue[self.cur + 1..].iter().filter(|s| !was.contains(&s.id)).cloned().collect();
        crate::undo::did(what, move |app, _, again| {
            let pl = &mut app.pl;
            if pl.remote.is_some() || pl.queue.is_empty() {
                return false;
            }
            if again {
                pl.queue.extend(added.iter().cloned());
            }
            // Songs already played, and any added since, are left as they are.
            let (want, other) = if again { (&now, &was) } else { (&was, &now) };
            let from = pl.cur + 1;
            let mut old: Vec<Song> = pl.queue.drain(from.min(pl.queue.len())..).collect();
            let mut new: Vec<Song> = want.iter().filter_map(|id| old.iter().position(|s| &s.id == id).map(|i| old.remove(i))).collect();
            new.extend(old.into_iter().filter(|s| !other.contains(&s.id)));
            pl.queue.extend(new);
            pl.queue_changed();
            true
        });
    }

    /// Drops queue item `i`; the current song is not removable.
    pub fn remove_at(&mut self, i: usize) {
        self.touches = self.touches.wrapping_add(1);
        if i != self.cur && i < self.queue.len() {
            self.qjump.clear();
            self.queue.remove(i);
            if i < self.cur {
                self.cur -= 1;
            } else {
                self.qclose = Some((i, None));
            }
            self.send_upcoming();
        }
    }

    /// Moves upcoming song `from` to index `to`. A song placed by hand counts as queued, so it stays ahead of endless mode's.
    pub fn move_to(&mut self, from: usize, to: usize) {
        self.touches = self.touches.wrapping_add(1);
        let n = self.queue.len();
        if from != to && from > self.cur && to > self.cur && from < n && to < n {
            let mut s = self.queue.remove(from);
            s.auto = false;
            self.queue.insert(to, s);
            self.queue[self.cur + 1..].sort_by_key(|s| s.auto);
            self.qgen += 1;
            self.send_upcoming();
        }
    }

    /// Replaces every song after the current one (a party's shared queue).
    pub fn set_upcoming(&mut self, tracks: &[Track]) {
        if self.remote.is_some() {
            return;
        }
        if !self.queue.is_empty() {
            self.queue.truncate(self.cur + 1);
            self.queue.extend(tracks.iter().map(song_of));
            self.qgen += 1;
        }
    }

    /// Drops every song after the current one.
    pub fn clear_upcoming(&mut self) {
        self.touches = self.touches.wrapping_add(1);
        // Also stops a library shuffle still adding songs.
        self.starts += 1;
        if self.cur + 1 < self.queue.len() {
            let id = self.song().map(|s| s.id.clone());
            let tail = self.queue.split_off(self.cur + 1);
            if let Some(id) = &id {
                let (id, tail) = (id.clone(), tail.clone());
                crate::undo::did("Cleared the queue", move |app, _, again| {
                    let pl = &mut app.pl;
                    if pl.song().is_none_or(|s| s.id != id) {
                        return false;
                    }
                    pl.queue.truncate(pl.cur + 1);
                    if !again {
                        pl.queue.extend(tail.iter().cloned());
                    }
                    pl.cleared = None;
                    pl.queue_changed();
                    true
                });
            }
            self.cleared = id.map(|id| (id, tail));
            self.send_upcoming();
        }
    }

    /// Whether the last clear can still be undone: only while the song it followed is playing.
    pub fn can_undo(&self) -> bool {
        self.cleared.as_ref().is_some_and(|(id, _)| self.song().is_some_and(|s| &s.id == id))
    }

    pub fn undo_clear(&mut self) {
        if let Some((_, tail)) = self.cleared.take().filter(|_| self.can_undo()) {
            self.queue.truncate(self.cur + 1);
            self.queue.extend(tail);
            self.qgen += 1;
            self.send_upcoming();
        }
    }

    /// Moves queue item `i` to play right after the current song.
    pub fn move_next(&mut self, i: usize) {
        self.touches = self.touches.wrapping_add(1);
        if i > self.cur + 1 && i < self.queue.len() {
            let s = self.queue.remove(i);
            self.queue.insert(self.cur + 1, s);
            self.send_upcoming();
        }
    }

    pub fn play_index(&mut self, ctx: &egui::Context, i: usize) {
        self.touches = self.touches.wrapping_add(1);
        if self.ask("jump", i as f64) {
            return self.mirror_step(ctx, i);
        }
        if i < self.queue.len() {
            self.play_at(ctx, i, 0.);
        }
    }

    /// Length in seconds: the engine's once a stream is loaded, else the track's own.
    pub fn dur(&self) -> f32 {
        let meta = self.song().map_or(0, |s| s.dur) as f32;
        if self.loaded { self.engine.duration().filter(|d| *d > 0.).unwrap_or(meta) } else { meta }
    }

    pub fn frac(&self) -> f32 {
        let d = self.dur();
        if d > 0. { (self.pos / d).clamp(0., 1.) } else { 0. }
    }

    /// Whether `t` is the song loaded now.
    pub fn is_current(&self, t: &Track) -> bool {
        !t.id.is_empty() && self.song().is_some_and(|s| s.id == t.id)
    }

    /// Replaces the queue with `tracks` and starts it at `start`; `shuffle` shuffles it and starts from the top.
    pub fn play_tracks(&mut self, ctx: &egui::Context, tracks: &[Track], start: usize, shuffle: bool, from: Option<Origin>) {
        self.touches = self.touches.wrapping_add(1);
        let mut songs: Vec<Song> = tracks.iter().map(song_of).collect();
        if let (Some(_), Some((me, _))) = (&from, &self.party) {
            songs.iter_mut().for_each(|s| s.added_by = me.clone());
        }
        if songs.is_empty() {
            return;
        }
        let start = if shuffle {
            shuffle_in_place(&mut songs);
            0
        } else {
            start
        };
        // A mirror does not play: the speaker takes the new queue and this device keeps following it.
        if let Some(to) = self.remote.clone() {
            if start >= songs.len() {
                return;
            }
            let first = window_start(start);
            let queue: Vec<Track> = songs.iter().skip(first).take(QUEUE_MAX).map(Song::track).collect();
            let now = crate::sync::Now {
                track: Some(songs[start].track()),
                queue,
                cur_index: start - first,
                playing: true,
                pos_ms: 0,
                at_ms: crate::sync::epoch_ms(),
                volume: 0.,
                shuffle: self.shuffle,
                repeat: self.repeat,
                endless: self.endless,
                qkey: 0,
                ack: cmd_id(),
                heard: None,
                started_ms: 0,
                loading: false,
                sent_ms: 0,
                party: String::new(),
                from: from.clone(),
            };
            self.from = from;
            self.sent.set(now.ack);
            // Shown at once; the speaker's frames take over when it has it.
            self.queue = now.queue.iter().map(song_of).collect();
            let at = now.cur_index;
            crate::sync::send_msg(crate::sync::Msg::Transfer { to, now, from: crate::sync::device() });
            self.mirror_step(ctx, at);
            self.qjump.clear();
            return;
        }
        self.unmirror();
        self.starts += 1;
        self.retire(ctx, songs.get(start).map(|s| s.id.clone()));
        self.queue = songs;
        self.removed.clear();
        self.from = from;
        // A song picked by hand is asked for again.
        if let Some(s) = self.queue.get(start) {
            self.dead.remove(&s.id);
        }
        self.play_at(ctx, start, 0.);
        self.qjump.clear();
    }

    /// Plays queue item `idx` from `at` seconds. The stream is looked up on a worker; `tick` loads it when it arrives.
    fn play_at(&mut self, ctx: &egui::Context, idx: usize, at: f32) {
        if let Some(why) = self.queue.get(idx).and_then(|s| self.off_of(s)).map(str::to_string) {
            return crate::toast::info(why);
        }
        self.enter(ctx, idx);
        self.resolve(ctx, at);
    }

    /// Logs the song being left as played if its stream loaded (one that never started was not heard). `next` is the song
    /// taking over when the queue is about to be replaced: the same song again is a reload, not a second play.
    fn retire(&mut self, ctx: &egui::Context, next: Option<String>) {
        // A mirror hears nothing itself; the speaker keeps the history.
        if !self.loaded || self.remote.is_some() {
            return;
        }
        if let Some(s) = self.queue.get(self.cur).filter(|s| next.as_ref() != Some(&s.id)) {
            self.played.push_front(s.clone());
            self.played.truncate(PLAYED_MAX);
            self.pushed.insert(0, ctx.input(|i| i.time));
            self.pushed.truncate(8);
        }
        // The queue may be replaced next, so this song must not be logged again by `enter`.
        if next.is_some() {
            self.loaded = false;
        }
    }

    /// Makes queue item `idx` the current song and resets what belongs to the previous one.
    fn enter(&mut self, ctx: &egui::Context, idx: usize) {
        self.chase = None;
        self.retire(ctx, None);
        if self.queue.get(idx).map(|s| &s.id) != self.song().map(|s| &s.id) {
            self.liked = false;
            self.like = None;
        }
        let now = ctx.input(|i| i.time);
        if self.cur.abs_diff(idx) > 8 {
            self.qjump.clear();
        } else if self.cur != idx {
            self.qjump.retain(|j| now - j.2 < QSLIDE);
            self.qjump.push((self.cur, idx, now));
        }
        self.cur = idx;
        self.scroll = 0.;
        self.qscroll = 0.;
        self.lyr_anim = LyrAnim::default();
        self.lyr = Lyr::Idle;
        self.retried = false;
        self.error = None;
        self.party_failed = None;
        self.party_matching = None;
        self.resolve_matching = None;
    }

    fn resolve(&mut self, ctx: &egui::Context, at: f32) {
        let Some(s) = self.song() else { return };
        let (idx, id, vid, track, off, known_alt) = (self.cur, s.id.clone(), s.vid.clone(), s.track(), self.off_copy(s), self.alts.get(&s.id).cloned());
        let ahead = match &self.ahead {
            Some((a, _)) if *a == id => self.ahead.take().map(|(_, rx)| rx),
            _ => None,
        };
        self.req += 1;
        let req = self.req;
        #[cfg(feature = "testctl")]
        {
            self.halted = false;
        }
        self.queued = None;
        self.engine.stop();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.engine.warm();
        self.loaded = false;
        self.playing = true;
        self.pos = at;
        self.party_failed = None;
        self.party_matching = None;
        let matching = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.resolve_matching = Some((req, matching.clone()));
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let notify = || {
                matching.store(true, std::sync::atomic::Ordering::Relaxed);
                ctx.request_repaint();
            };
            // A failed look-ahead gets a fresh try.
            let r = ahead.and_then(|rx| rx.recv().ok()).filter(Result::is_ok).unwrap_or_else(|| stream_with_match(&vid, &track, off, known_alt, Some(&notify)));
            let _ = tx.send((idx, req, r));
            ctx.request_repaint();
        });
        self.pending = Some(rx);
    }

    pub fn retry_current(&mut self, ctx: &egui::Context) {
        self.party_failed = None;
        self.error = None;
        self.retried = false;
        if let Some(id) = self.song().map(|s| s.id.clone()) {
            self.alts.remove(&id);
            self.dead.remove(&id);
        }
        if self.song().is_some() {
            self.resolve(ctx, self.pos);
        }
    }

    /// Starts looking up the next song's stream so skipping to it does not wait on the daemon.
    fn look_ahead(&mut self) {
        let Some(s) = self.next_song() else { return };
        if self.ahead.as_ref().is_some_and(|(id, _)| *id == s.id) {
            return;
        }
        let (id, vid, track, off, known_alt) = (s.id.clone(), s.vid.clone(), s.track(), self.off_copy(s), self.alts.get(&s.id).cloned());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(stream_with_match(&vid, &track, off, known_alt, None));
        });
        self.ahead = Some((id, rx));
    }

    /// Hands the engine the next song's stream once the look-ahead has it, so playback continues into it without a gap,
    /// and takes it back when the queue (or repeat) no longer agrees.
    fn chain_next(&mut self) {
        let want = self.next_song().filter(|_| self.repeat != 2).map(|s| s.id.clone());
        if self.queued.as_ref().map(|q| &q.id) != want.as_ref() && self.queued.take().is_some() {
            self.engine.clear_next();
        }
        let Some(id) = want.filter(|_| self.queued.is_none()) else { return };
        let Some(res) = self.ahead.as_ref().filter(|(a, _)| *a == id).and_then(|(_, rx)| rx.try_recv().ok()) else { return };
        if res.as_ref().is_err_and(|e| e == UNAVAILABLE) {
            self.dead.insert(id.clone());
        }
        if let Ok((vid, info)) = &res {
            self.engine.queue_next(info.clone());
            self.queued = Some(Queued { id: id.clone(), vid: vid.clone(), quality: (codec_name(&info.mime_type), info.bitrate.map_or(0, |b| b / 1000)), dur: info.duration_sec.unwrap_or(0) });
        }
        // Put the result back for `resolve`, in case the song is skipped to by hand before it plays on its own.
        let (tx, rx) = channel();
        let _ = tx.send(res);
        self.ahead = Some((id, rx));
    }

    /// Queue index a skip in `dir` lands on (negative: next, positive: the song before); `None` past either end.
    pub fn neighbour(&self, dir: f32) -> Option<usize> {
        self.neighbour_step(if dir < 0. { 1 } else { -1 })
    }

    /// Queue index `steps` playable songs from `self.cur` (positive: forward, negative: backward, 0: `self.cur`).
    pub fn neighbour_step(&self, steps: isize) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        let mut idx = self.cur;
        let playable = |i: &usize| self.off_of(&self.queue[*i]).is_none();
        if steps > 0 {
            for _ in 0..steps {
                idx = (idx + 1..self.queue.len())
                    .find(playable)
                    .or_else(|| (self.repeat == 1).then(|| (0..self.queue.len()).find(playable)).flatten())?;
            }
        } else if steps < 0 {
            for _ in 0..-steps {
                idx = (0..idx).rev().find(playable)?;
            }
        }
        Some(idx)
    }

    /// A track swipe landed on queue item `i`. It already showed the song arriving, so the queue does not fly it in again.
    pub fn swipe_to(&mut self, ctx: &egui::Context, i: usize) {
        self.touches = self.touches.wrapping_add(1);
        if self.ask("jump", i as f64) {
            self.mirror_step(ctx, i);
            self.qjump.clear();
            return;
        }
        self.play_at(ctx, i, 0.);
        self.qjump.clear();
    }

    /// `next` for the player's own doing (a song ended or failed), which is not the user playing with the controls.
    fn auto_next(&mut self, ctx: &egui::Context) {
        let t = self.touches;
        self.next(ctx);
        self.touches = t;
    }

    pub fn next(&mut self, ctx: &egui::Context) {
        self.touches = self.touches.wrapping_add(1);
        if self.ask("next", 0.) {
            if let Some(i) = self.neighbour(-1.) {
                self.mirror_step(ctx, i);
            }
            return;
        }
        match self.neighbour(-1.) {
            Some(i) => {
                let skipped = i.saturating_sub(self.cur + 1);
                if skipped > 0 {
                    crate::toast::info(format!("Skipped {skipped} song{} that can't play right now", if skipped == 1 { "" } else { "s" }));
                }
                self.play_at(ctx, i, 0.);
            }
            None => self.halt(ctx),
        }
    }

    pub fn prev(&mut self, ctx: &egui::Context) {
        self.touches = self.touches.wrapping_add(1);
        if self.ask("prev", 0.) {
            match self.neighbour(1.).filter(|_| self.pos <= 3.) {
                Some(i) => self.mirror_step(ctx, i),
                None => {
                    (self.pos, self.mpos) = (0., (0., crate::sync::epoch_ms()));
                    self.optimistic(Some(0.));
                }
            }
            return;
        }
        match self.neighbour(1.).filter(|_| self.pos <= 3.) {
            Some(i) => self.play_at(ctx, i, 0.),
            None => self.seek(0.),
        }
    }

    /// Stops at the end of the queue.
    fn halt(&mut self, ctx: &egui::Context) {
        self.retire(ctx, None);
        #[cfg(feature = "testctl")]
        {
            self.halted = true;
        }
        self.engine.stop();
        self.engine.pause(); // lets the output device idle; `stop` alone runs on every track change
        self.pending = None;
        self.loaded = false;
        self.playing = false;
        self.pos = 0.;
    }

    fn fail(&mut self, ctx: &egui::Context, e: String) {
        self.playing = false;
        self.loaded = false;
        if self.in_party {
            self.engine.pause();
            let vid = self.song().map(|s| if !s.vid.is_empty() { s.vid.clone() } else { s.id.clone() }).unwrap_or_default();
            self.party_failed = Some((vid, e.clone()));
            self.error = Some(e);
            return;
        }
        // A queue that is all broken stops after one pass instead of spinning through it.
        if self.skip_on_error && self.cur + 1 < self.queue.len() && self.fails < self.queue.len() {
            self.fails += 1;
            crate::toast::error(format!("Skipped a track that can't play: {e}"));
            return self.auto_next(ctx);
        }
        self.engine.pause();
        // A phone's log is in the app's private folder, so there is no point in naming it.
        let log = if cfg!(target_os = "android") { String::new() } else { format!("\nDetails: {}", backend::log_path().display()) };
        crate::toast::error(format!("Can't play this track: {e}{log}"));
        self.error = Some(e);
    }

    /// The queue as tracks with the current index, for saving between sessions.
    pub fn played_tracks(&self) -> Vec<Track> {
        self.played.iter().map(Song::track).collect()
    }

    pub fn restore_played(&mut self, tracks: &[Track]) {
        self.played = tracks.iter().take(PLAYED_MAX).map(song_of).collect();
    }

    /// Plays a song from the History tab next, leaving the rest of the queue as it is.
    pub fn play_played(&mut self, ctx: &egui::Context, i: usize) {
        let Some(mut s) = self.played.get(i).cloned() else { return };
        s.added = true;
        self.touches = self.touches.wrapping_add(1);
        let at = (self.cur + 1).min(self.queue.len());
        self.queue.insert(at, s);
        self.qgen += 1;
        self.play_at(ctx, at, 0.);
    }

    pub fn snapshot(&self) -> (Vec<Track>, usize) {
        (self.queue.iter().map(Song::track).collect(), self.cur)
    }

    /// Puts a saved queue back with the current song paused at `pos`; nothing loads until play is pressed.
    pub fn restore(&mut self, tracks: &[Track], cur: usize, pos: f32) {
        if cur < tracks.len() {
            self.queue = tracks.iter().map(song_of).collect();
            (self.cur, self.pos) = (cur, pos);
        }
    }

    /// Reloads what is playing after the way streams are fetched changed.
    pub fn restream(&mut self, ctx: &egui::Context) {
        self.ahead = None;
        if self.loaded || self.pending.is_some() {
            let was_playing = self.playing;
            self.resolve(ctx, self.pos);
            self.playing = was_playing;
        }
    }

    /// Switches to a new engine (another output device) and carries on from where the old one was.
    pub fn swap_engine(&mut self, ctx: &egui::Context, engine: audio::Engine) {
        let was_playing = self.playing;
        self.engine = engine;
        if self.loaded {
            self.resolve(ctx, self.pos);
            self.playing = was_playing;
        }
    }

    /// Where playback actually is: while scrubbing, `pos` follows the pointer instead.
    /// Playback is wanted but no sound is coming: the stream is resolving or the output ran dry.
    pub fn buffering(&self) -> bool {
        self.playing && (self.mwait || self.pending.is_some() || (self.loaded && self.engine.starved()))
    }

    pub fn heard(&self) -> f32 {
        if self.scrub && self.loaded { self.engine.position() } else { self.pos }
    }

    /// Moves the playhead. Without a loaded stream the next load starts from here.
    pub fn seek(&mut self, secs: f32) {
        self.touches = self.touches.wrapping_add(1);
        self.pos = secs;
        self.chase = None;
        self.seeks = self.seeks.wrapping_add(1);
        if self.ask("seek", secs as f64) {
            self.mpos = (secs, crate::sync::epoch_ms());
            self.optimistic(Some(secs));
            return;
        }
        if self.loaded {
            self.engine.seek(secs);
        }
    }

    /// Turning shuffle on reorders the songs after the current one; the current song keeps its place.
    pub fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.ask("shuffle", 0.) {
            return self.hold_modes();
        }
        if self.shuffle && self.cur + 1 < self.queue.len() {
            shuffle_in_place(&mut self.queue[self.cur + 1..]);
        }
    }

    fn restart_current(&mut self) -> bool {
        if !self.loaded || !self.engine.restart() {
            return false;
        }
        self.pos = 0.;
        self.playing = true;
        true
    }

    pub fn toggle_repeat(&mut self) {
        self.repeat = (self.repeat + 1) % 3;
        if self.ask("repeat", 0.) {
            self.hold_modes();
        }
        if self.loaded {
            self.chain_next();
        }
    }

    pub fn toggle_endless(&mut self) {
        self.endless = !self.endless;
        if self.ask("endless", 0.) {
            self.hold_modes();
        }
    }

    /// Keeps a mode changed here on screen (and off the speaker's older frames) until it confirms the command.
    fn hold_modes(&mut self) {
        self.mode_hold = Some(ModeHold { modes: self.modes(), cmd: self.sent.get(), until: Instant::now() + HOLD });
    }

    /// Shuffle, repeat and endless as a party shares them: bit 0, bits 1-2, bit 3.
    pub fn modes(&self) -> u32 {
        self.shuffle as u32 | (self.repeat as u32) << 1 | (self.endless as u32) << 3
    }

    /// Takes another listener's toggles. The queue is left alone: whoever shuffled shares the new order itself.
    pub fn set_modes(&mut self, m: u32) {
        self.shuffle = m & 1 != 0;
        self.repeat = ((m >> 1 & 3).min(2)) as _;
        self.endless = m & 8 != 0;
        if self.remote.is_none() && self.loaded {
            self.chain_next();
        }
    }

    /// Endless mode: once the last song is the one playing, asks the daemon for its radio and appends what is new.
    fn extend_queue(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.more {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Ok(tracks)) => {
                    let new: Vec<Song> = tracks
                        .iter()
                        .filter(|t| !crate::data::hidden(t.explicit, t.video) && !self.queue.iter().any(|s| s.id == t.id))
                        .map(|t| Song { auto: true, ..song_of(t) })
                        .collect();
                    self.queue.extend(new);
                }
                Ok(Err(e)) => crate::toast::error(format!("Can't load more songs: {e}")),
                Err(TryRecvError::Disconnected) => {}
            }
            self.more = None;
        }
        // Fetch while the last song (or the one before it) plays, so skipping or a slow lookup doesn't end the queue.
        let near_end = self.cur + 2 >= self.queue.len();
        if !near_end {
            self.seeded.clear();
        }
        let wanted = near_end && self.endless && !self.radio_off && self.repeat == 0;
        let Some((seed, title, artist)) = self.queue.last().map(|s| (seed_id(&s.source, &s.id, &s.vid), s.title.clone(), s.artist.clone())).filter(|(id, ..)| !id.is_empty() && wanted) else { return };
        if self.seeded == seed {
            return;
        }
        self.seeded.clone_from(&seed);
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(backend::get(&format!("{}&endless=true", radio_path("song", &seed, &title, &artist))).map(|mut v| {
                crate::data::swap_queue(&mut v);
                v
            }));
            ctx.request_repaint();
        });
        self.more = Some(rx);
    }

    /// The current song as its like is stored: under the playable id, so a Spotify match counts as a YouTube song.
    pub fn like_track(&self) -> Option<Track> {
        let s = self.song().filter(|s| !s.vid.is_empty())?;
        let mut t = s.track();
        t.id = s.vid.clone();
        if t.source == "spotify" {
            t.source = "youtube".into();
        }
        Some(t)
    }

    /// Likes or unlikes the current song on its source. The star flips at once; `tick` reverts it if the daemon refuses.
    pub fn set_like(&mut self, ctx: &egui::Context) {
        let Some(track) = self.like_track() else { return };
        let vid = track.id.clone();
        let on = !self.liked;
        self.liked = on;
        crate::toast::info(if on { "Added to liked songs" } else { "Removed from liked songs" });
        self.like_event = Some((track.clone(), on));
        crate::data::note_like(&track, on);
        ctx.request_repaint();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(backend::post(&format!("/music/like/{}?on={on}", backend::enc(&vid))));
            ctx.request_repaint();
        });
        self.like = Some((on, track, rx));
    }

    pub fn toggle(&mut self, ctx: &egui::Context) {
        self.touches = self.touches.wrapping_add(1);
        if self.ask(if self.playing { "pause" } else { "play" }, 0.) {
            self.mpos = (self.pos, crate::sync::epoch_ms());
            self.playing = !self.playing;
            self.optimistic(None);
            return;
        }
        if self.playing {
            self.playing = false;
            self.chase = None;
            self.engine.pause();
        } else if self.loaded {
            self.playing = true;
            self.engine.play();
        } else if self.pending.is_some() {
            self.playing = true;
        } else if self.song().is_some() {
            self.play_at(ctx, self.cur, self.pos);
        }
    }

    /// Applies a finished stream lookup, handles engine events and refreshes the playhead; called every frame (also while the sidebar is collapsed).
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.remote.is_some() {
            if self.playing && !self.scrub {
                self.pos = self.mirror_pos();
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            return;
        }
        for ev in self.engine.poll_events() {
            // Events from a stream that was replaced or stopped are stale.
            if !self.loaded {
                break;
            }
            if matches!(ev, audio::Event::Advanced | audio::Event::Ended) {
                self.ends = self.ends.wrapping_add(1);
            }
            match ev {
                // Repeat One: don't advance into a pre-chained track; stay on the current one.
                audio::Event::Advanced if self.repeat == 2 => {
                    let same = self.queued.take().is_some_and(|q| self.song().is_some_and(|s| s.id == q.id));
                    self.retried = false;
                    if !same || !self.restart_current() {
                        self.resolve(ctx, 0.);
                    }
                }
                // The engine chained into `queued` before a song was added or moved ahead of it: only follow it if it is still next.
                audio::Event::Advanced => match self.queued.take().and_then(|q| (self.cur + 1..self.queue.len()).find(|&i| self.off_of(&self.queue[i]).is_none()).filter(|&i| self.queue[i].id == q.id).map(|i| (i, q))) {
                    Some((i, q)) => {
                        self.enter(ctx, i);
                        self.quality = Some(q.quality);
                        if let Some(s) = self.queue.get_mut(i) {
                            if s.dur == 0 {
                                s.dur = q.dur;
                            }
                            s.vid = q.vid;
                        }
                    }
                    // The song left the queue after the engine had already moved on: reload what should play.
                    None => self.auto_next(ctx),
                },
                audio::Event::Ended if self.repeat == 2 || (self.repeat == 1 && self.neighbour_step(1) == Some(self.cur)) => {
                    self.retried = false;
                    if !self.restart_current() {
                        self.resolve(ctx, 0.);
                    }
                }
                audio::Event::Ended => self.auto_next(ctx),
                // Stream URLs expire mid-track; a fresh lookup of the same song usually fixes it.
                audio::Event::Error(_) if !self.retried => {
                    self.retried = true;
                    self.resolve(ctx, self.pos);
                }
                audio::Event::Error(e) => self.fail(ctx, e),
            }
        }
        let got = self.pending.as_ref().and_then(|rx| rx.try_recv().ok());
        // The test clients have no network: a song goes on loading until `test_sound`.
        #[cfg(feature = "testctl")]
        let got = got.filter(|g| g.2.is_ok());
        if let Some((idx, req, res)) = got {
            self.pending = None;
            if req == self.req {
                self.resolve_matching = None;
            }
            if (idx, req) == (self.cur, self.req) {
                if res.is_err() {
                    self.quality = None; // it was the last song's
                }
                match res {
                    Ok((vid, info)) => {
                        if let Some(s) = self.queue.get_mut(idx) {
                            if s.dur == 0 {
                                s.dur = info.duration_sec.unwrap_or(0);
                            }
                            if s.vid != vid {
                                s.vid = vid;
                                self.lyr = Lyr::Idle;
                            }
                        }
                        self.quality = Some((codec_name(&info.mime_type), info.bitrate.map_or(0, |b| b / 1000)));
                        if let Some((p, t)) = self.chase.take().filter(|_| self.playing) {
                            let (at, d) = (crate::remote::extrapolate(p, t, crate::sync::epoch_ms(), true), self.dur());
                            self.pos = if d > 1. { at.min(d - 1.) } else { at };
                        }
                        self.engine.load(info, self.pos);
                        self.loaded = true;
                        if !self.playing {
                            self.engine.pause();
                        }
                    }
                    // Found out only now that nothing else has it: dim it and move on.
                    Err(e) if e == NO_COPY || e == UNAVAILABLE => {
                        let mut why = e.clone();
                        if let Some(s) = self.song() {
                            let id = s.id.clone();
                            if e == UNAVAILABLE {
                                why = format!("“{}” isn't available on YouTube", s.title);
                                self.dead.insert(id);
                            } else {
                                self.alts.insert(id, None);
                            }
                        }
                        if self.in_party {
                            self.playing = false;
                            self.loaded = false;
                            self.engine.pause();
                            let vid = self.song().map(|s| if !s.vid.is_empty() { s.vid.clone() } else { s.id.clone() }).unwrap_or_default();
                            self.party_failed = Some((vid, e));
                        } else {
                            crate::toast::info(why);
                            self.auto_next(ctx);
                        }
                    }
                    Err(e) => self.fail(ctx, e),
                }
            }
        }
        if let Some((on, track, rx)) = self.like.take() {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => self.like = Some((on, track, rx)),
                Ok(Err(e)) => {
                    self.liked = !on;
                    self.like_event = Some((track, !on));
                    crate::toast::error(e.clone());
                    self.error = Some(e);
                }
                _ => {}
            }
        }
        if self.loaded && !self.scrub {
            self.pos = self.engine.position();
            if self.pos > 1. {
                self.fails = 0;
            }
        }
        self.extend_queue(ctx);
        self.match_off(ctx);
        self.party_matching = if self.in_party {
            let matching_cur = self
                .resolve_matching
                .as_ref()
                .is_some_and(|(r, f)| *r == self.req && self.pending.is_some() && f.load(std::sync::atomic::Ordering::Relaxed))
                || self.alt_job.as_ref().is_some_and(|(id, _)| self.song().is_some_and(|s| s.id == *id));
            matching_cur
                .then(|| self.song().map(|s| if !s.vid.is_empty() { s.vid.clone() } else { s.id.clone() }).unwrap_or_default())
                .filter(|v| !v.is_empty())
        } else {
            None
        };
        if self.loaded {
            self.look_ahead();
            self.chain_next();
        }
        if self.playing {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Lyrics are fetched with their romaji only while this is on, so a change refetches the current ones.
    pub fn set_romaji(&mut self, on: bool) {
        if self.romaji != on {
            self.romaji = on;
            self.lyr = Lyr::Idle;
        }
    }

    /// Whether another provider has lyrics for the current song, for the chevrons.
    pub fn has_alt_lyrics(&self) -> bool {
        !self.lyr_alts.is_empty() && matches!(self.lyr, Lyr::Done(Some(_)))
    }

    /// Shows the next (`fwd`) or previous provider's lyrics and remembers the choice for this song.
    pub fn cycle_lyrics(&mut self, fwd: bool) {
        let Lyr::Done(Some(cur)) = &mut self.lyr else { return };
        if self.lyr_alts.is_empty() {
            return;
        }
        if fwd {
            let next = self.lyr_alts.remove(0);
            self.lyr_alts.push(std::mem::replace(cur, next));
        } else {
            let prev = self.lyr_alts.pop().unwrap();
            self.lyr_alts.insert(0, std::mem::replace(cur, prev));
        }
        self.lyr_touched = true;
        let name = cur.provider.clone();
        if let Some(k) = self.song().map(|t| crate::data::song_key(&t.track())) {
            self.lyr_pick.insert(k, name);
        }
    }

    /// A lyrics provider picked for `key` on another device: remembered, and used now if that song is playing.
    pub fn apply_lyr_pick(&mut self, key: &str, provider: String) {
        self.lyr_pick.insert(key.into(), provider);
        if self.song().is_some_and(|s| crate::data::song_key(&s.track()) == key) {
            (self.lyr, self.lyr_touched) = (Lyr::Idle, false);
        }
    }

    pub fn set_lyrics_best(&mut self, on: bool) {
        if self.lyr_best != on {
            self.lyr_best = on;
            self.lyr = Lyr::Idle;
        }
    }

    pub fn poll_lyrics(&mut self, ctx: &egui::Context) {
        if let Lyr::Idle = self.lyr {
            if let Some(s) = self.song() {
                // A Spotify song asks Spotify first; anything else is looked up by its YouTube id as before.
                let id = if s.source == "spotify" { s.id.clone() } else { s.vid.clone() };
                let (vid, title, artist, dur, album, cover, track) = (s.vid.clone(), s.title.clone(), s.artist.clone(), s.dur, s.album.clone(), s.thumbnail.clone().unwrap_or_default(), s.track());
                let (best, pick) = (self.lyr_best, self.lyr_pick.get(&crate::data::song_key(&track)).cloned());
                let (tx, rx) = channel();
                let (ctx, romaji) = (ctx.clone(), self.romaji);
                let key = crate::data::song_key(&track);
                std::thread::spawn(move || {
                    let send = |m| {
                        let _ = tx.send(m);
                        ctx.request_repaint();
                    };
                    // A download or local file brings its own `.lrc`, which also works offline.
                    if let Some((lrc, from)) = crate::downloads::lrc(&track) {
                        return send(Ok((vec![backend::lyrics_from_lrc(&from, &lrc, romaji)], true)));
                    }
                    if best {
                        let r = backend::lyrics_all(&key, &id, &vid, &title, &artist, dur, &album, &cover, romaji, |mut all| {
                            if let Some(i) = all.iter().position(|l| Some(&l.provider) == pick.as_ref()) {
                                all[..=i].rotate_right(1);
                            }
                            send(Ok((all, false)));
                        });
                        send(r.map(|_| (vec![], true)));
                    } else {
                        send(backend::lyrics(&id, &vid, &title, &artist, dur, &album, &cover, romaji).map(|l| (l.into_iter().collect(), true)));
                    }
                });
                (self.lyr, self.lyr_rx, self.lyr_touched) = (Lyr::Loading, Some(rx), false);
            } else {
                self.lyr = Lyr::Done(None);
            }
        }
        let msgs: Vec<_> = self.lyr_rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for m in msgs {
            match m {
                Ok((all, last)) => {
                    if !all.is_empty() {
                        self.show_lyrics(all);
                    } else if last && matches!(self.lyr, Lyr::Loading) {
                        self.lyr = Lyr::Done(None);
                    }
                    if last {
                        self.lyr_rx = None;
                    }
                }
                Err(e) => {
                    if matches!(self.lyr, Lyr::Loading) {
                        self.lyr = Lyr::Failed(e);
                    }
                    self.lyr_rx = None;
                }
            }
        }
    }

    /// Shows `all` (richest first), the first as the lyrics and the rest for the chevrons. Once the user has picked a provider
    /// for this song, that one stays on screen and later arrivals only join the rest.
    fn show_lyrics(&mut self, mut all: Vec<Lyrics>) {
        if let (true, Lyr::Done(Some(cur))) = (self.lyr_touched, &self.lyr) {
            if let Some(i) = all.iter().position(|l| l.provider == cur.provider) {
                all.remove(i);
            }
            self.lyr_alts = all;
            return;
        }
        self.lyr_alts = all.split_off(1);
        self.lyr = Lyr::Done(all.pop());
        self.lyr_anim = LyrAnim::default();
        self.lyr_warm = 0;
    }

    /// Rasterises a couple of lyric lines' glyphs per frame before the view is opened: a song's worth of CJK at this size
    /// takes tens of milliseconds, which would otherwise all land in the view's first frame.
    pub(crate) fn warm_lyrics(&mut self, ctx: &egui::Context) {
        let Lyr::Done(Some(l)) = &self.lyr else { return };
        let end = (self.lyr_warm + 2).min(l.lines.len());
        for i in self.lyr_warm..end {
            let romaji = l.romaji.get(i).map(|r| (r, 17., Weight::Medium));
            for (text, px, weight) in std::iter::once((&l.lines[i].1, 30., Weight::Extra)).chain(romaji) {
                ctx.fonts_mut(|f| f.layout_no_wrap(text.clone(), font_w(px * self.lyr_size, weight), Color32::WHITE));
            }
        }
        if end > self.lyr_warm {
            self.lyr_warm = end;
            ctx.request_repaint();
        }
    }
}

/// Thin progress/volume bar; grows on hover like the scrubber in the mock. Returns the pointer fraction while pressed.
/// Horizontal slice `[x0, x1]` of a full-height capsule `full`, coloured per-x by `color_at`.
/// Clipping to the outer capsule keeps the outer caps rounded while leaving interior ends flat
/// (so a small fill never collapses into a tiny circle).
fn paint_capsule_slice(p: &egui::Painter, full: Rect, x0: f32, x1: f32, color_at: &impl Fn(f32) -> Color32) {
    let xa = x0.clamp(full.min.x, full.max.x);
    let xb = x1.clamp(full.min.x, full.max.x);
    if xb - xa <= 0.25 || full.height() <= 0.5 || full.width() <= 0.5 {
        return;
    }
    let rad = (full.height() * 0.5).min(full.width() * 0.5);
    let cy = full.center().y;
    const CAP: usize = 6;
    const BODY: usize = 10;
    let mut xs = [0.0f32; CAP * 2 + BODY + 4];
    let mut len = 0usize;
    let mut push = |x: f32| {
        if len == 0 || (x - xs[len - 1]).abs() > 1e-3 {
            xs[len] = x;
            len += 1;
        }
    };
    push(xa);
    for i in 1..=CAP {
        let a = std::f32::consts::FRAC_PI_2 * (i as f32 / CAP as f32);
        let x = full.min.x + rad * (1.0 - a.cos());
        if x > xa && x < xb {
            push(x);
        }
    }
    let body_w = (full.max.x - rad) - (full.min.x + rad);
    if body_w > 1.0 {
        for i in 1..BODY {
            let x = full.min.x + rad + body_w * (i as f32 / BODY as f32);
            if x > xa && x < xb {
                push(x);
            }
        }
    }
    for i in 0..CAP {
        let a = std::f32::consts::FRAC_PI_2 * (i as f32 / CAP as f32);
        let x = full.max.x - rad + rad * a.sin();
        if x > xa && x < xb {
            push(x);
        }
    }
    push(xb);
    if len < 2 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    mesh.vertices.reserve(len * 2);
    mesh.indices.reserve((len - 1) * 6);
    for (idx, &x) in xs[..len].iter().enumerate() {
        let dy = if x < full.min.x + rad {
            let dx = (full.min.x + rad) - x;
            (rad * rad - dx * dx).max(0.0).sqrt()
        } else if x > full.max.x - rad {
            let dx = x - (full.max.x - rad);
            (rad * rad - dx * dx).max(0.0).sqrt()
        } else {
            rad
        };
        let col = color_at(x);
        mesh.colored_vertex(pos2(x, cy - dy), col);
        mesh.colored_vertex(pos2(x, cy + dy), col);
        if idx > 0 {
            let n = (idx * 2) as u32;
            mesh.indices.extend_from_slice(&[n - 2, n - 1, n + 1, n - 2, n + 1, n]);
        }
    }
    p.add(mesh);
}

#[inline]
fn glass_active_tint(lt: &Theme) -> (Color32, f32) {
    (lt.tx.gamma_multiply(if lt.dark { 0.38 } else { 0.26 }), 0.35)
}

#[inline]
fn paint_glass_capsule(
    ui: &egui::Ui,
    lt: &Theme,
    id: egui::Id,
    body: Rect,
    kind: crate::liquid::MaterialKind,
    alpha: f32,
    gel: &crate::liquid::PressEffect,
    tint: Option<(Color32, f32)>,
    adaptive: bool,
) -> Option<crate::liquid::Backdrop> {
    if alpha <= 0.05 {
        return None;
    }
    let corner = crate::glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    if adaptive {
        Some(crate::liquid::surface_adaptive(ui.painter(), lt, id, body, corner, radius, kind, alpha, Some(gel), tint, true))
    } else {
        crate::liquid::surface(ui.painter(), lt, body, corner, radius, kind, alpha, Some(gel), tint);
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn glass_circle_button(
    ui: &egui::Ui,
    lt: &Theme,
    key: impl std::hash::Hash + std::fmt::Debug,
    center: egui::Pos2,
    size: f32,
    uri: &'static str,
    glyph: f32,
    ink: Color32,
    tint: Option<(Color32, f32)>,
    alpha: f32,
    enabled: bool,
) -> egui::Response {
    let rect = Rect::from_center_size(center, vec2(size, size));
    let resp = press(ui, key, rect);
    let gel = crate::liquid::PressEffect::update(ui, &resp, if enabled { 1.0 } else { 0.0 });
    let body = gel.rect;
    let bd = paint_glass_capsule(ui, lt, resp.id, body, crate::liquid::MaterialKind::Clear, alpha, &gel, tint, true);
    let ink = match (tint.is_none(), bd) {
        (true, Some(bd)) => bd.adapt_ink(lt, ink),
        _ => ink,
    };
    icon_scaled(ui, uri, body.center(), glyph, gel.scale, ink);
    crate::gfx::hold_hint(&resp, uri);
    resp
}

#[allow(clippy::too_many_arguments)]
fn glass_play_button(
    ui: &egui::Ui,
    lt: &Theme,
    key: impl std::hash::Hash + std::fmt::Debug,
    center: egui::Pos2,
    size: f32,
    glyph: f32,
    fill: Color32,
    ink: Color32,
    playing: bool,
    buffering: bool,
    enabled: bool,
) -> egui::Response {
    let rect = Rect::from_center_size(center, vec2(size, size));
    let resp = press(ui, key, rect);
    let gel = crate::liquid::PressEffect::update(ui, &resp, if enabled { 1.0 } else { 0.0 });
    let body = gel.rect;
    paint_glass_capsule(
        ui,
        lt,
        resp.id,
        body,
        crate::liquid::MaterialKind::Regular,
        ui.opacity(),
        &gel,
        Some((fill.gamma_multiply(0.86), 0.0)),
        true,
    );
    if buffering {
        crate::page::spinner(ui.painter(), body.center(), 20. * gel.scale, ui.input(|i| i.time) as f32, ink);
    } else {
        let k = tween(ui.ctx(), resp.id.with("pp"), playing as u8 as f32, if reduced_motion() { 0. } else { 0.34 }, |t| t);
        let (sharp, soft) = if k < 0.5 { (icon!("play"), icon!("playblur")) } else { (icon!("pause"), icon!("pauseblur")) };
        let out = (1. - (2. * k - 1.).abs()).powi(2);
        let scale = (1. - 0.45 * out) * gel.scale;
        for (uri, a) in [(sharp, (1. - out) * (1. - out)), (soft, out * (1. - out) * 2.)] {
            if a > 0. {
                icon_scaled(ui, uri, body.center(), glyph, scale, ink.gamma_multiply(a));
            }
        }
    }
    resp
}

/// [`bar_hit`] whose track and fill colours follow the local backdrop at each x coordinate.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bar_hit_grad(
    ui: &egui::Ui,
    key: &str,
    rect: Rect,
    track_at: impl Fn(f32) -> Color32,
    fill_at: impl Fn(f32) -> Color32,
    frac: f32,
    grow: bool,
    cached: &[(f32, f32)],
    pad: f32,
) -> Option<f32> {
    crate::phone::scroll::keep(ui.ctx(), rect.expand2(vec2(0., pad)));
    let resp = ui.interact(rect.expand2(vec2(0., pad)), ui.scope_id().with(key), Sense::click_and_drag());
    let base = rect.height().max(4.);
    let h = if grow { base + 2. * ui.ctx().calm_bool_ease(ui.scope_id().with((key, "h")), resp.hovered(), 0.12, ease_out) } else { base };
    let r = Rect::from_center_size(rect.center(), vec2(rect.width(), h));
    paint_capsule_slice(ui.painter(), r, r.min.x, r.max.x, &track_at);
    for &(a, b) in cached {
        paint_capsule_slice(ui.painter(), r, r.left() + r.width() * a, r.left() + r.width() * b, &|x| fill_at(x).gamma_multiply(0.35));
    }
    paint_capsule_slice(ui.painter(), r, r.min.x, r.min.x + r.width() * frac, &fill_at);
    crate::phone::scroll::slider_held(&resp).then(|| resp.interact_pointer_pos().map(|p| ((p.x - rect.min.x) / rect.width()).clamp(0., 1.))).flatten()
}

pub(crate) fn bar(ui: &egui::Ui, key: &str, rect: Rect, track: Color32, fill: Color32, frac: f32, grow: bool, cached: &[(f32, f32)]) -> Option<f32> {
    bar_hit(ui, key, rect, track, fill, frac, grow, cached, 6.)
}

/// [`bar`] that a press up to `pad` above or below grabs (a phone needs a taller target).
#[allow(clippy::too_many_arguments)]
pub(crate) fn bar_hit(ui: &egui::Ui, key: &str, rect: Rect, track: Color32, fill: Color32, frac: f32, grow: bool, cached: &[(f32, f32)], pad: f32) -> Option<f32> {
    crate::phone::scroll::keep(ui.ctx(), rect.expand2(vec2(0., pad)));
    let resp = ui.interact(rect.expand2(vec2(0., pad)), ui.scope_id().with(key), Sense::click_and_drag());
    let base = rect.height().max(4.);
    let h = if grow { base + 2. * ui.ctx().calm_bool_ease(ui.scope_id().with((key, "h")), resp.hovered(), 0.12, ease_out) } else { base };
    let r = Rect::from_center_size(rect.center(), vec2(rect.width(), h));
    ui.painter().rect_filled(r, rad(h / 2.), track);
    for &(a, b) in cached {
        paint_capsule_slice(ui.painter(), r, r.left() + r.width() * a, r.left() + r.width() * b, &|_| fill.gamma_multiply(0.35));
    }
    paint_capsule_slice(ui.painter(), r, r.min.x, r.min.x + r.width() * frac, &|_| fill);
    crate::phone::scroll::slider_held(&resp).then(|| resp.interact_pointer_pos().map(|p| ((p.x - rect.min.x) / rect.width()).clamp(0., 1.))).flatten()
}

/// Hover affordance for a text link: pointing hand and a 1px underline in the text colour.
pub(crate) fn link_hover(ctx: &egui::Context, p: &egui::Painter, resp: &egui::Response, r: Rect, col: Color32) {
    // Touch has no hover: a finger resting on or dragging across a label must not underline it.
    if crate::phone::is_phone() {
        return;
    }
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        p.line_segment([r.left_bottom() + vec2(0., 1.), r.right_bottom() + vec2(0., 1.)], (1., col));
    }
}

/// The clickable names of an artist line drawn at `line` as "A, B, C": each one's rect, place and page.
pub(crate) fn artist_spans(p: &egui::Painter, line: Rect, font: egui::FontId, all: &[crate::data::Credit]) -> Vec<(Rect, usize, String)> {
    let width = |s: &str| p.layout_no_wrap(s.into(), font.clone(), Color32::WHITE).size().x;
    let mut x = line.min.x;
    let mut out = vec![];
    for (i, (name, id)) in all.iter().enumerate() {
        if x >= line.max.x {
            break;
        }
        let w = width(name);
        if let Some(id) = id {
            out.push((Rect::from_min_max(pos2(x, line.min.y), pos2((x + w).min(line.max.x), line.max.y)), i, id.clone()));
        }
        x += w + width(", ");
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FromTap {
    Nothing,
    Origin,
    Party,
}

/// What is playing from where, on two lines or `inline` on one, in `area` and aligned by `align` (0 left, 0.5 centre,
/// 1 right); true when tapped. On a cover the caller picks an `ink` that shows on it.
pub(crate) fn from_header(ui: &mut egui::Ui, label: &(&'static str, String, FromTap), area: Rect, align: f32, inline: bool, ink: Color32, scale: f32) -> bool {
    let p = ui.painter().clone();
    let mut hit = Rect::NOTHING;
    let lines = [(label.0, font_w(9.5 * scale, Weight::Semi), ink.gamma_multiply(0.75)), (label.1.as_str(), font_w(12.5 * scale, Weight::Semi), ink)];
    let [kind_w, name_w] = lines.each_ref().map(|l| crate::gfx::text_w(&p, l.0, l.1.clone()).min(area.width()));
    let gap = 6. * scale;
    let both = (kind_w + gap + name_w).min(area.width());
    for (i, (text, font, col)) in lines.into_iter().enumerate() {
        let (mut w, dy) = ([kind_w, name_w][i], [-7., 7.][i] * scale);
        let mut at = pos2(area.min.x + (area.width() - w) * align, area.center().y + dy);
        if inline {
            let left = area.min.x + (area.width() - both) * align;
            let x = [left, left + kind_w + gap][i];
            (at, w) = (pos2(x, area.center().y), w.min(left + both - x));
        }
        hit = hit.union(trunc(&p, at, w + 0.5, text, font, col));
    }
    if label.2 == FromTap::Nothing {
        return false;
    }
    let resp = ui.interact(hit.expand2(vec2(4., 4.)), ui.scope_id().with("from-header"), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Synced-lyrics scroll: every row has its own offset, so a line change can cascade down the list (BitChord's `ScrollRun`).
#[derive(Default)]
struct LyrAnim {
    cur: Option<usize>,
    back: bool,
    /// When the current line changed, and the scroll target it changed to.
    t0: f64,
    to: f32,
    /// Per-row offsets when the change began, and as drawn last frame (the start of an interrupting change).
    from: Vec<f32>,
    shown: Vec<f32>,
    /// The user scrolled away: where, and when they last touched the wheel. Following resumes after `BROWSE_HOLD`.
    browse: Option<(f32, f64)>,
    /// Last frame drawn, so reopening the view snaps instead of replaying a stale cascade.
    seen: f64,
}

/// BitChord's lyric motion constants (PlayerLyrics.kt): easing, scroll run length, per-row stagger, falloff by distance from the line.
fn lyr_ease(t: f32) -> f32 {
    bezier(0.41, 0., 0.12, 0.99, t)
}
const LYR_DUR: f32 = 0.35;
const LYR_STAGGER: f32 = 0.06 * LYR_DUR;
const LINE_ALPHA: [f32; 5] = [1., crate::gfx::UNSUNG, 0.45, 0.4, 0.35];
const LINE_BLUR: [f32; 5] = [0., 1., 1., 1.7, 2.4];
const GLOW_ROOM: f32 = 10.;
/// How much of that a line gives up towards the background vocals that go with it, and they towards it.
const BG_TUCK: f32 = 4.;
const GAP_ROW: f32 = 40. + 16.;
const BROWSE_HOLD: f64 = 5.;

/// Cover, backdrop and video crossfade time.
pub(crate) const ART_FADE: f32 = 0.25;

/// Cubic ease-in-out, so a crossfade starts and ends gently instead of ramping linearly.
pub(crate) fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 { 4. * t * t * t } else { 1. - (-2. * t + 2.).powi(3) / 2. }
}

/// `animate_value` with an easing curve: eases from wherever the value is now to `to`; `secs` 0 snaps.
pub(crate) fn ease_to(ctx: &egui::Context, id: egui::Id, to: f32, secs: f32) -> f32 {
    crate::gfx::tween(ctx, id, to, secs, ease_out_soft)
}

/// Visual fraction (`0..=1`) for a slider bound to Android's system media volume:
/// tracks the finger continuously while dragging, and eases smoothly toward external/stepped changes otherwise.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn sys_volume_display(ctx: &egui::Context, key: &str) -> f32 {
    let id = egui::Id::NULL.with(("sys-vol", key));
    let now = ctx.input(|i| i.time);
    let seen: f64 = ctx.data(|d| d.get_temp(id.with("seen"))).unwrap_or(f64::NEG_INFINITY);
    let fresh = (now - seen) > 0.25;
    let drag: Option<f32> = if fresh || !ctx.input(|i| i.pointer.any_down()) {
        ctx.data_mut(|d| {
            d.insert_temp(id.with("seen"), now);
            d.remove::<f32>(id.with("drag"));
        });
        None
    } else {
        ctx.data_mut(|d| d.insert_temp(id.with("seen"), now));
        ctx.data(|d| d.get_temp(id.with("drag")))
    };
    let target = drag.unwrap_or_else(crate::host::system_volume);
    #[cfg(target_os = "ios")]
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    let secs = if drag.is_some() || fresh || crate::gfx::reduced_motion() { 0. } else { 0.08 };
    ease_to(ctx, id.with("ease"), target, secs)
}

/// Applies the result of a system-volume slider interaction (`Some(v)` while pressed, `None` when released).
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn sys_volume_commit(ctx: &egui::Context, key: &str, drag: Option<f32>) {
    let id = egui::Id::NULL.with(("sys-vol", key));
    let prev: Option<f32> = ctx.data(|d| d.get_temp(id.with("drag")));
    ctx.data_mut(|d| match drag {
        Some(v) => {
            d.insert_temp(id.with("drag"), v);
        }
        None => d.remove::<f32>(id.with("drag")),
    });
    if let Some(v) = drag {
        crate::host::set_system_volume(v);
    }
    if drag != prev {
        ctx.request_repaint();
    }
}

/// What the player art shows, kept in egui memory between frames.
#[derive(Clone, Default)]
pub(crate) struct ArtFade {
    /// The covers on screen, newest on top.
    pub art: Dissolve,
    /// Last video frame, kept (and its texture alive) so the video can fade out after video.rs drops it.
    last: Option<(egui::TextureHandle, f32)>,
    /// The pass it was last drawn in.
    seen: u64,
}

/// On the desktop card's glass, or over the visualizer (no `layers`), there is no one backdrop to fade a list's ends into, so
/// the rows themselves fade.
fn fades_itself(layers: &[crate::gfx::Layer]) -> bool {
    layers.is_empty() || (!crate::phone::is_phone() && crate::glass::liquid_on())
}

/// Fades what `ui`'s layer painted since shape `first` over the top and bottom `depth` points of `area`.
fn fade_edges(ui: &egui::Ui, first: usize, area: Rect, depth: [f32; 2]) {
    let ramp = |d: f32, depth: f32| {
        let k = if depth > 0. { (d / depth).clamp(0., 1.) } else { 1. };
        k * k * (3. - 2. * k)
    };
    let bends: Vec<f32> = (0..=4).flat_map(|i| [area.min.y + depth[0] * i as f32 / 4., area.max.y - depth[1] * i as f32 / 4.]).collect();
    crate::gfx::fade_painted(ui.ctx(), ui.layer_id(), first, &bends, |p| ramp(p.y - area.min.y, depth[0]) * ramp(area.max.y - p.y, depth[1]));
}

/// Where the desktop card leaves its ink for the window buttons that float over it.
pub(crate) fn head_theme_id() -> egui::Id {
    egui::Id::NULL.with("pl-head-theme")
}

/// Opacity of the button backgrounds over the backdrop, low enough for the cover to show through.
pub(crate) const GLASS: f32 = 0.6;
/// The unfilled part of a seek or volume bar: the fill's ink at a fraction of its alpha, so the played part reads against any cover.
fn track_ink(fill: Color32) -> Color32 {
    fill.gamma_multiply(0.16)
}

/// The card's ink and surfaces over its tone-mapped backdrop: `dark` (the cover-tinted theme) with light ink, or at
/// `light` = 1 black ink on a light theme of the same tone. There is no faint tier: small text needs the muted one.
pub(crate) fn card_ink(dark: Theme, tone: Option<(f32, f32)>, light: f32, blend: bool) -> Theme {
    let hue = dark.hue;
    let muted = oklch(0.82, 0.02, hue);
    let d = Theme { tm: muted, tf: muted, ..dark };
    if light == 0. {
        return if blend { blended(d, 0.) } else { d };
    }
    let base = tone.map_or_else(|| Theme::idle(false), |t| Theme::tinted(t, false));
    let muted = oklch(0.32, 0.02, hue);
    let l = Theme { tx: oklch(0.18, 0.02, hue), tm: muted, tf: muted, ax: oklch(0.36, 0.12, hue), ..base };
    // `lerp` is opaque, and the light surfaces are translucent black so the backdrop stays bright under them.
    let t = d.lerp(&l, light);
    let res = Theme { dark: light < 0.5, s2: d.s2.lerp_to_gamma(Color32::from_black_alpha(30), light), s3: d.s3.lerp_to_gamma(Color32::from_black_alpha(46), light), ..t };
    if blend { blended(res, light) } else { res }
}

/// Light ink and surfaces are added onto the blurred cover instead of covering it (BitChord's `additiveChrome`), so its colour
/// comes through them. Premultiplied alpha 0 is additive; `light` eases back to normal compositing for black ink.
pub(crate) fn blended(t: Theme, light: f32) -> Theme {
    // `gain` dims the added ink, which is what keeps muted text apart from the primary.
    let f = |c: Color32, gain: f32| {
        let g = gain + (1. - gain) * light;
        let m = |v: u8| (v as f32 * g).round() as u8;
        Color32::from_rgba_premultiplied(m(c.r()), m(c.g()), m(c.b()), (c.a() as f32 * light).round() as u8)
    };
    // The strengths are BitChord's: much past these, added ink clips to plain white and the cover no longer tints it.
    Theme { tx: f(t.tx, 0.74), tm: f(t.tm, 0.52), tf: f(t.tf, 0.52), ax: f(t.ax, 0.8), s2: f(t.s2, 1.), s3: f(t.s3, 1.), ..t }
}

/// Disc behind a header button on the cover: dark under light ink, light under black.
fn disc_fill(light: f32) -> Color32 {
    Color32::from_black_alpha(140).lerp_to_gamma(Color32::from_white_alpha(191), light)
}

/// The flying cover's (top edge, size and x) progress at open fraction `e`. Opening, all of it lags together. Closing is
/// BitChord's arc: size and x run straight while the height goes as `e²`, so the cover drops first and then slides into the
/// pill. With lyrics or the queue open (`va`) both follow the card exactly.
pub(crate) fn flight_curves(e: f32, leaving: bool, va: f32) -> (f32, f32) {
    let rise = e * e;
    let grow = if leaving { e } else { rise };
    (lerp(rise..=e, va), lerp(grow..=e, va))
}

const RESYNC_PAD: f32 = 14.;

/// Seconds without a touch before the phone's lyrics take over the controls' room.
const LYRICS_IDLE: f64 = 5.;

/// How far the lyrics were scrolled last frame, left by `lyrics_view` for [`lyrics_idle`].
fn lyr_wheel_id() -> egui::Id {
    egui::Id::NULL.with("lyr-wheel")
}

/// 0..1: how far the controls have slid away. Scrolling down hides them at once, as does `auto` after a wait; a tap,
/// a scroll up or `!can` brings them back.
fn lyrics_idle(ui: &egui::Ui, id: egui::Id, can: bool, auto: bool) -> f32 {
    let ctx = ui.ctx();
    let wheel = ctx.data_mut(|d| d.remove_temp::<f32>(lyr_wheel_id())).unwrap_or(0.);
    let (now, down, tapped) = ctx.input(|i| (i.time, i.pointer.any_down(), i.pointer.any_click()));
    let mut since = ctx.data(|d| d.get_temp::<f64>(id)).unwrap_or(now);
    if !can || tapped || wheel > 0. {
        since = now;
    } else if wheel < 0. {
        since = f64::NEG_INFINITY;
    } else if now - since < LYRICS_IDLE && (down || !auto) {
        since = now; // a held finger restarts the wait, but doesn't bring hidden controls back: it may be about to scroll
    }
    ctx.data_mut(|d| d.insert_temp(id, since));
    let idle = now - since >= LYRICS_IDLE;
    if auto && !idle {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(LYRICS_IDLE - (now - since)));
    }
    ctx.calm_bool_ease(id.with("k"), idle, if reduced_motion() { 0. } else { 0.45 }, ease_in_out)
}

/// Where and how the queue view draws; shared by the desktop card and the phone player.
#[derive(Clone, Copy)]
pub(crate) struct QueueSlot<'a> {
    pub body: Rect,
    pub below: Rect,
    pub op: f32,
    pub it: Theme,
    /// The card rect and the square the backdrop is anchored to (for the fading list edges).
    pub c: Rect,
    pub square: Rect,
    pub blur: Option<(&'a [crate::gfx::Layer], Color32)>,
    /// 1 when the header holds the playing song, so a skip can slide songs through it at `ident_top`.
    pub va: f32,
    pub ident_top: f32,
    /// Phone: bigger hit areas for the grip and the remove button.
    pub phone: bool,
    /// The endless switch heads the list, where the controls have none.
    pub endless: bool,
}

/// Margins of a tablet's player, and the gap between its columns.
const EDGE: f32 = 56.;
/// On an upright tablet, from the cover to the middle of the title row, and from there to the seek bar.
const TITLE_GAP: f32 = 48.;

/// What the phone changes about the sidebar card: it fills the screen, keeps clear of the system bars, scrolls by touch, and has its
/// collapse and track menu buttons in the header.
#[derive(Clone, Copy)]
pub(crate) struct PhoneCard {
    /// Status bar and gesture bar insets.
    pub top: f32,
    pub bottom: f32,
    pub radius: CornerRadius,
    /// The player left the fully open state last (else the mini pill), which picks the cover's flight curve.
    pub leaving: bool,
    /// The mini pill's cover (a square, or a video's shape), how far open the player is, how far the card is slid down
    /// from the screen, and the opacity of its backdrop.
    pub from: Rect,
    pub e: f32,
    /// The part of the card on screen: it shrinks to the pill as the player closes, with corners of `radius`.
    pub seen: Rect,
    pub shift: f32,
    pub fade: f32,
}

impl App {
    /// `open` is 0..1 (0 = collapsed to the peek sliver); the card keeps its full size and is just slid by the caller.
    pub fn player(&mut self, ui: &mut egui::Ui, slot: Rect, open: f32) {
        // The card is always dark: it sits on the cover's blur, so the app's light/dark mode must not leak into it.
        let app_theme = self.t;
        if !app_theme.dark {
            self.t = self.theme_for(true);
        }
        // Synced: the card is light in a light app and dark in a dark one, whatever the cover; else the cover picks.
        let force = self.opts.sync_player_theme.then_some(!app_theme.dark);
        let behind = if crate::glass::liquid_on() && !app_theme.dark { app_theme.s1 } else { app_theme.s0 };
        self.player_card(ui, slot, open, (behind, app_theme.dark), force, None);
        self.t = app_theme;
    }

    pub(crate) fn player_card(&mut self, ui: &mut egui::Ui, slot: Rect, open: f32, (behind, behind_dark): (Color32, bool), force: Option<bool>, ph: Option<PhoneCard>) {
        let t = self.t;
        let under = ui.painter().clone();
        let liquid_card = ph.is_none() && crate::glass::liquid_on();
        let mut owned = App::region(ui, slot);
        // Rounded card inset from the slot like the page card; fixed width so closing just slides it out behind the clip.
        let c = if ph.is_some() { slot } else { Rect::from_min_max(pos2(slot.min.x + 10., slot.min.y), pos2(slot.min.x + self.player_w - 10., slot.max.y - 10.)) };
        let (pt, pb) = ph.map_or((0., 0.), |p| (p.top, p.bottom));
        let rr = ph.map_or(rad(if liquid_card { 20. } else { 18. }), |p| p.radius);
        let side = if ph.is_some() { 30. } else { 18. };
        let sideways = ph.is_some() && crate::phone::layout::rail(c);
        // Sideways the visualizer plays behind everything (`im.viz`) instead of being a view; turning the device carries it over.
        if sideways && self.view == PlayerView::Viz {
            (self.view, self.im.viz) = (PlayerView::Art, true);
        } else if ph.is_some() && !sideways && self.im.viz && self.view == PlayerView::Art {
            (self.view, self.im.viz) = (PlayerView::Viz, false);
        }
        let view = self.view;
        let viz = if sideways { self.im.viz && self.opts.viz_style > 0 } else { view == PlayerView::Viz };
        // A phone held sideways is too short for one column: the cover (or the lyrics or queue) goes beside the controls.
        let short = sideways && c.height() < 600.;
        // A tablet's cover and controls share one column in the middle.
        let tablet = ph.is_some() && c.width() >= 600. && !short;
        let art = view == PlayerView::Art;
        let va = crate::app::anim(owned.ctx(), "pl-view", !art);
        // Sideways, a tablet's cover is beside the controls. Lyrics and the queue take the right half, and the controls move
        // under the cover (`aside`), which stays: there is no compact header (`va`).
        let beside = tablet && sideways;
        let (aside, va) = if beside { (va, 0.) } else { (0., va) };
        // Phone controls keep fixed distances from the bottom edge, drawn together a little on short screens.
        let g = ((c.height() - pt - pb) / 840.).clamp(0.78, 1.);
        // Upright, a tablet's one column is as wide as the tallest cover the controls leave room for.
        let side = if tablet {
            let cover = c.height() - pt - pb - EDGE - 294. * g - 2. * TITLE_GAP;
            (c.width() - cover.max(400.).min(c.width() - 2. * EDGE)) / 2.
        } else {
            side
        };
        // Sideways, that cover is as big as the controls leave room for under it (308), and keeps its size when they are beside it, so
        // opening a list only slides things. Where the width stops it first, `air` spreads the height left over between them.
        let fit = c.height() - pt - pb - EDGE - 308.;
        let left = fit.max(280.).min((c.width() - 3. * EDGE) / 2.);
        let air = (fit - left).max(0.) / 5.;
        // The columns of the lyrics and queue, the cover, and the controls: the same one, except side by side.
        let (x0, x1) = (c.min.x + side, c.max.x - side);
        let (lx0, lx1, ax0, ax1, x0, x1) = if short {
            let cut = crate::phone::layout::cutout(owned.ctx());
            let (l, r) = ((cut[0] + 8.).max(24.), (cut[2] + 8.).max(24.));
            let cw = ((c.width() - l - r - 32.) / 2.).min(420.);
            let (a0, a1) = (c.min.x + l, c.max.x - r - cw - 32.);
            (a0, a1, a0, a1, c.max.x - r - cw, c.max.x - r)
        } else if beside {
            let (a0, a1, l0, l1) = (c.min.x + EDGE, c.min.x + EDGE + left, c.min.x + 2. * EDGE + left, c.max.x - EDGE);
            (l0, l1, a0, a1, lerp(l0..=a0, aside), lerp(l1..=a1, aside))
        } else {
            (x0, x1, x0, x1, x0, x1)
        };
        let w = x1 - x0;
        // Content scrolls under the card's rounded corners, so the corners are masked afterwards with whatever lies behind the card.
        let outer = owned.painter().clone();
        let corners = |bg: Color32| {
            // Glass has the page behind it, not one colour to mask with; everything on it is rounded already.
            if ph.is_none() && !liquid_card {
                round_top_corners(&outer, c, 18., bg);
                round_bottom_corners(&outer, c, 18., bg);
            }
        };

        let empty = self.pl.song().is_none();
        let url = self.pl.song().and_then(|s| s.thumbnail.clone());
        // The card's tints (ink hue, accent, controls) follow the playing cover, whatever the app theme or accent is.
        let tone = url.as_deref().and_then(|u| self.g.tone(u)).flatten();
        let t = match url.as_deref().map(|u| self.g.tone(u)) {
            Some(Some(Some(tone))) => Theme::tinted(tone, true),
            Some(Some(None)) => Theme::idle(true),
            _ => t,
        };
        let blur = url.as_deref().and_then(|u| self.g.card_backdrop(owned.ctx(), u, force));
        let ui = &mut App::region(&mut owned, c);
        let ui_id = ui.scope_id();

        // The whole card scrolls: cover/lyrics/queue slot, then the controls (CTRL_H), then the info cards.
        // `va` morphs the art view (0) into the compact header (1) so the cover and title travel between them.
        // On a phone the controls are for thumbs: bigger and further apart, pinned to the bottom of the screen, with the info cards below the fold.
        let phone = ph.is_some();
        let s = |d: f32, p: f32| if phone { p } else { d };
        // The lyrics/party strip. A phone has it just above the scrubber in every view, and in list views `body_bottom` stops above it.
        // A tablet has it in the mode row, which takes no height. The shortest phones have no room for it sideways.
        let room_h = crate::phone::party_ui::ROOM_H;
        let strip = if phone && !sideways && !tablet { self.room_strip_h(ui.ctx()) } else { 0. };
        // Sideways the title makes way for it, and in a tablet's mode row the output's name does. On the clock of `va`, as opening
        // the lyrics is what mostly takes it away; it shows only in the half where the other is out of its way.
        let has_room = phone && !(short && c.height() < 350.) && self.room_wanted(ui.ctx());
        let room_k = crate::app::anim(ui.ctx(), "pl-room", has_room);
        let room_a = if short || tablet { (room_k * 2. - 1.).max(0.) } else { 1. };
        let strip_h = match view {
            PlayerView::Art => 0.,
            PlayerView::Lyrics if phone && !self.party_strip_applicable(ui.ctx()) => 0.,
            _ => strip,
        };
        // Side by side, the controls take no height from the cover.
        let ctrl_h = if short { 0. } else if phone { pb + 298. * g + 12. } else { 248. };
        let thumb = s(46., PHONE_THUMB);
        // The compact header's top, below the handle and the status bar.
        let ident_y = pt + s(58., 40.);
        let head = if beside { pt + EDGE } else if short { pt + 28. } else { pt + s(118., 40. + PHONE_THUMB + 14.) };
        // The info cards below the fold keep to the columns above them.
        let cards = if short || (tablet && !beside) {
            Rect::from_x_y_ranges(ax0 - 12.0..=x1 + 12., c.y_range())
        } else if beside {
            c.shrink2(vec2(((c.width() - 664.) / 2.).max(44.), 0.))
        } else {
            c
        };
        let cards_h = if empty { 0. } else { self.info_cards(ui, cards, 0., false) };
        // Lyrics/queue body: shrinks (down to 240) so the controls stay on screen in short windows, caps at 380 so tall ones show the cards.
        let body_h = (c.height() - head - ctrl_h - 6.).clamp(s(240., 120.), 380.);
        // Framed covers need room for a margin on top (on desktop, the header buttons' row) and the title row below, so the art
        // view grows past the square.
        // A tablet's card is shorter than it is wide: its art view is what the controls leave, so they stay on screen.
        let art_h = if tablet || short { 0. } else { c.width() + if self.opts.cover_style == 1 { s(78., 42. + pt) } else { 0. } };
        let top_h = lerp(art_h..=head + body_h, va).max(c.height() - ctrl_h - 6. - if phone { 0. } else { cards_h });
        let max_sc = (top_h + ctrl_h + 6. + cards_h - c.height()).max(0.);
        let sc = self.pl.card_scroll.clamp(0., max_sc);
        let body_hit = Rect::from_min_max(pos2(lx0, c.min.y - sc + head), pos2(lx1, c.min.y - sc + top_h));
        let wheel = if ui.rect_contains_pointer(c) { ui.input(|i| i.pointer.hover_pos().filter(|p| art || !body_hit.contains(*p)).map_or(0., |_| i.smooth_scroll_delta.y)) } else { 0. };
        let swipe = if ph.is_some() { self.card_swipe(ui, c, ui_id) } else { 0. };
        let sc = if open > 0.9 { (sc - wheel - swipe).clamp(0., max_sc) } else { sc };
        // A drag that hardly scrolled it leaves no sliver of the info cards showing.
        let sc = if phone && sc > 0. && sc < 12. && swipe == 0. && !ui.input(|i| i.pointer.any_down()) {
            ui.ctx().request_repaint();
            if sc < 0.5 { 0. } else { sc * 0.8 }
        } else {
            sc
        };
        self.pl.card_scroll = sc;
        let base = c.min.y - sc;
        let yb = base + top_h + ctrl_h;

        // The full-bleed cover: across the top, or down the left side of a phone held sideways.
        let square = Rect::from_min_size(pos2(c.min.x, base), egui::Vec2::splat(if short { c.height() } else { c.width() }));

        // Bottom stack, built upward: error line, mode row, volume, transport, scrubber (14px gaps).
        let (modes_y, vol_y, q_y, tr_y, scrub_y) = if short {
            let k = ((c.height() - 70.) / 320.).clamp(0.85, 1.15);
            let modes = yb - 2. - 40. * k;
            let tr = modes - 92. * k;
            let seek = tr - 79. * k - 3.5;
            // No volume or quality: the device has buttons for the one, and there is no room for the other.
            (modes, modes, seek + 21., tr, seek)
        } else if phone {
            // Beside the cover, the title down to the mode row is centred on it: the middle of them is that far up.
            let lift = if beside { ((c.height() - pt - pb) / 2. - 192. * g - 28.).max(0.) * (1. - aside) } else { 0. };
            let floor = yb + 6. - pb - lift;
            // An upright tablet has nothing under the mode row; under a sideways one's cover it is all closer together.
            let gaps = if tablet && !beside { [40. * g, 58. * g, 94. * g, 102. * g] } else { [70. * g, if beside { 60. } else { 44. } * g, 86. * g, 98. * g + 3.5] };
            let gap = |i: usize, tight: f32| lerp(gaps[i]..=tight + air, aside);
            let modes = floor - gap(0, 40.);
            let vol = modes - gap(1, 56.);
            let tr = vol - gap(2, 58.);
            let seek = tr - gap(3, 66.);
            (modes, vol, if tablet { seek + 21. } else { vol - 28. * g }, tr, seek)
        } else {
            let modes = yb - 12. - 28. - 21.;
            let vol = modes + 21. - 42. - 14. - 8.;
            let tr = vol + 8. - 16. - 14. - 18. - 26.;
            (modes, vol, vol - 19., tr, tr + 26. - 52. - 14. - 24.)
        };
        // Lyrics left alone while playing: the controls slide off the bottom and the words take the room.
        // Side by side they stay, as hiding them would give the words no more room.
        let hide = ph.filter(|_| !sideways).map_or(0., |p| {
            let synced = matches!(&self.pl.lyr, Lyr::Done(Some(l)) if !l.lines.is_empty());
            let can = view == PlayerView::Lyrics && matches!(&self.pl.lyr, Lyr::Done(Some(l)) if !l.lines.is_empty()) && sc < 2. && p.e > 0.999;
            lyrics_idle(ui, ui_id.with("pl-idle"), can, can && self.pl.playing && synced)
        });
        let top_ctrl = q_y.min(scrub_y - if strip_h > 0. { 14. + room_h + 8. } else { 22. });
        let drop = hide * (c.max.y - top_ctrl + 24.);
        let scrub = Rect::from_min_size(pos2(x0, scrub_y + drop), vec2(w, 24.));
        let (modes_y, vol_y, q_y, tr_y) = (modes_y + drop, vol_y + drop, q_y + drop, tr_y + drop);
        let body_rest = if strip_h > 0. { scrub_y - 14. - room_h - 8. } else { scrub_y - 40. };
        let body_bottom = if short { c.max.y - 8. } else if beside { modes_y - 34. } else if phone { lerp(body_rest..=c.max.y - pb - 4., hide) } else { scrub_y - 14. };
        // Where the art view's title row ends; the cover dissolves into the backdrop above it.
        let art_gap = if phone && strip > 0. { (96. * g).max(94.) } else { 96. * g };
        let art_gap = if beside { lerp(60.0..=43.5 + air, aside) } else if tablet { TITLE_GAP } else { art_gap };
        let art_bottom = if short { c.max.y + 44. } else if phone { scrub_y + 3.5 - art_gap + 27. } else { body_bottom };
        // The title row in the art view: under the cover, or heading the controls beside it.
        let title_y = if short { scrub_y - lerp(46.0..=44. + room_h, room_k) } else { art_bottom - 27. };
        if phone {
            // Where the lyrics/party strip goes (`room_id`, drawn by `phone_player` over the card): the same place in every view so it never snaps.
            let room = if room_a <= 0. || (strip <= 0. && !short && !tablet) {
                Rect::NOTHING
            } else if tablet {
                // Between the output and the buttons, or up to the controls' edge once those are under the list instead.
                let end = lx1 - if self.opts.viz_style > 0 { 160. } else { 104. };
                Rect::from_min_max(pos2(x0 + 36., modes_y - room_h / 2.), pos2(lerp(end..=x1, aside), modes_y + room_h / 2.))
            } else {
                Rect::from_min_size(pos2(x0, scrub.min.y - 14. - room_h), vec2(w, room_h))
            };
            // Where the lists scroll, for the card's drag zones.
            let list = Rect::from_min_max(pos2(if sideways { lx0 } else { c.min.x }, c.min.y + if sideways { head } else { pt + 108. }), pos2(if sideways { lx1 } else { c.max.x }, body_bottom));
            let rows = if sideways { x0 - 8.0..=x1 + 8. } else { c.min.x..=c.max.x };
            let row = |a: f32, b: f32| Rect::from_x_y_ranges(rows.clone(), a..=b);
            let bars = [row(scrub.min.y - 18., scrub.min.y + 26.), if short { Rect::NOTHING } else { row(vol_y - 20., vol_y + 20.) }, room];
            ui.ctx().data_mut(|d| {
                d.insert_temp(crate::phone::player::body_id(), list);
                d.insert_temp(crate::phone::player::bars_id(), bars);
                d.insert_temp(crate::phone::player::room_id(), (room, room_a));
            });
        }

        // Cover: a square at the top of the art view (a wide video thumbnail floats instead), a 46px thumbnail in the compact header.
        // On a phone held sideways it heads the controls, so the list beside them has the whole height: midway from the
        // list's top to the seek bar, or to the strip over that.
        let ident_top = if short { (base + head + scrub_y - (14. + room_h) * room_k - thumb) / 2. } else { base + ident_y };
        let aspect = url.as_deref().and_then(|u| cover_aspect(ui.ctx(), u, square.size()));
        // A cover that fails to load (a server's URL for a song with no art can 404) must not keep the previous song's cover up
        // forever: the crossfade below only swaps once the new cover has loaded.
        let url = url.filter(|u| aspect.is_some() || !cover_broken(ui.ctx(), u, square.size()));
        let video = aspect.filter(|a| *a > 1.2);
        // "Crop videos" treats a video like a square cover: it is cropped to the square and gets no floating rect.
        let wide = video.filter(|_| self.opts.cover_style != 2);
        // Framed art floats clear of the card's edges and shrinks while paused: every video, and covers too with the
        // "Framed" setting, which alone parks a square one in an inset frame at the top.
        let inset = self.opts.cover_style == 1;
        let framed = inset || wide.is_some() || tablet;
        let scale = pause_scale(ui.ctx(), ui.scope_id().with("pl-shrink"), !self.pl.playing);
        // A video's thumbnail is wide: with videos on, the video itself plays in the floating rect (paced by the audio playhead).
        let videos = self.sources.can("yt", "video");
        #[cfg(feature = "video")]
        let want_vid = (open > 0.5 || ph.is_some()) && !self.im.on && (video.is_some() && videos && self.video_on || self.song_has_video(ui.ctx()));
        #[cfg(not(feature = "video"))]
        let want_vid = (open > 0.5 || ph.is_some()) && !self.im.on && video.is_some() && videos && self.video_on;
        let want = want_vid.then(|| self.pl.song().map(|s| s.vid.clone())).flatten().filter(|v| !v.is_empty());
        #[cfg(feature = "video")]
        let active_vid = if self.im.on { None } else { self.active_video(ui.painter(), want_vid, false) };
        #[cfg(not(feature = "video"))]
        let active_vid: Option<(egui::TextureHandle, f32, f32)> = { let _ = &want; None };
        let frame = active_vid.as_ref().map(|(t, a, _)| (t.clone(), *a));

        // Crossfades: a new cover only replaces the shown one once its cover and blur have loaded; the outgoing layer stays
        // under the incoming one, so the stack is always opaque. The video fades over the cover by `vf`.
        let (ctx, id) = (ui.ctx().clone(), ui.scope_id().with("pl-art"));
        let mut st = ctx.data(|d| d.get_temp::<ArtFade>(id)).unwrap_or_default();
        // Not drawn for a while (collapsed): what it held may be an earlier song's cover, so start on this one, no crossfade.
        let pass = ctx.cumulative_pass_nr();
        if st.seen + 1 < pass {
            st = ArtFade::default();
            st.art.snap(url.clone());
        }
        st.seen = pass;
        if url.as_deref() != st.art.top() && (url.is_none() || ((blur.is_some() || url.as_deref().is_some_and(|u| self.g.tone(u).is_some())) && aspect.is_some())) {

            st.art.show(url.clone(), ctx.input(|i| i.time));
        }
        let covers: Vec<(Option<String>, f32)> = st.art.layers(&ctx, if reduced_motion() { 0. } else { ART_FADE }).into_iter().map(|(u, k)| (u, ease_in_out(k))).collect();
        // How far the newest has come in, and its url.
        let f = covers.last().map_or(1., |l| l.1);
        let top = st.art.top().map(str::to_string);
        let vf = active_vid.as_ref().map_or(0., |v| v.2);
        if frame.is_some() {
            st.last = frame.clone();
        } else if vf == 0. {
            st.last = None;
        }
        let vtex = frame.clone().or(st.last.clone());
        let blurs: Vec<(Option<egui::TextureId>, f32)> = covers.iter().map(|(u, a)| (u.as_deref().and_then(|u| self.g.card_backdrop(&ctx, u, force)), *a)).collect();
        ctx.data_mut(|d| d.insert_temp(id, st.clone()));
        // Queue and lyrics swap the blurred cover for its colour field, laid over it layer for layer.
        // A tablet, whose cover is always framed, has it in every view.
        let listy = tablet || matches!(view, PlayerView::Lyrics | PlayerView::Queue);
        let mk = ease_in_out(ctx.calm_value(ui_id.with("pl-mesh"), listy as u8 as f32, if reduced_motion() { 0. } else { ART_FADE }));
        let meshes: Vec<_> = covers.iter().map(|(u, a)| (u.as_deref().and_then(|u| self.g.card_mesh(u, force)), *a * mk)).filter(|_| mk > 0.).collect();
        let grounds: Vec<_> = blurs.iter().copied().chain(meshes.iter().map(|(m, a)| (m.as_ref().map(|m| m.0), *a))).collect();

        // Ink follows the backdrop on screen (the shown cover, not one still loading). MilkDrop paints over it: light ink.
        // A synced setting can ask for MilkDrop where there is no projectM to run it (iPad, iPhone): bars then.
        let viz_style = match self.opts.viz_style.max(1) {
            crate::viz::MILKDROP if !crate::viz_pm::available() => 1,
            s => s,
        };
        let milk = viz && viz_style == crate::viz::MILKDROP;
        let bright = !milk && top.as_deref().is_some_and(|u| self.g.card_light(u, force));
        let light = ctx.calm_value(ui_id.with("pl-ink"), if bright { 1. } else { 0. }, 0.4);
        let mut it = card_ink(t, tone, light, phone);
        // Non-additive theme for `liquid::surface` tints and fallbacks (`blended` uses premultiplied alpha=0 on dark backdrops).
        let lt = if milk { Theme::new(0., 0., 0., true) } else { card_ink(t, tone, light, false) };
        // Over MilkDrop, ink is neutral grey (additive on phone, plain on desktop) so the preset colours it rather than the cover.
        if milk {
            if phone {
                it = blended(Theme::new(0., 0., 0., true), 0.);
                let muted = Color32::from_gray(102).additive();
                (it.tm, it.tf) = (muted, muted);
            } else {
                let base = Theme::new(0., 0., 0., true);
                let muted = oklch(0.82, 0., 0.);
                it = Theme { tm: muted, tf: muted, ..base };
            }
        }

        // Backdrop: the blurred, dimmed cover lined up with the art view's square cover and reflected below it. Scrolls with the card.
        let (bf, seen) = ph.map_or((1., c), |p| (p.fade, p.seen));
        let lit = top.as_deref().map_or(1., |u| crate::gfx::cover_shown(&ctx, u, square.size()));
        let plain = egui::TextureId::default();
        let over_plain = grounds.iter().enumerate().map(|(i, &(tex, a))| (tex.unwrap_or(plain), if tex.is_none() { 0. } else if i + 1 == blurs.len() { a * lit } else { a }));
        let layers = crate::gfx::stack(std::iter::once((plain, 1.)).chain(over_plain).collect::<Vec<_>>());
        // On glass it is a stain in the pane: thinner, but not where its ink is the opposite of what the page would call for.
        let veil = if !liquid_card { 1. } else if lt.dark == behind_dark { 0.55 } else { 0.85 };
        if liquid_card {
            crate::liquid::surface(&under, &lt, c, crate::glass::rounded((c.width(), c.height()), 20.), 20., crate::liquid::MaterialKind::Regular, 1., None, None);
            ctx.data_mut(|d| d.insert_temp(head_theme_id(), lt));
        }
        for l in &layers {
            let a = bf * veil * l.share(bf * veil);
            if l.tex == plain {
                ui.painter().rect_filled(seen, rr, t.s1.gamma_multiply(a));
            } else {
                egui::Image::new(sized(l.tex, 1.)).fit_to_exact_size(seen.size()).uv(backdrop_uv(square, seen)).corner_radius(rr).tint(Color32::WHITE.gamma_multiply(a)).paint_at(ui, seen);
            }
        }
        if liquid_card {
            under.rect_stroke(c, rr, egui::Stroke::new(1., Color32::WHITE.gamma_multiply(if lt.dark { 0.11 } else { 0.55 })), egui::StrokeKind::Inside);
        }

        if !phone && crate::finish::alpha() < 1. && blurs.iter().any(|b| b.0.is_some()) {
            // The whole card counts as artwork: window opacity leaves it solid. Empty, it fades like any other card.
            let mut m = egui::Mesh::default();
            let shape = egui::epaint::RectShape::filled(c, rr, Color32::WHITE);
            egui::epaint::Tessellator::new(ui.ctx().pixels_per_point(), Default::default(), [1, 1], Vec::new()).tessellate_rect(&shape, &mut m);
            crate::finish::solid(ui.painter(), m);
        }

        // MilkDrop fills the whole card, under everything else.
        let vz = crate::app::anim(ui.ctx(), "pl-viz", milk);
        if phone && ph.is_some_and(|p| p.e > 0.05) {
            crate::phone::player::set_backdrop(&ctx, Some(crate::phone::player::Backdrop { art: grounds.clone(), anchor: square, milk: vz, card: c }));
        }
        if vz > 0.01 {
            crate::viz_pm::paint(ui, c, &crate::viz::pcm(&self.pl.engine), vz * bf, (seen, rr.nw as f32));
        }
        if vz > 0.01 && sideways {
            // There is text everywhere.
            ui.painter().rect_filled(seen, rr, Color32::from_black_alpha((90. * vz * bf) as u8));
        } else if vz > 0.01 {
            // Darkens only behind the header and the controls (nothing in between) so white text stays readable over bright presets.
            let mut m = egui::Mesh::default();
            let stops = [(c.min.y, 0.6), (c.min.y + 80., 0.5), (c.min.y + 140., 0.), (scrub.min.y - 80., 0.), (scrub.min.y - 14., 0.62), (c.max.y, 0.72)].map(|(y, a)| (y.clamp(c.min.y, c.max.y), a));
            for (s, w) in stops.windows(2).enumerate() {
                for i in (s > 0) as usize..=6 {
                    let k = i as f32 / 6.;
                    let e = k * k * (3. - 2. * k);
                    let (y, a) = (w[0].0 + (w[1].0 - w[0].0) * k, (w[0].1 + (w[1].1 - w[0].1) * e) * vz * open);
                    for x in [c.min.x, c.max.x] {
                        m.colored_vertex(pos2(x, y), Color32::from_black_alpha((a * 255.) as u8));
                    }
                    let n = m.vertices.len() as u32;
                    if n >= 4 {
                        m.indices.extend([n - 4, n - 3, n - 1, n - 4, n - 1, n - 2]);
                    }
                }
            }
            ui.painter().add(m);
        }

        // A video's real ratio differs from its thumbnail's: it is remembered per video, and never eased thumbnail <-> video.
        let known = want.is_some().then(|| self.pl.song().and_then(|s| ctx.data(|d| d.get_temp::<f32>(vratio_id(&s.vid))))).flatten();
        let wide_a = wide.map(|a| frame.as_ref().map(|f| f.1).or(known).unwrap_or(a));
        // Desktop framed art starts below the header buttons: 10 margin + 32 button + 12.
        // With the header buttons on the left, where this is playing from takes a line under them.
        let below = !phone && self.opts.custom_titlebar && crate::glass::liquid_on() && self.pl.from_label().is_some();
        let art_top = if tablet { EDGE } else if short { 50. } else { s(if below { 76. } else { 54. }, (x0 - c.min.x).max(12.)) };
        let geom = ArtGeom { square, x0: ax0, x1: ax1, base: base + pt, top: art_top, body_bottom: if beside { base + pt + EDGE + fit.min(left) + 60. } else if tablet { title_y - TITLE_GAP + 60. } else { art_bottom } };
        let ArtRect { mut start, wa, fl } = art_rect(&ctx, id, &geom, wide_a, framed, scale);
        if beside {
            // Centred in the height until the controls are under it.
            start = start.translate(vec2(0., ((c.height() - pt - pb - fit.min(left)) / 2. - EDGE) * (1. - aside)));
        }
        let vb = crate::app::anim(&ctx, "pl-viz-behind", sideways && viz && !milk);
        if vb > 0. {
            let lv = crate::viz::levels(&ctx, &self.pl.engine);
            crate::viz::repaint(&ctx, &lv);
            let (area, a) = immersive::stage(viz_style, c, start, vb);
            // Fainter than in fullscreen: there is more text over it.
            crate::viz::draw(ui.painter(), viz_style, area, &lv, it.tx.gamma_multiply(0.6 * a * vb * open));
        }
        // A video keeps its shape in the compact header too.
        let small = Rect::from_min_size(pos2(x0, ident_top), vec2(thumb * wa, thumb));
        let cr = Rect::from_min_max(start.min.lerp(small.min, va), start.max.lerp(small.max, va));
        // Opening from the mini pill: the cover grows out of the pill's own. Pure functions of `e`, so dragging the player scrubs it.
        let (cr, flight) = match ph.filter(|p| p.e < 0.999) {
            Some(p) => {
                let dest = cr.translate(vec2(0., -p.shift));
                let (rise, grow) = flight_curves(p.e, p.leaving, va);
                let (a, b) = (p.from, dest);
                let min = pos2(lerp(a.min.x..=b.min.x, grow), lerp(a.min.y..=b.min.y, rise));
                (Rect::from_min_size(min, vec2(lerp(a.width()..=b.width(), grow), lerp(a.height()..=b.height(), grow))), grow)
            }
            None => (cr, 1.),
        };
        // A sideways drag leans framed art after the finger (decays to 0 at landing so handoff is exact).
        let cr = match ph {
            Some(_) if art || beside => cr.translate(vec2(self.phone.anim.lean.x * fl * flight, 0.)),
            _ => cr,
        };
        let (r0, b0) = (lerp(rr.nw as f32..=12., fl), lerp(0.0..=12., fl));
        // It lands on the pill's own radius, which shrinks with the pill when docked.
        let pill_r = ph.map_or(crate::phone::mini::ART_R, |p| p.from.height() * crate::phone::mini::ART_R / crate::phone::mini::ART);
        let (top_r, bot_r) = (lerp(lerp(r0..=6., va)..=pill_r, 1. - flight).round() as u8, lerp(lerp(b0..=6., va)..=pill_r, 1. - flight).round() as u8);
        let shown = if ph.is_some() { 1. } else { lerp(1.0..=open, va) };
        let cr_corners = CornerRadius { nw: top_r, ne: top_r, sw: bot_r, se: bot_r };
        let tint = Color32::WHITE.gamma_multiply(shown);
        // In the queue the header is part of the list: skipping moves songs through it, so it neither crossfades nor, while a song
        // is travelling, draws anything of its own.
        let in_queue = view == PlayerView::Queue && va > 0.99 && !empty && !short;
        let flying = in_queue && !self.pl.qflight(ui.input(|i| i.time)).is_empty();
        let (f, vf) = if flying { (0., 0.) } else if in_queue { (1., vf) } else { (f, vf) };
        // In flight the cover is not cut off by the shrinking card.
        let clip = ui.clip_rect();
        if flight < 1. {
            ui.set_clip_rect(ui.ctx().content_rect());
        }
        if fl > 0. && ph.is_none() {
            shadow(ui.painter(), cr, 12., 8, 28, (90. * fl * (1. - va)) as u8);
        }
        // A cropped cover dissolves into the backdrop and has no edge of its own. One hairline for them all, which comes in as
        // the cover is framed or shrinks into the header or the mini pill, as an album's does on its way home.
        let hairline = fl.max(va).max(1. - flight);
        // Dissolves the cover's lower half into the backdrop already painted behind it; composited as one stack so track
        // transitions never double-fade or snap, and eased across the full open animation so it never pops in at the end.
        let dis = (1. - va * 2.).max(0.) * ph.map_or(1., |p| ease_in_out(p.e.clamp(0., 1.)));
        // Its right half on a phone held sideways, where the controls are beside it.
        let half = cr.height() * 0.5;
        let fade = (!framed && dis > 0.).then_some(if short { ([0., 0., 0., half], [0., 0., 0., dis]) } else { ([0., half, 0., 0.], [0., dis, 0., 0.]) });
        let mut stack_covers: Vec<(&str, f32)> = Vec::new();
        if in_queue {
            if let Some(u) = url.as_deref() {
                stack_covers.push((u, f));
            }
        } else {
            for (u, a) in &covers[..covers.len().saturating_sub(1)] {
                if let Some(u) = u.as_deref() {
                    stack_covers.push((u, *a));
                }
            }
            if let Some(u) = top.as_deref() {
                stack_covers.push((u, f));
            }
        }
        let vid = vtex.as_ref().filter(|_| vf > 0.).map(|(tex, a)| (tex.id(), *a, vf));
        if stack_covers.is_empty() && vid.is_none() {
            if url.is_none() && empty {
                icon(ui, icon!("song"), square.center(), 72., it.tf.gamma_multiply(1. - va));
            } else if url.is_none() && !flying {
                ui.painter().rect_filled(cr, cr_corners, it.s3.gamma_multiply(shown));
            }
        } else {
            crate::gfx::paint_covers(ui, &stack_covers, vid, cr, cr_corners, tint, fade);
        }
        if url.is_some() && hairline > 0.001 {
            crate::gfx::glint(ui, cr, cr_corners, tint.gamma_multiply(hairline));
        }
        #[cfg(feature = "video")]
        if want.is_some() && self.video.as_ref().is_some_and(|v| v.waiting(self.pl.heard(), self.pl.dur())) {
            let time = ctx.input(|i| i.time) as f32;
            ui.painter().rect_filled(cr, cr_corners, Color32::BLACK.gamma_multiply(0.35 * shown));
            crate::page::spinner(ui.painter(), cr.center(), (cr.height() * 0.1).clamp(8., 16.), time, Color32::WHITE);
        }
        ui.set_clip_rect(clip);
        if let Some(u) = self.pl.next_song().and_then(|s| s.thumbnail.as_deref()) {
            preload_cover(ui.ctx(), u, square.size());
            let _ = self.g.card_backdrop(ui.ctx(), u, force);
        }
        if let (Some(p), false) = (ph, framed || short) {
            // Keeps the status bar readable over a bright full-bleed cover, easing smoothly across the open animation.
            let k = ease_in_out(p.e.clamp(0., 1.));
            fade_up(&ui.painter().clone(), Rect::from_min_size(c.min, vec2(c.width(), pt + 70.)), Color32::from_black_alpha((110. * (1. - va) * k) as u8));
        }
        // The header on a full-bleed cover: ink by how bright the cover is right there, on a soft fade of the opposite shade.
        let on_cover = if url.is_some() && !short { (1. - va) * (1. - fl) } else { 0. };
        let top_light = ctx.calm_value(ui_id.with("pl-top-ink"), top.as_deref().is_some_and(|u| self.g.top_light(u)) as u8 as f32, 0.4);
        if !phone && on_cover > 0. && self.pl.from_label().is_some() {
            let veil = Color32::BLACK.lerp_to_gamma(Color32::WHITE, top_light).gamma_multiply(0.55 * on_cover * open);
            let r = Rect::from_min_size(cr.min, vec2(cr.width(), 110.));
            // Eased, so that its end doesn't show, and clear of the card's round corners.
            let mut m = egui::Mesh::default();
            const N: u32 = 24;
            for i in 0..=N {
                // Rows bunch up at the top, where the corner curves.
                let k = (i as f32 / N as f32).powi(2);
                let y = r.min.y + r.height() * k;
                let inset = { let d = (top_r as f32 - (y - r.min.y)).max(0.); top_r as f32 - (top_r as f32 * top_r as f32 - d * d).max(0.).sqrt() };
                let col = veil.gamma_multiply((1. - k) * (1. - k) * (1. + 2. * k));
                m.colored_vertex(pos2(r.min.x + inset, y), col);
                m.colored_vertex(pos2(r.max.x - inset, y), col);
                if i > 0 {
                    let n = 2 * i;
                    m.indices.extend([n - 2, n - 1, n + 1, n - 2, n + 1, n]);
                }
            }
            ui.painter().add(m);
        }
        let from_ink = it.tx.lerp_to_gamma(Color32::WHITE.lerp_to_gamma(Color32::from_gray(18), top_light), on_cover);
        if open < 0.02 {
            corners(behind);
            return;
        }
        ui.set_opacity(open);
        let p = ui.painter().clone();

        // Right-click on the cover in the art view opens the track menu; applied once the drawing borrows end.
        let mut pending_menu: Option<(egui::Pos2, Target)> = None;
        let mut pending_save: Option<Vec<Track>> = None;
        let mut menu_btn = None;
        let mut cover_click = false;
        if va < 0.5 {
            let hit = ui.interact(cr, ui.scope_id().with("pl-cover"), Sense::click());
            if let (true, Some(pos), Some(s)) = (hit.menu_click(), hit.interact_pointer_pos(), self.pl.song()) {
                pending_menu = Some((pos, Target::Track(s.track())));
            }
            // Tapping the cover goes where the top row does.
            if self.pl.from_label().is_some_and(|l| l.2 != FromTap::Nothing) {
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                cover_click = hit.clicked() && !hit.menu_click();
            }
        }
        if videos && video.is_some() && va < 0.5 && cfg!(feature = "video") {
            let over = ui.rect_contains_pointer(cr) || ph.is_some();
            self.video_controls(ui, cr, framed, art_bottom, over);
        }

        // Local ColorDodge against the tiled/mirrored blurred backdrop (matching BitChord's vibrantChrome) without FBOs:
        // samples the exact backdrop pixel underneath each icon or bar segment.
        let buv = backdrop_uv(square, c);
        let grids: Vec<_> = covers.iter().filter_map(|(u, a)| Some((self.g.card_samples(u.as_deref()?, force)?, *a))).chain(meshes.into_iter().filter_map(|(m, a)| Some((m?.1, a)))).collect();
        let sample_bg = |pos: egui::Pos2| -> Option<[f32; 3]> {
            if milk || c.width() <= 0. || c.height() <= 0. {
                return None;
            }
            let u = lerp(buv.min.x..=buv.max.x, (pos.x - c.min.x) / c.width());
            let v = lerp(buv.min.y..=buv.max.y, (pos.y - c.min.y) / c.height());
            let uv = pos2(u, v);
            grids.iter().fold(None, |under: Option<[f32; 3]>, (g, a)| {
                let n = g.sample(uv);
                Some(under.map_or(n, |o| std::array::from_fn(|i| o[i] + (n[i] - o[i]) * a)))
            })
        };
        let dodge_at = |pos: egui::Pos2, ink: f32, solid: bool| -> Color32 {
            let light_col = if solid { it.tx } else { it.tm };
            if light >= 0.99 {
                return light_col;
            }
            let dark_col = if milk {
                Color32::from_gray((ink * 255.).round() as u8).additive()
            } else if let Some(bg) = sample_bg(pos) {
                crate::gfx::lift_oklab(bg, solid)
            } else {
                Color32::from_gray((ink * 255.).round() as u8).additive()
            };
            if light > 0.01 { dark_col.lerp_to_gamma(light_col, light) } else { dark_col }
        };
        let track_at = |pos: egui::Pos2| -> Color32 {
            if light >= 0.99 {
                return track_ink(it.tx);
            }
            let base = dodge_at(pos, 0.69, true);
            if milk { track_ink(base) } else { base.gamma_multiply(0.24) }
        };
        let scrub_fill = dodge_at(scrub.center(), 0.69, true);
        let scrub_grad = !self.opts.viz_wave && !milk && light < 0.99 && top.is_some();
        if scrub_grad {
            let pl = &mut self.pl;
            let dur = pl.dur();
            let seek = bar_hit_grad(
                ui,
                "scrub",
                Rect::from_min_size(scrub.min, vec2(scrub.width(), s(4., 7.))),
                |x| track_at(pos2(x, scrub.min.y + s(2., 3.5))),
                |x| dodge_at(pos2(x, scrub.min.y + s(2., 3.5)), 0.69, true),
                pl.frac(),
                true,
                &pl.engine.cached(dur),
                s(6., 8.),
            );
            if let Some(f) = seek {
                pl.pos = f * dur;
                pl.scrub = true;
            } else if pl.scrub {
                pl.scrub = false;
                pl.seek(pl.pos);
            }
        } else {
            self.scrub_bar(ui, scrub, &Theme { tx: scrub_fill, ..it }, s(4., 7.), s(6., 8.));
        }
        let fade = self.fade();
        let (show_devs, mirror) = (ph.is_none() && self.devices_shown(), self.mirror_of());
        let pl = &mut self.pl;
        let dur = pl.dur();
        let (title, artist, album) = pl.song().map_or_else(|| ("Nothing playing".to_string(), "Pick a song to start listening".to_string(), String::new()), |s| (s.title.clone(), s.artist_line().to_string(), s.album.clone()));

        p.text(pos2(x0, scrub.min.y + s(17., 21.)), Align2::LEFT_CENTER, clock(pl.pos), font(s(11., 12.)), it.tf);
        p.text(pos2(x1, scrub.min.y + s(17., 21.)), Align2::RIGHT_CENTER, format!("−{}", clock((dur - pl.pos).max(0.))), font(s(11., 12.)), it.tf);

        // Spread across the width like the mode row below, so resizing the player keeps them evenly spaced.
        // Closer in where shuffle and repeat have the ends, `mode_x` from the middle.
        let mode_x = (w / 2. - 20.).min(300.);
        // Sideways phones and tablets have shuffle and repeat there, and lyrics and queue in the right corner.
        let inline = tablet || short;
        let reach = if inline { mode_x * 0.55 } else { w * 0.35 };
        let tr_x = [x0 + w * 0.5 - reach, x0 + w * 0.5, x0 + w * 0.5 + reach];
        let buffering = pl.buffering();
        let glass_buttons = self.opts.player_glass_buttons && crate::glass::liquid_on();
        if glass_buttons || (ph.is_none() && crate::glass::liquid_on()) {
            crate::glass::new_layer(ui.ctx());
        }
        if glass_buttons {
            let alpha = ui.opacity();
            let side_sz = s(44., 64.);
            let side_ic = s(22., 36.);
            let play_sz = s(56., 80.);
            let play_ic = s(46., 70.);
            for (i, ic) in [(0usize, icon!("rw")), (2usize, icon!("ff"))] {
                let at = pos2(tr_x[i], tr_y);
                let disabled = empty || (i == 0 && pl.neighbour(1.).is_none()) || (i == 2 && pl.neighbour(-1.).is_none());
                let ink = if disabled { it.tf.gamma_multiply(0.5) } else { it.tx };
                let hit = glass_circle_button(ui, &lt, ("tr", i), at, side_sz, ic, side_ic, ink, None, alpha * if disabled { 0.5 } else { 1.0 }, !disabled);
                if !disabled && hit.clicked() {
                    if i == 0 {
                        pl.prev(ui.ctx());
                    } else {
                        pl.next(ui.ctx());
                    }
                }
            }
            let at = pos2(tr_x[1], tr_y);
            let fill = if empty { lt.tf } else { lt.tx };
            let ink = if empty { lt.s0.gamma_multiply(0.5) } else { lt.s0 };
            if glass_play_button(ui, &lt, ("tr", 1usize), at, play_sz, play_ic, fill, ink, pl.playing, buffering, !empty).clicked() && !empty {
                pl.toggle(ui.ctx());
            }
        } else {
            for (i, (ic, sz)) in [(icon!("rw"), s(34., 42.)), ("", s(46., 70.)), (icon!("ff"), s(34., 42.))].into_iter().enumerate() {
                let col = if i == 1 && buffering { Color32::TRANSPARENT } else if empty { it.tf } else { it.tx };
                if i == 1 && buffering {
                    crate::page::spinner(ui.painter(), pos2(tr_x[i], tr_y), s(14., 20.), ui.input(|i| i.time) as f32, it.tx);
                }
                let at = pos2(tr_x[i], tr_y);
                if (i == 0 && pl.neighbour(1.).is_none()) || (i == 2 && pl.neighbour(-1.).is_none()) {
                    icon(ui, ic, at, sz, it.tf.gamma_multiply(0.5));
                    continue;
                }
                let hit = if i == 1 { play_button(ui, ("tr", i), at, s(52., 80.), sz, col, pl.playing) } else { glyph_button(ui, ("tr", i), at, s(52., 72.), ic, sz, col) };
                if hit.clicked() {
                    match i {
                        0 => pl.prev(ui.ctx()),
                        1 => pl.toggle(ui.ctx()),
                        _ => pl.next(ui.ctx()),
                    }
                }
            }
        }

        if let Some((ic, label)) = pl.quality_label().filter(|_| !short) {
            let font = font(11.);
            let tw = text_w(ui.painter(), &label, font.clone());
            let x = (x0 + x1) / 2. - (tw + 18.) / 2.;
            icon(ui, ic, pos2(x + 6., q_y), 12., it.tm);
            ui.painter().text(pos2(x + 18., q_y), Align2::LEFT_CENTER, label, font, it.tm);
        }
        // Sleep timer chip, right-aligned on the quality line; the menu shares `App::sleep` with Settings.
        if ph.is_none() {
            let label = self.sleep.chip();
            let on = label.is_some();
            let font = font(11.);
            let tw = label.as_ref().map_or(0., |l| text_w(ui.painter(), l, font.clone()) + 4.);
            let r = Rect::from_center_size(pos2(x1 - (tw + 28.) / 2., q_y), vec2(tw + 28., 26.));
            if on {
                ui.painter().rect_filled(r, rad(13.), it.tx.gamma_multiply(0.24));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            let col = if on { it.tx } else { it.tm };
            let resp = press(ui, "sleep-chip", r);
            icon(ui, if on { icon!("moonf") } else { icon!("moon") }, pos2(r.min.x + 14., q_y), 14., col);
            if let Some(l) = label {
                ui.painter().text(pos2(r.min.x + 25., q_y), Align2::LEFT_CENTER, l, font, col);
            }
            if resp.tip(&self.t, "Sleep timer").clicked() {
                self.sleep_menu = !self.sleep_menu;
            }
            let timed = matches!(self.sleep, crate::sleep::Sleep::At(..));
            let slot = self.sleep.slot();
            let (off, eos) = (matches!(self.sleep, crate::sleep::Sleep::Off), matches!(self.sleep, crate::sleep::Sleep::EndOfSong(..)));
            let offer = crate::sleep::offer(&self.opts);
            if offer.is_some() {
                ui.painter().circle_filled(pos2(r.min.x + 20., q_y - 7.), 3., it.ax);
            }
            let move_label = offer.map(|(_, to)| format!("Move bedtime to {}", crate::sleep::hhmm(to)));
            let mut items = vec![Item::Heading(if on { "Sleep timer on" } else { "Sleep timer" }), Item::Check(0, "Off", off), Item::Check(1, "15 min", slot == 1), Item::Check(2, "30 min", slot == 2), Item::Check(3, "60 min", slot == 3), Item::Check(4, "End of this song", eos)];
            if let Some(l) = &move_label {
                items.push(Item::Divider);
                items.push(Item::Action(7, l, None));
            }
            if on {
                items.push(Item::Divider);
                if timed {
                    items.push(Item::Action(5, "+10 min", None));
                }
                items.push(Item::Action(6, "Turn off", None));
            }
            if let Some(i) = crate::menu::show(ui.ctx(), &self.t, "sleep-menu", &mut self.sleep_menu, pos2(r.max.x - 232., r.max.y + 6.), r, &items) {
                self.sleep_menu = false;
                if i == 7 {
                    if let Some((wk, to)) = offer {
                        crate::sleep::accept(&mut self.opts, wk, to);
                    }
                } else if i == 5 {
                    self.sleep.extend_by(600);
                } else if let Some(n) = crate::sleep::Sleep::pick(if i == 6 { 0 } else { i }, pl.song().map(|s| (s.title.as_str(), s.artist.as_str()))) {
                    self.sleep = n;
                }
            }
        }
        if !short {
            icon(ui, icon!("vlo"), pos2(x0 + 8., vol_y), 16., dodge_at(pos2(x0 + 8., vol_y), 0.67, false));
            icon(ui, icon!("vhi"), pos2(x1 - 8., vol_y), 16., dodge_at(pos2(x1 - 8., vol_y), 0.67, false));
            let vol_rect = Rect::from_min_max(pos2(x0 + 26., vol_y - s(2., 3.5)), pos2(x1 - 26., vol_y + s(2., 3.5)));
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let sys_vol = !self.opts.independent_volume && pl.remote.is_none();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let sys_vol = false;
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let shown_vol = if sys_vol { sys_volume_display(ui.ctx(), "player-vol") } else { self.volume };
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let shown_vol = self.volume;
            let vol_hit = bar_hit_grad(
                ui,
                "vol",
                vol_rect,
                |x| track_at(pos2(x, vol_y)),
                |x| dodge_at(pos2(x, vol_y), 0.69, true),
                shown_vol,
                false,
                &[],
                6.,
            );
            if sys_vol {
                #[cfg(any(target_os = "android", target_os = "ios"))]
                sys_volume_commit(ui.ctx(), "player-vol", vol_hit);
            } else if let Some(v) = vol_hit {
                self.volume = v;
                pl.engine.set_volume(v * fade);
            }
        }

        // Mode row: lyrics | shuffle, repeat, endless | queue. With `inline`, lyrics and queue are in the right corner,
        // shuffle and repeat at the ends of the transport, and endless heads the queue.
        let modes = [(icon!("shuf"), pl.shuffle), (if pl.repeat == 2 { icon!("rep1") } else { icon!("rep") }, pl.repeat != 0), (icon!("inf"), pl.endless)];
        let mut mode_click = None;
        let corner = if short { x1 } else { lx1 };
        let (left_cx, right_cx) = if inline { (corner - 70., corner - 14.) } else { (x0 + w * 0.07, x1 - w * 0.07) };
        if glass_buttons {
            let alpha = ui.opacity();
            let active_tint = glass_active_tint(&lt);
            let mode_sz = s(36., 44.);
            let mode_ic = s(18., 22.);
            for (i, (v, ic, cx)) in [(PlayerView::Lyrics, icon!("lyr"), left_cx), (PlayerView::Queue, icon!("que"), right_cx)].into_iter().enumerate() {
                let on = view == v;
                let col = if on { it.tx } else { dodge_at(pos2(cx, modes_y), 0.67, false) };
                if glass_circle_button(ui, &lt, ("mode", i), pos2(cx, modes_y), mode_sz, ic, mode_ic, col, on.then_some(active_tint), alpha, true).clicked() {
                    self.view = if on { PlayerView::Art } else { v };
                    pl.scroll = 0.;
                    pl.qscroll = 0.;
                }
            }
            let step = (w * 0.86 / 4.).clamp(s(40., 46.), 60.);
            for (i, (ic, on)) in modes.into_iter().take(if inline { 2 } else { 3 }).enumerate() {
                let at = if inline { pos2(tr_x[1] + [-mode_x, mode_x][i], tr_y) } else { pos2(tr_x[1] + (i as f32 - 1.0) * step, modes_y) };
                if glass_circle_button(ui, &lt, ("pm", i), at, mode_sz, ic, mode_ic, if on { it.tx } else { it.tm }, on.then_some(active_tint), alpha, true).clicked() {
                    mode_click = Some(i);
                }
            }
        } else {
            for (i, (v, ic, icf, cx)) in [(PlayerView::Lyrics, icon!("lyr"), icon!("lyrtile"), left_cx), (PlayerView::Queue, icon!("que"), icon!("quetile"), right_cx)].into_iter().enumerate() {
                let r = Rect::from_center_size(pos2(cx, modes_y), vec2(s(44., 56.), s(38., 48.)));
                let on = view == v;
                let col = dodge_at(r.center(), if on { 0.72 } else { 0.67 }, on);
                if glyph_button(ui, ("mode", i), r.center(), s(44., 56.), if on { icf } else { ic }, s(18., 22.) / if on { 0.68 } else { 1. }, col).clicked() {
                    self.view = if on { PlayerView::Art } else { v };
                    pl.scroll = 0.;
                    pl.qscroll = 0.;
                }
            }
            if inline {
                for (i, (ic, on)) in modes.into_iter().take(2).enumerate() {
                    let at = pos2(tr_x[1] + [-mode_x, mode_x][i], tr_y);
                    if on {
                        p.circle_filled(at, 20., it.tx.gamma_multiply(0.24));
                    }
                    if glyph_button(ui, ("pm", i), at, 48., ic, 24., if on { it.tx } else { it.tm }).clicked() {
                        mode_click = Some(i);
                    }
                }
            } else {
                let pw = (tr_x[2] - tr_x[0] - s(44., 56.) - s(24., 8.)).min(s(150., 184.));
                let pill = Rect::from_center_size(pos2(tr_x[1], modes_y), vec2(pw, s(38., 40.)));
                let seg_w = pill.width() / 3.;
                let pr = (pill.height() / 2.) as u8;
                let desktop_liquid = !phone && crate::glass::liquid_on();
                let pm_bd = if desktop_liquid {
                    let corner = crate::glass::capsule((pill.width(), pill.height()));
                    Some(crate::liquid::surface_adaptive(
                        &p,
                        &lt,
                        ui.scope_id().with("pm-pill"),
                        pill,
                        corner,
                        pill.height() * 0.5,
                        crate::liquid::MaterialKind::Clear,
                        ui.opacity(),
                        None,
                        None,
                        true,
                    ))
                } else {
                    p.rect_filled(pill, rad(pr as f32), it.s2.gamma_multiply(GLASS));
                    None
                };
                for (i, (ic, on)) in modes.into_iter().enumerate() {
                    let r = Rect::from_min_size(pos2(pill.min.x + i as f32 * seg_w, pill.min.y), vec2(seg_w, pill.height()));
                    let cr = CornerRadius { nw: if i == 0 { pr } else { 0 }, sw: if i == 0 { pr } else { 0 }, ne: if i == 2 { pr } else { 0 }, se: if i == 2 { pr } else { 0 } };
                    if on {
                        p.rect_filled(r, cr, it.tx.gamma_multiply(0.24));
                    }
                    if i > 0 {
                        p.rect_filled(Rect::from_min_size(r.min, vec2(1., r.height())), 0., if phone || desktop_liquid { it.tx.gamma_multiply(0.12) } else { it.s0.gamma_multiply(GLASS) });
                    }
                    let raw_ink = if on { it.tx } else { it.tm };
                    let ink = pm_bd.map_or(raw_ink, |bd| bd.adapt_ink(&lt, raw_ink));
                    if glyph_button(ui, ("pm", i), r.center(), r.height().min(seg_w), ic, s(20., 24.), ink).clicked() {
                        mode_click = Some(i);
                    }
                }
            }
        }
        // The visualizer is beside them.
        let mut viz_click = false;
        if inline && self.opts.viz_style > 0 {
            let at = pos2(left_cx - 56., modes_y);
            let r = if glass_buttons {
                glass_circle_button(ui, &lt, "viz", at, 44., icon!("viz"), 22., if viz { it.tx } else { dodge_at(at, 0.67, false) }, viz.then_some(glass_active_tint(&lt)), ui.opacity(), true)
            } else {
                let (ic, size, ink) = if viz { (icon!("viztile"), 22. / 0.68, 0.72) } else { (icon!("viz"), 22., 0.67) };
                glyph_button(ui, "viz", at, 56., ic, size, dodge_at(at, ink, viz))
            };
            if let (true, Some(pos)) = (r.menu_click(), r.interact_pointer_pos()) {
                self.ctx_menu = Some((pos, crate::menu::Target::VizStyle));
            }
            viz_click = r.clicked();
        }
        match mode_click {
            Some(0) => pl.toggle_shuffle(),
            Some(1) => pl.toggle_repeat(),
            Some(_) => pl.toggle_endless(),
            None => {}
        }

        if phone {
            // The running sleep timer sits clear above the seek bar; the output's name under the mode row.
            let sleep_y = if short {
                base + 22.
            } else if beside || (art && (tablet || strip > 0.)) {
                art_bottom - 56. - 26.
            } else if strip > 0. {
                scrub.min.y - 14. - room_h - 26.
            } else {
                scrub.min.y - 34.
            };
            crate::phone::sleep_ui::sleep_chip(ui, &self.sleep, pos2(if short { x1 - 100. } else { x0 }, sleep_y), it.tx);
            if inline {
                // In line with the lyrics and queue buttons; just its icon when a tablet has the strip there too.
                let named = if tablet { (1. - room_k * 2.).max(0.) } else { 1. };
                crate::phone::output_ui::caption(ui, &it, pos2(x0, modes_y), lerp(w - 166.0..=w, aside), Some(named), mirror.clone());
            } else {
                crate::phone::output_ui::caption(ui, &it, pos2((x0 + x1) / 2., modes_y + 46. * g), w, None, mirror.clone());
            }
        }

        // Header: album name (compact views) + hide/expand/viz/devices controls.
        let desk_liquid = !phone && crate::glass::liquid_on();
        // When the window controls capsule floats over the player's top-right corner, move player header controls to the top-left
        // on the same row, 10pt in from the card's edges.
        let left_cluster = desk_liquid && self.opts.custom_titlebar;
        let top = base + pt + 12.;
        let (hide_at, step_x) = if left_cluster { (pos2(c.min.x + 26., base + 26.), 38.) } else { (pos2(x1 - 16., top + 16.), -38.) };
        if desk_liquid {
            crate::glass::new_layer(ui.ctx());
        }
        // A phone has a grab handle instead of the header buttons; its menu sits by the title.
        let hide_hit = if desk_liquid {
            glass_circle_button(ui, &lt, "hide", hide_at, 32., icon!("colr"), 16., it.tx, None, ui.opacity(), true).clicked()
        } else {
            if va < 0.99 && !phone {
                let disc = disc_fill(light).gamma_multiply(1. - va);
                p.circle_filled(hide_at, 16., disc);
            }
            !phone && glyph_button(ui, "hide", hide_at, 32., icon!("colr"), 16., if va < 0.5 { it.tx } else { it.tm }).clicked()
        };
        let from_label = pl.from_label();
        let mut from_click = false;
        if va > 0.01 && !phone && !left_cluster && from_label.is_none() {
            trunc(&p, pos2(x0 + 4., top + 16.), w - if self.opts.viz_style > 0 { 120. } else { 82. } - if show_devs { 38. } else { 0. }, if album.is_empty() { &title } else { &album }, font_w(13., Weight::Semi), it.tx.gamma_multiply(va));
        }
        let hide = hide_hit;
        let mut collapse = false;
        if phone {
            // Framed covers centre the handle in the gap below the status-bar gutter; full-bleed covers keep the fixed offset.
            let y = if tablet || short { base + pt + 16. } else { lerp((base + pt + 16.)..=(base + pt + cr.min.y) * 0.5, fl) };
            // Where this is playing from hangs under the handle, which rides up a little to stay centred with it; both
            // ease away as the lyrics or queue open, where the compact header has no room for the line.
            let a = if from_label.is_some() { (1. - va * 2.).clamp(0., 1.) } else { 0. };
            // Held sideways a phone has no status bar above it, only the screen's edge.
            let y = if short { y } else { y - 9. * a };
            if let Some(label) = from_label.as_ref().filter(|_| a > 0.) {
                // Beside a full-height cover it keeps to the controls.
                let area = Rect::from_center_size(pos2(if short { (x0 + x1) / 2. } else { c.center().x }, y + 19.), vec2(w - 24., 18.));
                from_click = from_header(ui, label, area, 0.5, true, from_ink.gamma_multiply(a), 1.08);
            }
            let at = pos2(c.center().x, y);
            p.rect_filled(Rect::from_center_size(at, vec2(38., 5.)), rad(2.5), from_ink.gamma_multiply(0.5));
            collapse = press(ui, "pl-collapse", Rect::from_center_size(at, vec2(96., 32.))).clicked();
        }
        let mut slot_i = 1.;
        if !phone && self.opts.viz_style > 0 {
            let at = hide_at + vec2(step_x * slot_i, 0.);
            slot_i += 1.;
            let on = viz;
            viz_click = if desk_liquid {
                let r = glass_circle_button(ui, &lt, "viz", at, 32., icon!("viz"), 16., it.tx, on.then_some(glass_active_tint(&lt)), ui.opacity(), true);
                if let (true, Some(pos)) = (r.menu_click(), r.interact_pointer_pos()) {
                    self.ctx_menu = Some((pos, crate::menu::Target::VizStyle));
                }
                r.clicked()
            } else {
                let disc = if on { it.tx.gamma_multiply(0.9) } else { disc_fill(light).gamma_multiply(1. - va) };
                p.circle_filled(at, 16., disc);
                let r = glyph_button(ui, "viz", at, 32., icon!("viz"), 16., if on { it.s1 } else if va < 0.5 { it.tx } else { it.tm });
                if let (true, Some(pos)) = (r.menu_click(), r.interact_pointer_pos()) {
                    self.ctx_menu = Some((pos, crate::menu::Target::VizStyle));
                }
                r.clicked()
            };
        }
        let at = hide_at + vec2(step_x * slot_i, 0.);
        slot_i += 1.;
        let expand = if phone {
            false
        } else if desk_liquid {
            glass_circle_button(ui, &lt, "expand", at, 32., icon!("expand"), 16., it.tx, None, ui.opacity(), true)
                .tip(&self.t, "Fullscreen (F)")
                .clicked()
        } else {
            p.circle_filled(at, 16., disc_fill(light).gamma_multiply(1. - va));
            glyph_button(ui, "expand", at, 32., icon!("expand"), 16., if va < 0.5 { it.tx } else { it.tm })
                .tip(&self.t, "Fullscreen (F)")
                .clicked()
        };
        if show_devs && !phone {
            let at = hide_at + vec2(step_x * slot_i, 0.);
            let mut devs_ink = if desk_liquid || va < 0.5 { it.tx } else { it.tm };
            if desk_liquid {
                let body = Rect::from_center_size(at, vec2(32., 32.));
                let gel = crate::liquid::PressEffect { rect: body, scale: 1.0, amount: 0.0, hover: 0.0, bend: 0.0, glow: None, drop: None };
                if let Some(bd) = paint_glass_capsule(ui, &lt, ui.scope_id().with("pl-devs-glass"), body, crate::liquid::MaterialKind::Clear, ui.opacity(), &gel, mirror.is_some().then_some(glass_active_tint(&lt)), true) {
                    if mirror.is_none() {
                        devs_ink = bd.adapt_ink(&lt, devs_ink);
                    }
                }
            } else {
                p.circle_filled(at, 16., disc_fill(light).gamma_multiply(1. - va));
            }
            crate::remote::devices_button(ui, &self.t, &mut self.devs, mirror.is_some(), at, devs_ink);
        }
        if let Some(label) = from_label.as_ref().filter(|_| !phone) {
            if left_cluster {
                // The window buttons have the other end of the row, so it goes on a line of its own underneath.
                let k = (1. - va * 2.).clamp(0., 1.);
                if k > 0. {
                    let area = Rect::from_center_size(pos2(c.center().x, hide_at.y + 34.), vec2(w - 24., 18.));
                    from_click = from_header(ui, label, area, 0.5, true, from_ink.gamma_multiply(k), 1.);
                }
            } else {
                // Beside the header buttons.
                let n = slot_i + if show_devs { 1. } else { 0. };
                let end = hide_at.x + step_x * (n - 1.) - 16.;
                if end - 10. - x0 > 40. {
                    from_click = from_header(ui, label, Rect::from_x_y_ranges(x0..=end - 10., hide_at.y - 16.0..=hide_at.y + 16.), 0., false, from_ink, 1.);
                }
            }
        }
        if left_cluster {
            // The header buttons' row, so a drag that starts on one doesn't move the window.
            let n = slot_i + if show_devs { 1. } else { 0. };
            let row = Rect::from_min_size(hide_at - vec2(16., 16.), vec2((n - 1.) * step_x + 32., 32.));
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("tb-player-rect"), row));
        }
        // Identity row; in the art view it sits on the cover's lower edge. Title and artist are links.
        let cy = lerp(title_y..=ident_top + thumb / 2., va);
        let tx = lerp(x0..=small.max.x + 10., va);
        // A phone reads its song name from arm's length: bigger than the desktop card's, with the discs beside it shrunk to suit.
        let (title_f, artist_f) = if phone { (font_w(18., Weight::Bold), font(14.)) } else { (font_w(15., Weight::Bold), font(13.)) };
        // Line anchors around `cy` (the marquee's is the line's centre), a touch further apart for the phone's larger type.
        let (title_dy, artist_dy) = if phone { (-10., 11.) } else { (-9., 10.) };
        let text_w = x1 - if phone { 80. } else { 72. } - tx;
        let explicit = pl.song().is_some_and(|s| s.explicit).then_some((16., it.tm));
        let (mut title_r, mut artist_r) = (Rect::NOTHING, Rect::NOTHING);
        if !flying {
            let pad = lerp(24.0..=10., va);
            let turn = if phone { self.phone.anim.k.x } else { 0. };
            let pitch = text_w + pad + 10.;
            let step_a = (-turn).floor() as isize;
            let others: Vec<(isize, String, String)> = if turn == 0. {
                Vec::new()
            } else {
                [step_a, step_a + 1]
                    .into_iter()
                    .filter(|&s| s != 0)
                    .filter_map(|s| pl.neighbour_step(s).map(|i| (s, pl.queue[i].title.clone(), pl.queue[i].artist_line().to_string())))
                    .collect()
            };
            let show_cur = turn == 0. || step_a == 0 || step_a + 1 == 0;
            let column = Rect::from_min_max(pos2(tx, cy - 20.), pos2(tx + text_w, cy + 20.));
            (title_r, artist_r) = crate::phone::mini::slid(ui, column, pad, turn * pitch, |ui, dx| {
                use crate::phone::mini::marquee;
                for (s, title, artist) in &others {
                    let tx = tx + dx + *s as f32 * pitch;
                    marquee(ui, pos2(tx, cy + title_dy), text_w, pad, title, title_f.clone(), it.tx, None, None);
                    marquee(ui, pos2(tx, cy + artist_dy), text_w, pad, artist, artist_f.clone(), it.tm, None, None);
                }
                if !show_cur {
                    return (Rect::NOTHING, Rect::NOTHING);
                }
                let (p, tx) = (ui.painter().clone(), tx + dx);
                // A phone scrolls what does not fit; the desktop card cuts it short.
                let title_r = if phone {
                    marquee(ui, pos2(tx, cy + title_dy), text_w, pad, &title, title_f.clone(), it.tx, explicit, Some("title"))
                } else {
                    title_trunc(ui, &p, pos2(tx, cy + title_dy), text_w, &title, title_f.clone(), it.tx, explicit)
                };
                let mark = pl.song().filter(|_| self.sources.multi()).map_or(0., |s| crate::live::source_mark_at(ui, &self.t, &s.source, &self.sources.name(&s.source), tx, cy + artist_dy, 12., it.tm));
                let (at, room) = (pos2(tx + mark, cy + artist_dy), text_w - mark);
                let artist_r = if phone {
                    // Beside the source mark there is only its gap to fade into.
                    marquee(ui, at, room, if mark > 0. { 6. } else { pad }, &artist, artist_f, it.tm, None, Some("artist"))
                } else {
                    trunc(&p, at, room, &artist, artist_f, it.tm)
                };
                (title_r, artist_r)
            });
        }
        let (mut title_click, mut artist_click) = (false, None);
        if !empty && !flying {
            let resp = ui.interact(title_r, ui.scope_id().with("pl-title"), Sense::click());
            link_hover(ui.ctx(), &p, &resp, title_r, it.tx);
            title_click = resp.clicked();
        }
        if !flying {
            // A phone's long credit scrolls, so its names are where the two copies of the line have got to.
            let (off, apart) = ui.data(|d| d.get_temp::<(f32, f32)>(crate::phone::mini::marquee_at("artist"))).filter(|_| phone).unwrap_or_default();
            let mut links = vec![];
            if let Some(s) = pl.song() {
                let all = s.credits();
                for copy in 0..=(apart > 0.) as usize {
                    let line = artist_r.translate(vec2(copy as f32 * apart - off, 0.)).with_max_x(artist_r.max.x);
                    for (r, i, id) in artist_spans(&p, line, font(if phone { 14. } else { 13. }), &all) {
                        let r = r.with_min_x(r.min.x.max(artist_r.min.x));
                        if r.width() > 0. {
                            links.push((if phone { r.expand2(vec2(0., 8.)) } else { r }, (copy, i), id));
                        }
                    }
                }
            }
            for (r, i, id) in links {
                let resp = ui.interact(r, ui.scope_id().with(("pl-artist", i)), Sense::click());
                link_hover(ui.ctx(), &p, &resp, r, it.tm);
                if resp.clicked() {
                    artist_click = Some(id);
                }
            }
        }
        if !phone && !empty && glyph_button(ui, "fav", pos2(x1 - 52., cy), 32., if pl.liked { icon!("starf") } else { icon!("star") }, 16., if pl.liked { it.ax } else { it.tm }).clicked() {
            pl.set_like(ui.ctx());
        }
        if phone && !empty {
            let (more_at, fav_at) = (pos2(x1 - 15., cy), pos2(x1 - 53., cy));
            if glyph_button(ui, "pl-more", more_at, 40., icon!("more"), 18., it.tx).clicked() {
                if let Some(tr) = pl.song().map(Song::track) {
                    pending_menu = Some((more_at, Target::Track(tr)));
                    menu_btn = Some(Rect::from_center_size(more_at, vec2(34., 34.)));
                }
            }
            if glyph_button(ui, "fav", fav_at, 40., if pl.liked { icon!("starf") } else { icon!("star") }, 18., if pl.liked { it.ax } else { it.tx }).clicked() {
                pl.set_like(ui.ctx());
            }
        }
        let more = Rect::from_center_size(pos2(x1 - 16., cy), vec2(32., 32.));
        if ph.is_none() && !empty && glyph_button(ui, "pl-more", more.center(), 32., icon!("more"), 16., it.tm).clicked() {
            if let Some(tr) = pl.song().map(Song::track) {
                pending_menu = Some((pos2(more.min.x - 200., more.max.y + 6.), Target::Track(tr)));
                menu_btn = Some(more);
            }
        }
        let top = if sideways { base + head } else { ident_top + thumb + 14. };

        // Body (lyrics / queue) fills what is left.
        // An accent of the cover's own hue vanishes into the backdrop under small text.
        let it = Theme { ax: it.tx, ..it };
        // Enter animation on view change (mock: 180ms ease-out, fade + 6px rise); restarts from wherever it is, so it is interruptible.
        let now = ui.input(|i| i.time);
        if self.pl.shown.0 != view {
            self.pl.shown = (view, now);
        }
        let k = ((now - self.pl.shown.1) / 0.18).clamp(0., 1.) as f32;
        let k = 1. - (1. - k) * (1. - k);
        if k < 1. {
            ui.ctx().request_repaint();
        }
        let op = k;
        let body = Rect::from_min_max(pos2(lx0, top), pos2(lx1, body_bottom)).translate(vec2(0., 6. * (1. - k)));
        let pl = &mut self.pl;
        // While the cover travels to the header it still overlaps the body, which must not paint (text, edge fades) over it.
        // Side by side, a drag to skip leans it over the lists' side.
        let below = if sideways && flight < 1. {
            Rect::EVERYTHING
        } else if beside {
            Rect::everything_right_of(cr.max.x)
        } else if short {
            Rect::everything_left_of(cr.min.x)
        } else {
            Rect::everything_below(cr.max.y)
        };
        if ph.is_some() && view != PlayerView::Art {
            // The lists scroll by wheel only: a drag over them is fed to them as wheel delta.
            let r = ui.interact(body, ui_id.with("body-drag"), Sense::drag());
            let (vid, dt) = (ui_id.with("body-vel"), ui.input(|i| i.stable_dt).clamp(0.004, 0.05));
            let mut v = ui.ctx().data(|d| d.get_temp::<f32>(vid)).unwrap_or(0.);
            let closing = self.phone.anim.closing();
            // drag_delta() locks the context too, so it must not be read inside input_mut.
            let dy = if closing {
                v = 0.;
                0.
            } else if r.dragged() {
                let dy = crate::phone::scroll::dy(ui.ctx());
                v = v * 0.6 + dy / dt * 0.4;
                dy
            } else if v.abs() > 30. && !ui.input(|i| i.pointer.any_down()) {
                // The finger lifted: the list coasts on, slowing like a flung scroller.
                v *= (-3. * dt).exp();
                ui.ctx().request_repaint();
                v * dt
            } else {
                v = 0.;
                0.
            };
            ui.ctx().data_mut(|d| {
                d.insert_temp(vid, v);
                d.insert_temp(crate::phone::player::fling_id(), v != 0. && !r.dragged());
            });
            if dy != 0. {
                ui.ctx().input_mut(|i| i.smooth_scroll_delta.y += dy);
            }
        }
        // What the lists' ends dissolve into: nothing without a blurred cover, or when the visualizer plays over it.
        let ground = if (sideways && viz) || layers.iter().all(|l| l.tex == plain) { &[] } else { layers.as_slice() };
        match view {
            PlayerView::Art => {}
            PlayerView::Viz => {
                let lv = crate::viz::levels(ui.ctx(), &pl.engine);
                crate::viz::repaint(ui.ctx(), &lv);
                let area = body.shrink2(vec2(0., 10.));
                let area = Rect::from_center_size(area.center(), vec2(area.width(), area.height().min(area.width() * 1.1)));
                // The wave runs to the card's edges.
                let area = if viz_style == crate::viz::WAVE { Rect::from_x_y_ranges(c.x_range(), area.y_range()) } else { area };
                if viz_style != crate::viz::MILKDROP {
                    crate::viz::draw(&p, viz_style, area, &lv, it.tx.gamma_multiply(op));
                }
            }
            PlayerView::Lyrics => {
                let edge = Some((ground, t.s1, c, square));
                self.lyrics_view(ui, body, below, it, op, if beside { 1.3 } else { 1. }, false, edge);
            }
            PlayerView::Queue => {
                let edge = Some((ground, t.s1));
                self.queue_view(ui, &QueueSlot { body, below, op, it, c, square, blur: edge, va: if short { 0. } else { va }, ident_top, phone, endless: inline }, &mut pending_menu, &mut pending_save);
            }
        }
        if !empty {
            // The info cards take the app theme; over a bright backdrop they need the card's light one.
            let app = self.t;
            if bright {
                self.t = it;
            }
            self.info_cards(ui, cards, yb + 6., true);
            self.t = app;
        }
        corners(behind);
        if viz_click {
            self.toggle_viz(sideways);
        }
        if hide {
            self.set_player(None);
        }
        if collapse {
            self.phone.anim.close();
        }
        if expand {
            self.set_immersive(ui.ctx(), true);
        }
        if title_click {
            if let Some(tr) = self.pl.song().map(Song::track) {
                self.open_song(tr);
            }
        }
        if let Some(id) = &artist_click {
            self.open_artist(id);
        }
        if from_click || cover_click {
            self.open_from(ui.ctx());
        }
        if let Some(m) = pending_menu {
            if ph.is_some() {
                ui.ctx().data_mut(|d| d.insert_temp(crate::phone::player::from_player_id(), true));
            }
            self.toggle_menu(menu_btn, m);
        }
        if let Some(tracks) = pending_save {
            self.new_playlist(tracks);
        }
    }

    /// Shows or hides the visualizer: a view of its own, but `sideways` on a phone or tablet it plays behind what is open.
    pub(crate) fn toggle_viz(&mut self, sideways: bool) {
        if sideways {
            self.im.viz = !self.im.viz;
            return;
        }
        self.view = if self.view == PlayerView::Viz { PlayerView::Art } else { PlayerView::Viz };
        (self.pl.scroll, self.pl.qscroll) = (0., 0.);
        if crate::phone::is_phone() {
            self.im.viz = false;
        }
    }

    /// Touch scroll of the whole phone card: the drag's vertical delta, then the coasting that follows a release.
    fn card_swipe(&mut self, ui: &egui::Ui, c: Rect, id: egui::Id) -> f32 {
        let ctx = ui.ctx();
        let r = ui.interact(c, id.with("card-drag"), Sense::drag());
        let vid = id.with("card-vel");
        let (dt, mut v) = (ctx.input(|i| i.stable_dt).clamp(0.004, 0.05), ctx.data(|d| d.get_temp::<f32>(vid)).unwrap_or(0.));
        let dy = if r.dragged() {
            let dy = crate::phone::scroll::dy(ctx);
            v = v * 0.6 + dy / dt * 0.4;
            dy
        } else if v.abs() > 30. {
            v *= (-4. * dt).exp();
            ctx.request_repaint();
            v * dt
        } else {
            v = 0.;
            0.
        };
        ctx.data_mut(|d| d.insert_temp(vid, v));
        dy
    }

    /// The queue (Next up / History tabs, reorder, remove, autoplay) in `q.body`. Rows and headings keep their desktop sizes.
    pub(crate) fn queue_view(&mut self, ui: &mut egui::Ui, q: &QueueSlot<'_>, pending_menu: &mut Option<(egui::Pos2, Target)>, pending_save: &mut Option<Vec<Track>>) {
        let QueueSlot { body, below, op, it, c, square, blur, va, ident_top, phone, endless } = *q;
        let (x0, x1) = (body.min.x, body.max.x);
        let w = x1 - x0;
        let p = ui.painter().clone();
        // The next songs are named after the page they were queued from, or else the current song's album.
        let album = self.pl.from.as_ref().map(|o| o.title.clone()).unwrap_or_else(|| self.pl.song().map(|s| s.album.clone()).unwrap_or_default());
        let touch = crate::phone::is_phone();
        let pl = &mut self.pl;
        if pl.queue.is_empty() {
        let mut b = App::region(ui, body);
        b.set_clip_rect(b.clip_rect().intersect(below));
        b.set_opacity(op);
        b.painter().text(pos2(x0, body.min.y + 12.), Align2::LEFT_CENTER, "Nothing in the queue", font(14.), it.tm);
            return;
        }
        // How far a held row's highlight reaches left of the text column, so the grip sits as far in as the remove button.
        const BLEED: f32 = 10.;
        let mut b = App::region(ui, body.expand2(vec2(BLEED, 0.)));
        b.set_clip_rect(b.clip_rect().intersect(below));
        b.set_opacity(op);
        let bp = b.painter().clone();
        // Spotify-style tabs: the queue itself, and what already played.
        let tabs = font_w(20., Weight::Bold);
        let hist = pl.hist && !pl.played.is_empty();
        let qw = crate::gfx::text_w(&bp, "Queue", tabs.clone());
        let hw = crate::gfx::text_w(&bp, "History", tabs.clone());
        let tab = |label: &str, x: f32, w: f32, on: bool| {
            let hit = press(&b, label, Rect::from_min_size(pos2(x - 4., body.min.y), vec2(w + 8., 26.)));
            bp.text(pos2(x, body.min.y + 12.), Align2::LEFT_CENTER, label, tabs.clone(), if on { it.tx } else if hit.hovered() { it.tm } else { it.tf });
            hit.clicked() && !on
        };
        let to_queue = tab("Queue", x0, qw, !hist);
        let to_hist = !pl.played.is_empty() && tab("History", x0 + qw + 16., hw, hist);
        if to_queue || to_hist {
            pl.hist = to_hist;
            pl.qscroll = 0.;
            pl.tab_t = ui.input(|i| i.time);
        }
        let hist = pl.hist && !pl.played.is_empty();
        // The list fades and slides up into place after a tab change.
        let tk = if reduced_motion() { 1. } else { ease_out(((ui.input(|i| i.time) - pl.tab_t) / 0.2) as f32).clamp(0., 1.) };
        if tk < 1. {
            ui.ctx().request_repaint();
        }
        let list = Rect::from_min_max(pos2(x0 - BLEED, body.min.y + 30.), body.max + vec2(BLEED, 0.));
        let upcoming = if hist { pl.played.len() } else { pl.queue.len() - pl.cur - 1 };
        // Endless mode's songs sit under their own heading, which replaces "NEXT UP" when no queued song is left.
        let auto_at = first_auto(&pl.queue, pl.cur);
        let content = if hist { 4. } else { 28. } + upcoming as f32 * 54. + if !hist && auto_at.is_some_and(|a| a > pl.cur + 1) { 26. } else { 0. };
        let max_scroll = (content - list.height()).max(0.);
        // Songs leave the queue under a scrolled list, and a touch screen has no hover to clamp it later.
        pl.qscroll = pl.qscroll.min(max_scroll);
                        ui.ctx().data_mut(|d| d.insert_temp(crate::phone::player::list_top_id(), pl.qscroll <= 0.5));
            if b.rect_contains_pointer(list) || crate::phone::player::flinging(ui.ctx()) {
            pl.qscroll = (pl.qscroll - ui.input(|i| i.smooth_scroll_delta.y)).clamp(0., max_scroll);
        }
        // Dragging near (or past) the list's top or bottom edge scrolls it, faster the further out.
        if let (Some(_), Some(py)) = (pl.qdrag, ui.input(|i| i.pointer.interact_pos()).map(|p| p.y)) {
            const EDGE: f32 = 56.;
            let k = ((list.min.y + EDGE - py) / EDGE).clamp(0., 2.) - ((py - (list.max.y - EDGE)) / EDGE).clamp(0., 2.);
            if k != 0. && (k < 0. && pl.qscroll < max_scroll || k > 0. && pl.qscroll > 0.) {
                pl.qscroll = (pl.qscroll - k * 600. * ui.input(|i| i.stable_dt)).clamp(0., max_scroll);
                ui.ctx().request_repaint();
            }
        }
        let (mut clear, mut undo) = (false, false);
        let mut save = false;
        if !hist && pl.queue.len() > 1 {
            let r = glyph_button(&b, "q-save", pos2(x1 - 12., body.min.y + 12.), 28., icon!("pl"), 18., it.tm);
            crate::tip::tip(&r, &self.t, "Save queue as playlist", false);
            save = r.clicked();
        }
        if endless {
            let r = glyph_button(&b, "q-endless", pos2(x1 - 54., body.min.y + 12.), 40., icon!("inf"), 22., if pl.endless { it.tx } else { it.tf.gamma_multiply(0.6) });
            crate::tip::tip(&r, &self.t, "Endless", false);
            if r.clicked() {
                pl.toggle_endless();
            }
        }
        let lp = bp.with_clip_rect(list);
        let painted = crate::gfx::mark(ui).0;
        let slot = list.min.y - pl.qscroll + 12. * (1. - tk);
        // Skipping slides the rows from where they were (`from` playing) to where they are now: the next song travels up
        // into the header while the old one leaves; going back, the old one travels down out of the header.
        let now = ui.input(|i| i.time);
        let (cur, n) = (pl.cur, pl.queue.len());
        let flight = if va > 0.99 { pl.qflight(now) } else { vec![] };
        let flying = !flight.is_empty();
        if flying {
            ui.ctx().request_repaint();
        }
        // Songs on their way into or out of the header, and where autoplay starts when each of them is the current one.
        let mut movers: Vec<usize> = flight.iter().flat_map(|f| [f.0, f.1]).collect();
        movers.sort_unstable();
        movers.dedup();
        let autos: Vec<(usize, Option<usize>)> = movers.iter().map(|&c| (c, first_auto(&pl.queue, c))).collect();
        let auto_of = |c: usize| autos.iter().find(|a| a.0 == c).map_or(auto_at, |a| a.1);
        let shift = |j: usize| in_flight(&flight, cur, |c| qpos(auto_of(c), j, c)) - qpos(auto_at, j, cur);
        // Rows that can be on screen, padded for the slide after a skip (up to 8 rows) and the autoplay heading.
        let top_row = cur + 1 + (pl.qscroll / 54.) as usize;
        let seen = if hist { 0..0 } else { top_row.saturating_sub(11).max(movers.first().map_or(cur, |&m| m.min(cur)))..n.min(top_row + (list.height() / 54.) as usize + 11) };
        let clip = list;
        let vp = bp.with_clip_rect(clip);
        // Returns (clicked, removed, right-click position, drag handle). Only upcoming rows have a remove button and a handle.
        // Songs from a source that is off play from another one; with no match they are greyed out, dimmed and skipped.
        let th = self.t;
        let dead: std::collections::HashMap<String, String> = pl.queue.get(seen.clone()).unwrap_or_default().iter().chain(pl.queue.get(cur)).chain(pl.qdrag.and_then(|i| pl.queue.get(i))).chain(pl.qsettle.and_then(|s| pl.queue.get(s.0))).filter_map(|s| Some((s.id.clone(), pl.off_of(s)?.to_string()))).collect();
        let me = pl.party.as_ref().map(|p| p.0.clone());
        let swipe = pl.qswipe;
        let row = |b: &mut egui::Ui, id: usize, s: &Song, qy: f32, removable: bool, alpha: f32| -> (bool, bool, Option<egui::Pos2>, Option<egui::Response>) {
            let why = dead.get(&s.id).map(String::as_str);
            let mut r = Rect::from_min_size(pos2(x0, qy), vec2(w, 52.));
            // Swiping leftwards uncovers what letting go will do.
            if let Some((_, dx, _)) = swipe.filter(|s| removable && touch && s.0 == id && s.1 < 0.) {
                let under = Rect::from_min_max(pos2(r.max.x + dx, r.min.y), r.max);
                let armed = -dx > w * SWIPE_REMOVE;
                // Let go to leave, the strip fades as the row goes, so nothing blinks out.
                let stays = if swipe.is_some_and(|s| s.2) { (1. - (-dx / w - SWIPE_REMOVE) / (1. - SWIPE_REMOVE)).clamp(0., 1.) } else { 1. };
                b.set_opacity(op * tk);
                b.painter().with_clip_rect(clip).rect_filled(under, rad(10.), Color32::from_rgb(200, 50, 60).gamma_multiply(stays * if armed { 0.55 } else { 0.28 }));
                if under.width() > 28. {
                    icon(b, icon!("mtrash"), pos2(under.max.x - 22., under.center().y), 18., Color32::WHITE.gamma_multiply(stays));
                }
                r = r.translate(vec2(dx, 0.));
            }
            let resp = press(b, ("q", id), r);
            if let Some(w) = why {
                crate::tip::tip(&resp, &th, w, false);
            }
            let play = resp.clicked();
            let menu = resp.interact_pointer_pos().filter(|_| resp.menu_click());
            let cy = r.center().y;
            let mut gone = false;
            if removable && !touch {
                gone = glyph_button(b, ("qx", id), pos2(r.max.x - 19., cy), if phone { 40. } else { 24. }, icon!("x"), 14., it.tf).clicked();
            }
            let handle = removable.then(|| {
                // Under a thumb the grip is on the right; with a mouse its dots line up with the headings' left edge.
                let at = pos2(if touch { r.max.x - 14. } else { r.min.x + 5. }, cy);
                let grab = Rect::from_center_size(at, if touch { vec2(40., 52.) } else { vec2(22., 44.) });
                crate::phone::scroll::keep_vertical(b.ctx(), grab);
                let h = b.interact(grab, b.scope_id().with(("qh", id)), Sense::drag());
                if h.hovered() || h.dragged() {
                    b.ctx().set_cursor_icon(if h.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
                (h, at)
            });
            b.set_opacity(op * alpha * tk * if why.is_some() { 0.5 } else { 1. });
            if let Some((h, at)) = &handle {
                icon(b, icon!("grip"), *at, 16., if h.hovered() || h.dragged() { it.tx } else { it.tf });
            }
            // Every thumbnail is 38 wide so the text lines up; a wide video thumbnail gets shorter instead of wider.
            let aspect = s.thumbnail.as_deref().and_then(|u| wide_aspect(b.ctx(), u, vec2(38., 38.))).filter(|&a| a > 1.3).unwrap_or(1.);
            let art = Rect::from_center_size(pos2(r.min.x + if hist || touch { 19. } else { 37. }, cy), vec2(38., 38. / aspect));
            match &s.thumbnail {
                Some(u) if why.is_some() => paint_cover_gray(b, u, art, rad(6.), Color32::WHITE),
                Some(u) => paint_cover(b, u, art, rad(6.), Color32::WHITE),
                None => {
                    b.painter().rect_filled(art, rad(6.), it.s3);
                }
            }
            let tx = art.max.x + 10.;
            let tw = (r.max.x - if hist { 8. } else { 33. } - tx).max(0.);
            let lp = b.painter().with_clip_rect(clip);
            title_trunc(b, &lp, pos2(tx, cy - 8.), tw, &s.title, font_w(13., Weight::Medium), if why.is_some() { it.tf } else { it.tx }, s.explicit.then_some((14., it.tm)));
            let mut ax = tx;
            ax = blame(&lp, pos2(ax, cy + 9.), tw * 0.7, me.as_deref(), &s.added_by, 12., it.tx, it.tm);
            trunc(&lp, pos2(ax, cy + 9.), (tx + tw - ax).max(0.), s.artist_line(), font(12.), if why.is_some() { it.tf } else { it.tm });
            (play, gone, menu, handle.map(|h| h.0))
        };
        let mut b = App::region(&mut b, list);
        b.set_clip_rect(clip);
        // Headings travel with the row below them.
        let first = cur + 1;
        if first < n && !hist {
            let text = if auto_at == Some(first) {
                "AUTOPLAY".to_string()
            } else if album.is_empty() {
                "NEXT UP".to_string()
            } else {
                format!("NEXT FROM {}", album.to_uppercase())
            };
            // Fixed in place: the rows slide over the headings instead of carrying them along.
            let y = slot + qpos(auto_at, first, cur) - 14.;
            trunc(&vp, pos2(x0, y), x1 - x0 - 64., &text, font_w(10.5, Weight::Semi), it.tf.gamma_multiply(tk));
            // Clear sits on the heading, so it scrolls with the songs it clears.
            if !flying && y > list.min.y - 6. && y < list.max.y {
                let f = font_w(10.5, Weight::Semi);
                let cw = crate::gfx::text_w(&bp, "CLEAR", f.clone()) + 16.;
                let r = Rect::from_center_size(pos2(x1 - cw / 2., y), vec2(cw, 22.));
                let hit = press(&b, "q-clear", r);
                vp.text(pos2(x1 - 4., y), Align2::RIGHT_CENTER, "CLEAR", f, if hit.hovered() { it.tx } else { it.tf });
                clear = hit.clicked();
            }
            if let Some(a) = auto_at.filter(|&a| a > first) {
                let y = slot + qpos(auto_at, a, cur) - 14.;
                vp.text(pos2(x0, y), Align2::LEFT_CENTER, "AUTOPLAY", font_w(10.5, Weight::Semi), it.tf);
            }
        }
        if !hist && upcoming == 0 && !flying && pl.can_undo() {
            let y = slot + 28. + 22.;
            vp.text(pos2(x0, y), Align2::LEFT_CENTER, "Queue cleared", font(13.), it.tm);
            let f = font_w(13., Weight::Semi);
            let cw = crate::gfx::text_w(&bp, "Undo", f.clone()) + 20.;
            let r = Rect::from_center_size(pos2(x1 - cw / 2., y), vec2(cw, 26.));
            let hit = press(&b, "q-undo", r);
            vp.text(r.center(), Align2::CENTER_CENTER, "Undo", f, if hit.hovered() { it.tx } else { it.tm });
            undo = hit.clicked();
        }
        let (mut play, mut gone, mut hist_play) = (None, None, None);
        let ptr_y = ui.input(|i| i.pointer.interact_pos()).map(|p| p.y);
        // Natural row centres, to find where a dragged row would land; the dragged row is drawn last, under the pointer.
        // The held row is drawn even once scrolling has taken its own slot off screen.
        let dragged = pl.qdrag.filter(|&j| j > cur && j < n);
        // The rows the dragged one passes slide a row's height out of its way, opening a gap where it will land.
        let drag_to = pl.qdrag.zip(ptr_y).map(|(from, py)| {
            let mid = (py - pl.qgrab).clamp(list.min.y, list.max.y - 52.) + 26.;
            let off = |j: &usize| (slot + qpos(auto_at, *j, cur) + 26. - mid).abs();
            let to = seen.clone().filter(|&j| j > cur).min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(from);
            (from, to)
        });
        // A released row eases from where it was let go into its slot, its highlight fading with it.
        let settle = pl.qsettle.filter(|s| s.1 == pl.qgen && s.0 > cur && s.0 < n).and_then(|(j, _, dy, t0)| {
            let k = ((now - t0) / 0.16) as f32;
            (k < 1.).then(|| (j, dy, ease_out(k.max(0.))))
        });
        // How far the rows below a removed one still have to travel up.
        let closing = pl.qclose.and_then(|(at, since)| {
            let since = since.unwrap_or(now);
            let k = ((now - since) / QSLIDE) as f32;
            pl.qclose = (k < 1. && !reduced_motion()).then_some((at, Some(since)));
            pl.qclose.map(|_| (at, 54. * (1. - ease_out_soft(k.max(0.)))))
        });
        if closing.is_some() {
            ui.ctx().request_repaint();
        }
        // How much of a row put back is showing.
        let opening = pl.qopen.and_then(|(at, since)| {
            let since = since.unwrap_or(now);
            let k = ((now - since) / QSLIDE) as f32;
            pl.qopen = (k < 1. && !reduced_motion()).then_some((at, Some(since)));
            pl.qopen.map(|_| (at, ease_out_soft(k.max(0.))))
        });
        if opening.is_some() {
            ui.ctx().request_repaint();
        }
        for j in seen.clone() {
            // The current song lives in the header; the one travelling out of it is drawn last.
            if j == cur || movers.contains(&j) {
                continue;
            }
            if pl.qdrag == Some(j) {
                continue;
            }
            if settle.is_some_and(|s| s.0 == j) {
                continue;
            }
            let y = slot + qpos(auto_at, j, cur) + shift(j) + closing.filter(|c| j >= c.0).map_or(0., |c| c.1) - opening.filter(|o| j > o.0).map_or(0., |o| 54. * (1. - o.1));
            if y > list.max.y || y + 52. < clip.min.y {
                continue;
            }
            let (removable, alpha) = if j > cur { (true, 1.) } else { (false, in_flight(&flight, cur, |c| (j > c) as u8 as f32).clamp(0., 1.)) };
            let want = drag_to.map_or(0., |(f, to)| (shifted(j, f, to) as f32 - j as f32) * 54.);
            let off = if removable { slide(ui.ctx(), ui.scope_id().with(("qoff", pl.qgen, j)), want, false) } else { 0. };
            let grown = opening.filter(|o| o.0 == j).map(|o| o.1);
            if let Some(k) = grown {
                b.set_clip_rect(clip.intersect(Rect::from_x_y_ranges(clip.x_range(), y + off..=y + off + 54. * k)));
            }
            let (p_, g_, menu, handle) = row(&mut b, j, &pl.queue[j], y + off, removable, alpha * grown.unwrap_or(1.));
            if grown.is_some() {
                b.set_clip_rect(clip);
            }
            if j < cur {
                continue;
            }
            if let Some(at) = menu {
                *pending_menu = Some((at, Target::Queue(j)));
            }
            if handle.is_some_and(|h| h.drag_started()) {
                pl.qdrag = Some(j);
                pl.qgrab = ptr_y.map_or(26., |py| (py - (y + off)).clamp(0., 52.));
            }
            if p_ { play = Some(j); }
            if g_ { gone = Some(j); }
        }
        // How far each song just added to the log has come, newest first.
        let recent: Vec<f32> = pl.pushed.iter().map_while(|&t| (!reduced_motion() && now - t < QSLIDE).then(|| ease_out_soft(((now - t) / QSLIDE) as f32))).take(pl.played.len()).collect();
        // Where History row `i` is: every newer song still arriving has not yet pushed it its whole way down.
        let hist_y = |i: usize| slot + 4. + i as f32 * 54. - 54. * recent.iter().take(i).map(|e| 1. - e).sum::<f32>();
        if hist {
            // Newest first. When a song joins the log the rows slide down a place, and the one that just left the header
            // (drawn with the flight below) lands in the top row.
            if !recent.is_empty() {
                ui.ctx().request_repaint();
            }
            let first_row = (pl.qscroll / 54.) as usize;
            for i in first_row.saturating_sub(recent.len().max(1))..pl.played.len().min(first_row + (list.height() / 54.) as usize + 3 + recent.len()) {
                let (y, alpha) = match recent.get(i) {
                    Some(_) if flying => continue,
                    Some(&e) => (hist_y(i) - 54. * (1. - e), e),
                    None => (hist_y(i), 1.),
                };
                if y > list.max.y || y + 52. < clip.min.y {
                    continue;
                }
                if row(&mut b, 1_000_000 + i, &pl.played[i], y, false, alpha).0 {
                    hist_play = Some(i);
                }
            }
        }
        let mut swiped = None;
        // A sheet or menu over the queue keeps its own touches.
        let under_sheet = ui.input(|i| i.pointer.press_origin()).is_some_and(|o| crate::phone::scroll::covered(ui.ctx(), o));
        if touch && !hist && !flying && pl.qdrag.is_none() && !under_sheet {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            let mut held = false;
            let leaving = pl.qswipe.is_some_and(|q| q.2);
            for j in seen.clone().filter(|&j| j > cur && !leaving) {
                let y = slot + qpos(auto_at, j, cur);
                let row = Rect::from_min_size(pos2(x0, y), vec2(w - 40., 52.)).intersect(list);
                if !row.is_positive() {
                    continue;
                }
                let s = crate::phone::scroll::strip_modal(ui.ctx(), ui.scope_id().with(("qswipe", j)), row);
                if s.dragging || s.up {
                    held = true;
                    let dx = (pl.qswipe.filter(|q| q.0 == j).map_or(0., |q| q.1) + s.dx).min(0.);
                    pl.qswipe = Some((j, dx, s.up && (-dx > w * SWIPE_REMOVE || s.vx < -900. && dx < -40.)));
                    ui.ctx().request_repaint();
                }
            }
            if let Some((j, dx, true)) = pl.qswipe {
                // Past the mark, it carries on off the side and only then does the list close up.
                let dx = dx - 5. * w * dt;
                if dx <= -w || reduced_motion() {
                    (swiped, pl.qswipe) = (Some(j), None);
                } else {
                    pl.qswipe = Some((j, dx, true));
                }
                ui.ctx().request_repaint();
            } else if !held {
                // Let go short of it, it slides back.
                pl.qswipe = pl.qswipe.map(|(j, dx, out)| (j, dx * (-18. * dt).exp(), out)).filter(|q| q.1 < -0.5);
                if pl.qswipe.is_some() {
                    ui.ctx().request_repaint();
                }
            }
        } else {
            pl.qswipe = None;
        }
        let mut drop_to = None;
        if let (Some(i), Some(py)) = (dragged, ptr_y) {
            let y = (py - pl.qgrab).clamp(list.min.y, list.max.y - 52.);
            let target = drag_to.map_or(i, |d| d.1);
            lp.rect_filled(Rect::from_min_size(pos2(x0 - BLEED, y), vec2(w + 2. * BLEED, 52.)), rad(12.), it.tx.gamma_multiply(0.12));
            if row(&mut b, i, &pl.queue[i], y, true, 1.).3.is_some_and(|h| h.drag_stopped()) {
                drop_to = Some((i, target, y));
            }
        }
        if let Some((j, dy, e)) = settle {
            let y = slot + qpos(auto_at, j, cur) + dy * (1. - e);
            vp.rect_filled(Rect::from_min_size(pos2(x0 - BLEED, y), vec2(w + 2. * BLEED, 52.)), rad(12.), it.tx.gamma_multiply(0.12 * (1. - e)));
            if row(&mut b, j, &pl.queue[j], y, true, 1.).3.is_some_and(|h| h.drag_started()) {
                (pl.qdrag, pl.qsettle) = (Some(j), None);
                pl.qgrab = ptr_y.map_or(26., |py| (py - y).clamp(0., 52.));
            }
            ui.ctx().request_repaint();
        }
        if !ui.input(|i| i.pointer.any_down()) {
            pl.qdrag = None;
        }
        if flying {
            let aspect = |s: &Song| s.thumbnail.as_deref().and_then(|u| wide_aspect(ui.ctx(), u, vec2(46., 46.))).filter(|&a| a > 1.2 && self.opts.cover_style != 2).unwrap_or(1.);
            let head = |s: &Song| Place::header(x0, x1, ident_top, aspect(s), phone);
            let at_row = |s: &Song, y: f32| Place::row(x0, x1, y, aspect(s), hist);
            let draw = |s: &Song, at: Place, alpha: f32| {
                match &s.thumbnail {
                    Some(u) => paint_cover(ui, u, at.art, rad(6.), Color32::WHITE.gamma_multiply(alpha)),
                    None => {
                        p.rect_filled(at.art, rad(6.), it.s3.gamma_multiply(alpha));
                    }
                }
                let tw = (at.right - at.tx).max(0.);
                trunc(&p, pos2(at.tx, at.title_y), tw, &s.title, font_w(at.title_size, Weight::Bold), it.tx.gamma_multiply(alpha));
                trunc(&p, pos2(at.tx, at.artist_y), tw, s.artist_line(), font(at.artist_size), it.tm.gamma_multiply(alpha));
            };
            // How much of song `i` is in the header.
            let headed = |i: usize| in_flight(&flight, cur, |c| (i == c) as u8 as f32).clamp(0., 1.);
            if hist {
                for &i in movers.iter().filter(|&&i| i < n) {
                    // A song going into the log is drawn landing there; one that never started just fades out of the header.
                    let s = &pl.queue[i];
                    if i == cur || !pl.played.iter().take(recent.len()).any(|p| p.id == s.id) {
                        draw(s, head(s).up(30. * (1. - headed(i))), headed(i));
                    }
                }
                for (i, (s, &e)) in pl.played.iter().zip(&recent).enumerate().rev() {
                    draw(s, head(s).lerp(at_row(s, hist_y(i)), e), 1.);
                }
            } else {
                // Where song `i` sits at rest while `c` plays: the header, its row, or gone up past the header.
                let rest = |i: usize, c: usize| {
                    let s = &pl.queue[i];
                    match i.cmp(&c) {
                        std::cmp::Ordering::Equal => head(s),
                        std::cmp::Ordering::Greater => at_row(s, slot + qpos(auto_of(c), i, c)),
                        std::cmp::Ordering::Less => head(s).up(30.),
                    }
                };
                // The current song last, over the rest.
                for &i in movers.iter().filter(|&&i| i != cur).chain([&cur]) {
                    let at = flight.iter().fold(rest(i, cur), |at, &(from, to, e)| at.plus(rest(i, from), rest(i, to), 1. - e));
                    draw(&pl.queue[i], at, in_flight(&flight, cur, |c| (i >= c) as u8 as f32).clamp(0., 1.));
                }
            }
        }
        if blur.is_some_and(|b| fades_itself(b.0)) {
            let (above, below) = (pl.qscroll > 0.5, pl.qscroll < max_scroll - 0.5);
            fade_edges(ui, painted, list, [if above { 32. } else { 0. }, if below { 40. } else { 0. }]);
        } else if let Some((layers, fallback)) = blur {
            if pl.qscroll > 0.5 {
                fade_blur_stack(&lp, layers, fallback, c, square, list.min.y + 32., list.min.y, op);
            }
            if pl.qscroll < max_scroll - 0.5 {
                fade_blur_stack(&lp, layers, fallback, c, square, list.max.y - 40., list.max.y, op);
            }
        }
        if save {
            *pending_save = Some(pl.snapshot().0);
        } else if undo {
            pl.undo_clear();
        } else if clear {
            pl.clear_upcoming();
        } else if let Some((from, to, y)) = drop_to {
            let id = pl.queue.get(from).map(|s| s.id.clone());
            let what = pl.queue.get(from).map_or_else(String::new, |s| format!("Moved {}", short(&s.title)));
            pl.noted(what, |pl| pl.move_to(from, to));
            let at = (cur + 1..pl.queue.len()).find(|&j| Some(&pl.queue[j].id) == id.as_ref()).unwrap_or(from);
            if !reduced_motion() {
                pl.qsettle = Some((at, pl.qgen, y - (slot + qpos(first_auto(&pl.queue, cur), at, cur)), now));
                ui.ctx().request_repaint();
            }
        } else if let Some(i) = gone.or(swiped) {
            pl.remove_with_undo(i);
        } else if let Some(i) = play {
            pl.play_index(ui.ctx(), i);
        } else if let Some(i) = hist_play {
            pl.play_played(ui.ctx(), i);
        }
    }

    /// The seek bar (or waveform) over `scrub` (its top-left is the bar's, its width the bar's); `pad` is how far past the bar a press still grabs it.
    pub(crate) fn scrub_bar(&mut self, ui: &mut egui::Ui, scrub: Rect, it: &Theme, h: f32, pad: f32) {
        let (pl, w) = (&mut self.pl, scrub.width());
        let dur = pl.dur();
        let fill = it.tx;
        let track = track_ink(fill);
        // The pointer only moves the shown playhead; playback carries on and the new spot is committed on release.
        let seek = if self.opts.viz_wave {
            let ctx = ui.ctx().clone();
            let lv = crate::viz::levels(&ctx, &pl.engine);
            crate::viz::repaint(&ctx, &lv);
            let tag = pl.song().map(|s| (s.title.clone(), s.artist.clone()));
            let key = ui.scope_id().with(("viz-env", &tag));
            let mut env: Vec<f32> = ctx.data(|d| d.get_temp(key)).filter(|e: &Vec<f32>| e.len() == crate::viz::WAVE_N).unwrap_or_else(|| vec![0.; crate::viz::WAVE_N]);
            if lv.active() && dur > 0. {
                let slot = ((pl.frac() * crate::viz::WAVE_N as f32) as usize).min(crate::viz::WAVE_N - 1);
                let level = (lv.bands.iter().sum::<f32>() / lv.bands.len() as f32 * 2.5).min(1.);
                env[slot] += (level - env[slot]) * 0.3;
                ctx.data_mut(|d| d.insert_temp(key, env.clone()));
            }
            let seed = tag.map_or(1, |t| { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); t.hash(&mut h); h.finish() });
            let r = Rect::from_center_size(pos2(scrub.center().x, scrub.min.y + 2.), vec2(w, 18.));
            crate::viz::waveform(ui.painter(), r, pl.frac(), &lv, &env, seed, fill, track);
            crate::phone::scroll::keep(ui.ctx(), r.expand2(vec2(0., 4. + pad - 6.)));
            let resp = ui.interact(r.expand2(vec2(0., 4. + pad - 6.)), ui.scope_id().with("scrub-wave"), Sense::click_and_drag());
            crate::phone::scroll::slider_held(&resp).then(|| resp.interact_pointer_pos().map(|q| ((q.x - r.min.x) / r.width()).clamp(0., 1.))).flatten()
        } else {
            bar_hit(ui, "scrub", Rect::from_min_size(scrub.min, vec2(w, h)), track, fill, pl.frac(), true, &pl.engine.cached(dur), pad)
        };
        if let Some(f) = seek {
            pl.pos = f * dur;
            pl.scrub = true;
        } else if pl.scrub {
            pl.scrub = false;
            pl.seek(pl.pos);
        }
    }

    /// Synced lyrics in `body`; `size` scales the text, `full` (the fullscreen view) holds the playing line mid-column with no footer, and `fade` is the (backdrop, card, anchor) the edges dissolve into.
    pub(crate) fn lyrics_view(&mut self, ui: &mut egui::Ui, body: Rect, below: Rect, it: Theme, op: f32, size: f32, full: bool, fade: Option<(&[crate::gfx::Layer], Color32, Rect, Rect)>) {
        let (x0, x1) = (body.min.x, body.max.x);
        let w = x1 - x0;
        let p = ui.painter().clone();
        let pl = &mut self.pl;
        let mut seek_to = None;
        let mut cycle = None;
        // Wider than `body` so the hover highlight's padding isn't clipped flat at the text edge.
        let mut b = App::region(ui, body.expand2(vec2(GLOW_ROOM, 0.)));
        b.set_clip_rect(b.clip_rect().intersect(below));
        b.set_opacity(op);
        let bp = b.painter().clone();
        let foot_h = if full { -4. } else { 28. };
        let area = Rect::from_min_max(body.min, pos2(body.max.x, body.max.y - foot_h - 4.));
        // (title, detail, still loading)
        let msg = match &pl.lyr {
            Lyr::Done(Some(l)) if !l.lines.is_empty() => None,
            Lyr::Done(_) => Some(("No lyrics", "None of the lyrics providers has this song yet".to_string(), false)),
            Lyr::Failed(e) => Some(("Lyrics unavailable", e.clone(), false)),
            _ => Some(("Loading lyrics", String::new(), true)),
        };
        if let Some((title, detail, loading)) = msg {
            // The next song's lyrics start from their own top.
            pl.scroll = 0.;
            ui.ctx().data_mut(|d| d.insert_temp(crate::phone::player::list_top_id(), true));
            // Centred in the space the lyrics would fill: a question mark when there are none (a badge on errors, a spinner while they load), the title, then why.
            let k = if full { size } else { 1. };
            let c = pos2(body.center().x, area.center().y - 24. * k);
            let badge = pos2(c.x, c.y - 30. * k);
            // Rasterised per whole step of `k`, which follows the window size.
            let kb = k.ceil().max(1.);
            if loading {
                crate::page::spinner(&bp, badge, 12. * k, ui.input(|i| i.time) as f32, it.tm);
            } else if matches!(pl.lyr, Lyr::Done(_)) {
                icon_scaled(&b, icon!("qmark"), badge, 48. * kb, k / kb, it.tm);
            } else {
                bp.circle_filled(badge, 28. * k, it.tx.gamma_multiply(0.08));
                icon_scaled(&b, icon!("lyr"), badge, 24. * kb, k / kb, it.tm);
            }
            bp.text(pos2(c.x, c.y + 20. * k), Align2::CENTER_CENTER, title, font_w(17. * k, Weight::Semi), it.tx);
            if !detail.is_empty() {
                let mut j = egui::text::LayoutJob::simple(detail, font(13. * k), it.tm, (w - 24.).min(320. * k));
                j.halign = egui::Align::Center;
                bp.galley(pos2(c.x, c.y + 36. * k), bp.layout_job(j), it.tm);
            }
        } else if let Lyr::Done(Some(l)) = &pl.lyr {
            // Background vocals never take over as the current line: they light up alongside the one they follow.
            let bg = |i: usize| l.voices[i].bg;
            let cur = l.current(pl.pos);
            let n = l.lines.len();
            let now = ui.input(|i| i.time);
            let ctx = ui.ctx().clone();
            let (ls, gap_row) = (pl.lyr_size * size, GAP_ROW * pl.lyr_size * size);
            let mid = self.opts.lyrics_center;
            // Centered jobs anchor each wrapped row around x = 0, so every row (not just the block) is centered.
            // A duet has two sides whatever the alignment setting: the second singer on the right, everything else on the left.
            let duet = l.voices.iter().any(|v| v.agent == 2);
            let align = |i: usize| match l.voices[i].agent {
                2 if duet => egui::Align::Max,
                _ if duet => egui::Align::Min,
                _ if mid => egui::Align::Center,
                _ => egui::Align::Min,
            };
            let lay = |i: usize, tx: &str, words: &[crate::backend::Word], px: f32, weight: Weight| {
                let (k, wrap) = (if bg(i) { 0.7 } else { 1. }, if duet { w * 0.85 } else { w });
                let fmt = egui::TextFormat::simple(font_w(px * k * ls, weight), Color32::WHITE);
                bp.layout_job(crate::gfx::lyrics_layout_job(tx, words, fmt, wrap, align(i)))
            };
            let gs: Vec<_> = l.lines.iter().enumerate().map(|(i, (_, tx))| lay(i, tx, l.words.get(i).map_or(&[], Vec::as_slice), 30., Weight::Extra)).collect();
            // Romaji sits under its line in a smaller face, drawn separately so it can be dimmer.
            let rs: Vec<_> = (0..n).map(|i| l.romaji.get(i).filter(|r| !r.is_empty()).map(|r| lay(i, r, &[], 17., Weight::Medium))).collect();
            let ex = |i: usize| rs[i].as_ref().map_or(0., |r| r.size().y + 2.);
            // Room above and below a line: background vocals sit closer to the line they follow than lines do to each other.
            let tucked = |i: usize| i > 0 && i < n && bg(i) && !l.lines[i].1.is_empty() && !l.lines[i - 1].1.is_empty();
            let above = |i: usize| GLOW_ROOM - if tucked(i) { BG_TUCK } else { 0. };
            let below_it = |i: usize| GLOW_ROOM - if tucked(i + 1) { BG_TUCK } else { 0. };
            let pad = |i: usize| above(i) + below_it(i);
            // Instrumental breaks (empty lines) swell open while they play: a row of three dots that fill with the break.
            let until = |i: usize| (i + 1..n).find(|&j| !bg(j)).map_or(f32::INFINITY, |j| l.lines[j].0);
            let swell: Vec<f32> = (0..n).map(|i| {
                if !l.lines[i].1.is_empty() { return 1. }
                let on = l.synced && pl.pos >= l.lines[i].0 && pl.pos < until(i);
                tween(&ctx, ui.scope_id().with(("lyr-gap", i)), on as u8 as f32, if on { 0.4 } else { 0.35 }, lyr_ease)
            }).collect();
            // Row tops from the animated heights; `ys_end` is the same with every break at its target, so the follow target
            // does not drift while one opens.
            let (mut ys, mut ys_end) = (vec![], vec![]);
            let lead = if full { area.height() * 0.38 } else { 30. };
                    let (mut ly, mut ly_end) = (lead, lead);
            for (i, g) in gs.iter().enumerate() {
                let gap = l.lines[i].1.is_empty();
                ys.push(ly);
                ys_end.push(ly_end);
                ly += if gap { gap_row * swell[i] } else { g.size().y + ex(i) + pad(i) };
                ly_end += if gap { if Some(i) == cur { gap_row } else { 0. } } else { g.size().y + ex(i) + pad(i) };
            }
            let max_scroll = (ly + area.height() * 0.8 - area.height()).max(0.);
            let wheel = if b.rect_contains_pointer(area) || crate::phone::player::flinging(ui.ctx()) { ui.input(|i| i.smooth_scroll_delta.y) } else { 0. };
            if wheel != 0. {
                ctx.data_mut(|d| d.insert_temp(lyr_wheel_id(), wheel));
            }
            let mut offs = vec![pl.scroll; n];
            let mut browsing = false;
            let mut follow = 0.;
            if l.synced && self.opts.lyrics_follow {
                let want = cur.map_or(0., |i| {
                    // A line too tall for that spot sits in the middle, so its neighbours stay in view.
                    let rh = if l.lines[i].1.is_empty() { gap_row } else { gs[i].size().y + ex(i) + pad(i) };
                    let at = ys_end[i] - lead.min(((area.height() - rh) / 2.).max(0.));
                    // An earlier line still being sung stays in view, as long as this one fits below it.
                    let top = if full { area.height() * 0.18 } else { lead };
                    l.held(i, pl.pos).map(|j| ys_end[j] - top).filter(|h| *h < at && ys_end[i] + rh - h <= area.height() * 0.85).unwrap_or(at)
                }).clamp(0., max_scroll);
                let an = &mut pl.lyr_anim;
                if an.from.len() != n || now - an.seen > 0.3 {
                    *an = LyrAnim { cur, t0: f64::NEG_INFINITY, to: want, from: vec![want; n], shown: vec![want; n], seen: now, ..Default::default() };
                }
                an.seen = now;
                if wheel != 0. {
                    let at = an.browse.map_or_else(|| an.shown.get(cur.unwrap_or(0)).copied().unwrap_or(want), |b| b.0);
                    an.browse = Some(((at - wheel).clamp(0., max_scroll), now));
                }
                follow = want;
                // Only an idle view with the playing line on screen resumes by itself; otherwise the resync button does it.
                let cur_visible = |at: f32| cur.is_none_or(|c| {
                    let rh = if l.lines[c].1.is_empty() { gap_row } else { gs[c].size().y + ex(c) + pad(c) };
                    ys[c] - at + rh > 0. && ys[c] - at < area.height()
                });
                if an.browse.is_some_and(|b| now - b.1 > BROWSE_HOLD && cur_visible(b.0)) {
                    // Hand back to following: every row animates from where the user left it.
                    let at = an.browse.take().map_or(want, |b| b.0);
                    (an.from, an.cur, an.t0, an.to, an.back) = (vec![at; n], cur, now, want, want < at);
                }
                if let Some((at, _)) = an.browse {
                    browsing = true;
                    (an.cur, an.to) = (cur, want);
                    offs = vec![at; n];
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                } else {
                    if an.cur != cur || (an.to - want).abs() > 0.5 {
                        // Interrupting: every row restarts from where it is drawn now.
                        an.back = want < an.to;
                        an.from = an.shown.clone();
                        (an.cur, an.t0, an.to) = (cur, now, want);
                    }
                    let c0 = cur.unwrap_or(0) as isize;
                    let mut moving = false;
                    for i in 0..n {
                        let d = if an.back { c0 - i as isize } else { i as isize - c0 }.clamp(0, 3) as f32;
                        let k = if reduced_motion() { 1. } else { ((now - an.t0) as f32 - d * LYR_STAGGER) / LYR_DUR };
                        moving |= k < 1.;
                        offs[i] = lerp(an.from[i]..=an.to, lyr_ease(k.clamp(0., 1.)));
                    }
                    if moving {
                        ctx.request_repaint();
                    }
                }
                an.shown.clone_from(&offs);
                pl.scroll = want;
            } else {
                // Unsynced lyrics drift down as the song plays, and `scroll` is how far the wheel has moved them from there.
                // ponytail: assumes an even pace with 10% of intro and outro; only real timestamps would do better.
                let dur = pl.dur();
                let auto = if !l.synced && self.opts.lyrics_follow && dur > 0. {
                    let end = (ly - area.height() * if full { 0.6 } else { 1. }).clamp(0., max_scroll);
                    if pl.playing {
                        ctx.request_repaint_after(std::time::Duration::from_millis(33));
                    }
                    ((pl.pos / dur - 0.1) / 0.8).clamp(0., 1.) * end
                } else {
                    0.
                };
                let at = (auto + pl.scroll - wheel).clamp(0., max_scroll);
                if wheel != 0. {
                    pl.scroll = at - auto;
                }
                offs = vec![at; n];
            }
            ctx.data_mut(|d| d.insert_temp(crate::phone::player::list_top_id(), offs.first().is_none_or(|o| *o <= 1.)));
            let lp = bp.with_clip_rect(area.expand2(vec2(GLOW_ROOM, 0.)));
            let first = crate::gfx::mark(ui).0;
            let btn = browsing.then(|| {
                let bw = crate::gfx::text_w(&bp, "Resync", font_w(12., Weight::Semi)) + 28.;
                Rect::from_min_size(pos2(x1 - bw, area.max.y - 44.), vec2(bw, 30.))
            });
            let hover_ok = l.synced && self.opts.lyrics_tap_seek && b.rect_contains_pointer(area) && !btn.is_some_and(|r| ui.rect_contains_pointer(r.expand(RESYNC_PAD)));
            let scroll_line = cur.unwrap_or(0);
            let lx = |g: &std::sync::Arc<egui::Galley>| match g.job.halign {
                egui::Align::Min => x0,
                egui::Align::Center => x0 + w / 2.,
                egui::Align::Max => x1,
            };
            for (i, g) in gs.into_iter().enumerate() {
                let gap = l.lines[i].1.is_empty();
                let rh = if gap { gap_row * swell[i] } else { g.size().y + ex(i) + pad(i) };
                let top = area.min.y + ys[i] - offs[i];
                if rh <= 0.5 || top + rh < area.min.y - 24. || top > area.max.y + 24. {
                    continue;
                }
                let row = Rect::from_min_size(pos2(x0 - GLOW_ROOM, top), vec2(w + 2. * GLOW_ROOM, rh));
                let id = ("lyr-line", i);
                let hit = hover_ok && ui.rect_contains_pointer(row.intersect(area));
                // A lifted finger leaves no hover, so the tap is read from the row itself, not from `hit`.
                let tapped = l.synced && self.opts.lyrics_tap_seek && press(ui, id, row.intersect(area)).clicked() && !crate::phone::player::caught(&ctx);
                let ha = ctx.calm_bool_ease(ui.scope_id().with(id), hit, 0.18, ease_out);
                if ha > 0. {
                    lp.rect_filled(row, rad(10.), it.tx.gamma_multiply(0.10 * ha));
                }
                if tapped {
                    seek_to = Some(l.lines[i].0);
                    pl.lyr_anim.browse = None;
                }
                // Falloff by distance from the line: dimmer and blurrier the further away; browsing or the line itself keeps it sharp.
                let active = l.active(i, cur, pl.pos);
                let di = if active { 0 } else { i.abs_diff(scroll_line).min(4) };
                let sid = ui.scope_id().with(("lyr-fx", i));
                let ta = if !l.synced { 0.95 } else if active { 1. } else if browsing { 0.5 } else { LINE_ALPHA[di] };
                let ta = if bg(i) { ta * 0.65 } else { ta };
                let tb = if !l.synced || browsing || active || hit || reduced_motion() { 0. } else { LINE_BLUR[di] };
                let a = tween(&ctx, sid.with("a"), ta, 0.4, lyr_ease);
                let r = tween(&ctx, sid.with("r"), tb, 0.4, lyr_ease);
                if gap {
                    // The dots light up one by one as the break plays and fade out just before the next line.
                    let (start, end) = (l.lines[i].0, until(i));
                    let on = l.synced && pl.pos >= start && pl.pos < end;
                    let still = reduced_motion();
                    let q = if still { 0. } else { (1. - (end - pl.pos) / 0.7).clamp(0., 1.) };
                    let out_a = 1. - q * q;
                    let (rad0, step) = (6.5 * ls, 19. * ls);
                    let span = 2. * step;
                    let cx = match align(i) {
                        egui::Align::Min => x0 + rad0,
                        egui::Align::Center => x0 + w / 2. - span / 2.,
                        egui::Align::Max => x1 - rad0 - span,
                    };
                    let mid = pos2(cx + span / 2., top + rh / 2.);
                    let s = swell[i];
                    // Each dot hops in turn, rising as it lights, glowing at the top and settling lit; the next takes off while
                    // the last is still coming down. The chain spans the break up to the closing swell, so it still reads as progress.
                    let p = ((pl.pos - start) / (end - 0.7 - start).max(0.1)).clamp(0., 1.);
                    for k in 0..3 {
                        let f = ((p - k as f32 * 0.3) / 0.4).clamp(0., 1.);
                        let hop = if still { 0. } else { (f * std::f32::consts::PI).sin() };
                        let lit = (f * 2.).min(1.);
                        let lit = lit * lit * (3. - 2. * lit);
                        // Spread from the group's middle so the swell grows the row, not just each dot.
                        let at = mid + vec2((k as f32 - 1.) * step * s, -hop * rad0 * 1.2 * s);
                        let alpha = a * swell[i] * out_a;
                        // A faint halo hugging the dot, a little stronger at the top of the hop and left on dots that have lit.
                        let glow = 0.3 * hop + 0.1 * lit;
                        if glow > 0.005 {
                            crate::gfx::glow(&lp, at, rad0 * s * (1.7 + 0.5 * hop), it.tx.gamma_multiply(glow * alpha));
                        }
                        lp.circle_filled(at, rad0 * s * lerp(0.82..=1., lit), it.tx.gamma_multiply(lerp(0.28..=1., lit) * alpha));
                    }
                    if on && !still {
                        ctx.request_repaint();
                    }
                } else {
                    let up = rs[i].as_ref().map_or(0., |rg| {
                        blur_galley(&lp, rg, pos2(lx(rg), top + above(i)), it.tx, a * 0.6, r);
                        ex(i)
                    });
                    let at = pos2(lx(&g), top + above(i) + up);
                    // Words yet to be sung keep the brightness the line had while it waited, as the line itself brightens.
                    let dim = a.min(ta * crate::gfx::UNSUNG);
                    let under = if active { dim } else { a };
                    match l.sweeping(i, pl.pos) {
                        // The blur is still easing out as the line takes focus: crossfade it with the sharp word-by-word draw.
                        Some(_) if r >= 1. => blur_galley(&lp, &g, at, it.tx, under, r),
                        Some(ws) => {
                            if r > 0.01 {
                                crate::gfx::blurred(&lp, &g, at, it.tx.gamma_multiply(under * r), 1);
                            }
                            crate::gfx::word_line(&lp, &g, at, ws, pl.pos, it.tx, [dim, a].map(|a| a * (1. - r)), if reduced_motion() { 0. } else { 2.2 * ls });
                            if pl.playing {
                                ctx.request_repaint();
                            }
                        }
                        None => blur_galley(&lp, &g, at, it.tx, a, r),
                    }
                }
            }
            // The playing line is near the top; the foot has a whole line to fade over.
            let foot = (area.height() * 0.15).max(28.);
            if fade.is_some_and(|f| fades_itself(f.0)) {
                fade_edges(ui, first, area, [28., foot]);
            } else if full && fade.is_none() {
                // Over a cover there is no backdrop to dissolve into, so the lines themselves fade at the edges.
                let d = area.height() * 0.12;
                crate::gfx::fade_content(ui, first, area.expand2(vec2(GLOW_ROOM, 0.)), [d, d, 0., 0.], [1.; 4]);
            } else if let Some((layers, fallback, c, anchor)) = fade {
                let (head, foot) = if full { (area.height() * 0.18, area.height() * 0.18) } else { (28., foot) };
                // Only as wide as the lines: there can be controls beside them.
                let across = Rect::from_x_y_ranges(area.x_range(), f32::NEG_INFINITY..=f32::INFINITY).expand2(vec2(GLOW_ROOM, 0.));
                let fp = p.with_clip_rect(below.intersect(across).intersect(p.clip_rect()));
                fade_blur_stack(&fp, layers, fallback, c, anchor, area.min.y + head, area.min.y, 1.);
                fade_blur_stack(&fp, layers, fallback, c, anchor, area.max.y - foot, area.max.y, 1.);
            }
            if let Some(r) = btn {
                // A bigger target than the pill, so a near miss doesn't seek to the line behind it.
                let hit = press(ui, "lyr-sync", r.expand(RESYNC_PAD));
                bp.rect_filled(r, rad(15.), it.s3.gamma_multiply(if hit.hovered() { 1. } else { 0.9 }));
                bp.text(r.center(), Align2::CENTER_CENTER, "Resync", font_w(12., Weight::Semi), it.tx);
                if hit.clicked() {
                    // Animate every row from where the user left it back to the playing line.
                    let an = &mut pl.lyr_anim;
                    let at = an.shown.first().copied().unwrap_or(follow);
                    (an.from, an.t0, an.to, an.back, an.browse) = (vec![at; n], now, follow, follow < at, None);
                }
            }
            if !full {
                let room = x1 - x0 - if pl.lyr_alts.is_empty() { 0. } else { 50. };
                crate::gfx::credit_line(ui, "lyr-by", pos2(x0, body.max.y - foot_h / 2.), room, l, font(12.), it.tm);
                if !pl.lyr_alts.is_empty() {
                    let y = body.max.y - foot_h / 2.;
                    cycle = chevron_pair(ui, "lyr-prov", pos2(x1 - 30., y), pos2(x1 - 10., y), 12., it.tm);
                }
            }
        }
        if let Some(s) = seek_to {
            pl.seek(s);
        }
        if let Some(fwd) = cycle {
            pl.cycle_lyrics(fwd);
        }
    }
}

fn codec_name(mime: &str) -> String {
    if mime.contains("opus") { "OPUS" } else if mime.contains("vorbis") { "VORBIS" } else if mime.contains("mp4a") { "AAC" } else { "AUDIO" }.into()
}

#[cfg(test)]
mod private_host_tests {
    use super::private_host;
    #[test]
    fn classifies_hosts() {
        for u in ["http://192.168.1.5:8096/Items/x", "http://localhost:8096/a", "http://nas/a", "https://jf.local/a", "http://[::1]:8096/a", "http://10.0.0.2/a", "http://172.20.0.1/a"] {
            assert!(private_host(u), "{u}");
        }
        for u in ["https://jf.example.com/Items/x?a=1", "http://8.8.8.8:8096/a", "https://u@media.example.org:443/a"] {
            assert!(!private_host(u), "{u}");
        }
    }
}

/// Where the art view's cover sits: full-bleed, or framed (fitted at the top of the framed box).
pub(crate) struct ArtGeom {
    /// The full-bleed square.
    pub square: Rect,
    /// Side margins of the content and the top of the art view; `body_bottom` limits a framed cover's height.
    pub x0: f32,
    pub x1: f32,
    pub base: f32,
    /// Gap between `base` and the framed box.
    pub top: f32,
    pub body_bottom: f32,
}

pub(crate) struct ArtRect {
    /// The cover in the art view.
    pub start: Rect,
    /// Aspect of the video thumbnail as it eases (1 for none), to size the compact header's thumbnail.
    pub wa: f32,
    /// 0 for a full-bleed cover, 1 once it is framed.
    pub fl: f32,
}

/// Size multiplier of framed art: eases down to 0.82 while `paused`.
pub(crate) fn pause_scale(ctx: &egui::Context, id: egui::Id, paused: bool) -> f32 {
    lerp(1.0..=0.82, ctx.calm_bool_ease(id, paused, 0.35, ease_out_soft))
}

/// The framed box: full content width, `top` below the top of the art view and ending above the title row.
fn framed_box(g: &ArtGeom) -> Rect {
    let y = g.base + g.top;
    Rect::from_min_max(pos2(g.x0, y), pos2(g.x1, (g.body_bottom - 60.).max(y)))
}

/// An item of aspect `a` fitted in the framed box: as wide as the box or as tall.
fn framed_size(g: &ArtGeom, a: f32) -> egui::Vec2 {
    let b = framed_box(g);
    let h = (b.width() / a.max(0.01)).min(b.height()).max(0.);
    vec2(h * a, h)
}

/// Shared by the sidebar card and the phone player. `wide`: the video's aspect, `framed`: floating rather than full-bleed,
/// `scale`: [`pause_scale`].
pub(crate) fn art_rect(ctx: &egui::Context, id: egui::Id, g: &ArtGeom, wide: Option<f32>, framed: bool, scale: f32) -> ArtRect {
    let secs = if reduced_motion() { 0. } else { ART_FADE };
    // All change with the song, so they ease instead of snapping.
    let fl = ctx.calm_bool_ease(id.with("framed"), framed, secs, ease_out_soft);
    let wa = ease_to(ctx, id.with("wide-a"), wide.unwrap_or(1.), secs);
    // Ease the size itself: easing the ratio would move width and height at different rates (h = w / ratio).
    let size = framed_size(g, wide.unwrap_or(1.));
    let size = vec2(ease_to(ctx, id.with("wide-w"), size.x, secs), ease_to(ctx, id.with("wide-h"), size.y, secs));
    // Every ratio sits in the same box, centred in it both ways.
    let b = framed_box(g);
    let float = Rect::from_center_size(b.center(), size);
    let mix = |a: Rect, b: Rect, k: f32| Rect::from_min_max(a.min.lerp(b.min, k), a.max.lerp(b.max, k));
    let r = mix(g.square, float, fl);
    ArtRect { start: Rect::from_center_size(r.center(), r.size() * lerp(1.0..=scale, fl)), wa, fl }
}

impl App {
    /// Video toggle and quality pill in the corner of the cover `cr`; they fade in with `show` (the pointer over it, or a touch screen's always).
    pub(crate) fn video_controls(&mut self, ui: &mut egui::Ui, cr: Rect, floats: bool, body_bottom: f32, show: bool) {
        let p = ui.painter().clone();
        let a = ui.ctx().calm_bool_ease(ui.scope_id().with("pl-vctl"), show, 0.15, ease_in_out);
        if a <= 0. {
            return;
        }
        // On a full-bleed cover the corner holds the like and menu buttons, so the controls sit above them.
        let at = if floats { pos2(cr.max.x - 24., cr.max.y - 24.) } else { pos2(cr.max.x - 24., (body_bottom - 27.).min(cr.max.y) - 48.) };
        let missing = crate::app::ffmpeg_missing();
        let (ic, tip) = match (missing, self.video_on) {
            (true, _) => (icon!("vid"), "Videos are disabled: ffmpeg was not found. Install it and restart"),
            (false, true) => (icon!("vidoff"), "Hide the video"),
            (false, false) => (icon!("vid"), "Play the video"),
        };
        let dim = if missing { 0.4 } else { 1. };
        if crate::glass::liquid_on() {
            crate::glass::new_layer(ui.ctx());
            let alpha = a * ui.opacity();
            let vt = Theme::new(0., 0., 0., true);
            let active_tint = (self.video_on && !missing).then_some((Color32::WHITE.gamma_multiply(0.35), 0.35));
            if glass_circle_button(ui, &vt, "pl-video", at, 32., ic, 16., Color32::WHITE.gamma_multiply(a * dim), active_tint, alpha, !missing).tip(&self.t, tip).clicked() && !missing {
                self.video_on = !self.video_on;
            }
        } else {
            p.circle_filled(at, 16., Color32::from_black_alpha(140).gamma_multiply(a));
            if glyph_button(ui, "pl-video", at, 32., ic, 16., Color32::WHITE.gamma_multiply(a * dim)).tip(&self.t, tip).clicked() && !missing {
                self.video_on = !self.video_on;
            }
        }
        if self.video_on && crate::phone::is_phone() {
            let at = pos2(cr.min.x + 24., at.y);
            p.circle_filled(at, 16., Color32::from_black_alpha(140).gamma_multiply(a));
            if glyph_button(ui, "pl-cinema", at, 44., icon!("expand"), 16., Color32::WHITE.gamma_multiply(a)).clicked() {
                self.set_cinema(ui.ctx(), true);
            }
        }
        if self.video_on && !missing {
            // Quality: a pill left of the toggle; click steps up through the offered heights, right-click steps down.
            let label = format!("{}p", self.video_h);
            let w = text_w(&p, &label, font_w(11., Weight::Semi)) + 16.;
            let pill = Rect::from_center_size(pos2(at.x - 16. - 6. - w / 2., at.y), vec2(w, 24.));
            let r = if crate::glass::liquid_on() {
                let alpha = a * ui.opacity();
                let vt = Theme::new(0., 0., 0., true);
                let r = press(ui, "pl-vq", pill).tip(&self.t, "Video quality (right-click for lower)");
                let gel = crate::liquid::PressEffect::update(ui, &r, 1.0);
                let body = gel.rect;
                let bd = paint_glass_capsule(ui, &vt, r.id, body, crate::liquid::MaterialKind::Clear, alpha, &gel, None, true);
                let text_ink = bd.map_or(Color32::WHITE.gamma_multiply(a), |bd| bd.adapt_ink(&vt, Color32::WHITE.gamma_multiply(a)));
                ui.painter().text(body.center(), Align2::CENTER_CENTER, &label, font_w(11. * gel.scale, Weight::Semi), text_ink);
                r
            } else {
                p.rect_filled(pill, rad(12.), Color32::from_black_alpha(140).gamma_multiply(a));
                p.text(pill.center(), Align2::CENTER_CENTER, &label, font_w(11., Weight::Semi), Color32::WHITE.gamma_multiply(a));
                press(ui, "pl-vq", pill).tip(&self.t, "Video quality (right-click for lower)")
            };
            let hs = crate::app::VIDEO_HEIGHTS;
            let i = hs.iter().position(|h| *h == self.video_h).unwrap_or(0);
            if r.clicked() {
                self.video_h = hs[(i + 1) % hs.len()];
            } else if r.menu_click() {
                self.video_h = hs[(i + hs.len() - 1) % hs.len()];
            }
        }
    }
}

#[cfg(test)]
mod flight_tests {
    #[test]
    fn cover_flight_curves() {
        let f = super::flight_curves;
        for (leaving, va) in [(false, 0.), (true, 0.), (true, 1.)] {
            assert_eq!(f(0., leaving, va), (0., 0.));
            assert_eq!(f(1., leaving, va), (1., 1.));
        }
        // Opening: size matches height. Closing: the arc, height ahead of size. Lyrics/queue: matched both ways.
        assert_eq!(f(0.5, false, 0.).0, f(0.5, false, 0.).1);
        assert_eq!(f(0.5, true, 0.), (0.25, 0.5));
        assert_eq!(f(0.3, true, 1.), (0.3, 0.3));
    }
}


#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn undo_in_any_order_restores_the_queue() {
        // "a" then "b" removed from x a b c: "b" was behind "a" though "a" had already gone.
        let ahead_a = ["x".to_string()];
        let ahead_b = ["x".to_string(), "a".to_string()];
        for a_first in [true, false] {
            let mut q = vec!["x", "c"];
            let both = [("a", &ahead_a[..]), ("b", &ahead_b[..])];
            for (id, ahead) in if a_first { both } else { [both[1], both[0]] } {
                q.insert(restore_at(&q, ahead), id);
            }
            assert_eq!(q, ["x", "a", "b", "c"]);
        }
        assert_eq!(restore_at(&["y", "z"], &ahead_a), 1);
    }

    #[test]
    fn others_songs_and_endless_mode_are_not_the_page() {
        assert!(of_page(false, "", None) && of_page(false, "ann", None));
        assert!(of_page(false, "", Some("me")) && of_page(false, "me", Some("me")));
        assert!(!of_page(false, "ann", Some("me")) && !of_page(true, "", None));
    }

    fn key(ids: &[String], cur: usize) -> u64 {
        queue_hash(ids.iter().skip(window_start(cur)).take(QUEUE_MAX).map(String::as_str))
    }

    #[test]
    fn the_shared_slice_always_holds_the_playing_song() {
        for len in [0usize, 1, 2, 599, 600, 601, 5000] {
            for cur in (0..len.max(1)).step_by(if len > 700 { 37 } else { 1 }) {
                let start = window_start(cur);
                assert!(start <= cur, "len {len} cur {cur}");
                // The index sent is inside the slice, so a receiving device's `play_from` is not handed one it refuses.
                assert!(cur - start < QUEUE_MAX, "len {len} cur {cur}: index {} past the slice", cur - start);
            }
        }
    }

    #[test]
    fn a_song_past_the_cap_still_travels_with_its_index() {
        let ids: Vec<String> = (0..QUEUE_MAX + 40).map(|i| format!("id{i}")).collect();
        let cur = QUEUE_MAX + 30;
        let start = window_start(cur);
        let slice = &ids[start..(start + QUEUE_MAX).min(ids.len())];
        assert_eq!(slice[cur - start], ids[cur]);
    }

    #[test]
    fn a_jump_finds_its_song_after_the_queue_moved() {
        let at = |i, id| jump_place(["a", "b", "c", "b", "d"].into_iter(), i, id);
        assert_eq!((at(2, "c"), at(1, "c"), at(4, "b"), at(0, "b")), (Some(2), Some(2), Some(3), Some(1)));
        // An older version names only the place; a song that is gone goes nowhere.
        assert_eq!((at(4, ""), at(9, ""), at(1, "x")), (Some(4), None, None));
    }

    #[test]
    fn the_key_is_one_fixed_value_everywhere() {
        // Not merely "the same twice": `DefaultHasher` would pass that and still differ between Rust releases.
        assert_eq!(queue_hash(["a", "b", "c"].iter().copied()), 0xcec6_4e15_5111_225d);
        // Ids are separated, so a shifted split is a different queue.
        assert_ne!(queue_hash(["ab", "c"].iter().copied()), queue_hash(["a", "bc"].iter().copied()));
        // Nothing to compare: still a value (the FNV basis), never the zero `max(1)` guards against.
        assert_ne!(queue_hash(std::iter::empty::<&str>()), 0);
    }

    #[test]
    fn songs_outside_the_slice_do_not_move_the_key() {
        let mut ids: Vec<String> = (0..QUEUE_MAX).map(|i| format!("id{i}")).collect();
        let before = key(&ids, 0);
        ids.extend((0..50).map(|i| format!("extra{i}")));
        assert_eq!(before, key(&ids, 0));
    }
}

#[cfg(test)]
mod queue_flight_tests {
    use super::*;

    #[test]
    fn skipping_again_mid_slide_moves_nothing_on_that_frame() {
        let auto = None;
        for row in 0..6 {
            let at = |c| qpos(auto, row, c);
            let before = in_flight(&[(0, 1, 0.4)], 1, at);
            // Forward again, and back again.
            assert!((in_flight(&[(0, 1, 0.4), (1, 2, 0.)], 2, at) - before).abs() < 1e-3);
            assert!((in_flight(&[(0, 1, 0.4), (1, 0, 0.)], 0, at) - before).abs() < 1e-3);
            // And it still ends at rest.
            assert_eq!(in_flight(&[(0, 1, 1.), (1, 2, 1.)], 2, at), at(2));
        }
    }

    #[test]
    fn a_mirrors_edit_keeps_what_the_speaker_played_meanwhile_out() {
        let t = |id: &str| Track { id: id.into(), ..Default::default() };
        let mut pl = Player::new(crate::audio::Engine::new(|| {}));
        pl.queue = ["a", "b", "c", "d"].iter().map(|id| song_of(&t(id))).collect();
        // Sent while "a" played; the speaker is on "b" by now.
        pl.cur = 1;
        pl.apply_upcoming("a", &[t("b"), t("d"), t("e")]);
        assert_eq!(pl.queue.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "b", "d", "e"]);
    }
}
