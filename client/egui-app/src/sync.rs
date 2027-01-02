//! Listening-history sync between paired devices, and the channel their settings, profile and playback share. Every frame is end-to-end encrypted with a key derived from a shared
//! secret and goes through the party server's `/relay` room, which stores nothing. Devices announce what they have
//! (`hello`) and answer with the plays the other lacks, so any set of devices converges without server state.

use crate::data::Track;
use crate::{backend, history};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use polling::{Event, Events, Poller};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::{stream::MaybeTlsStream, Message};
use x25519_dalek::{PublicKey, StaticSecret};

/// `own::Have`: the last change heard of from each device.
type Have = std::collections::BTreeMap<String, u64>;

/// Plays per frame, well under the relay's 16 MiB limit even for long track lists.
const BATCH: usize = 2000;
/// JSON per frame of playlists, for the same reason.
const FRAME: usize = 4 << 20;
/// Largest message accepted after decryption.
const MAX_PLAIN: u64 = 64 << 20;

#[derive(Clone, Default)]
pub struct Status {
    pub linked: bool,
    pub connected: bool,
    pub last_sync: Option<SystemTime>,
    /// Devices heard from on this connection.
    pub peers: u32,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Cfg {
    secret: Option<String>,
    device: String,
    /// Exchange listening history with the other devices.
    #[serde(default = "yes")]
    history: bool,
    /// Take part in playback across devices.
    #[serde(default = "yes")]
    playback: bool,
    /// Share settings with the other devices (`settings_sync`).
    #[serde(default = "yes")]
    settings: bool,
    /// Edit the same Serafin playlists.
    #[serde(default = "yes")]
    playlists: bool,
    /// Share recent search history with the other devices (`search_sync`); opt-in.
    #[serde(default)]
    searches: bool,
    /// Only read, for `renamed`: sharing picked lyrics providers was a switch of its own.
    #[serde(default = "yes", skip_serializing)]
    lyrics: bool,
    /// `settings_skipped` has today's names.
    #[serde(default)]
    renamed: bool,
    /// When the synced listening history was last cleared (epoch ms): plays up to then are gone on every linked device.
    #[serde(default)]
    plays_cleared: i64,
    /// When this device was linked. Histories cleared before that are not its own.
    #[serde(default)]
    linked_at: i64,
    /// The `settings_sync::CATEGORIES` left out, by name.
    #[serde(default)]
    settings_skipped: Vec<String>,
    /// What the other devices call this one; empty is the default name.
    #[serde(default)]
    device_name: String,
    /// This device's own private key (hex). A new secret is handed to each device under its key, so one that was unlinked can't read it.
    #[serde(default)]
    own_key: String,
    /// The other linked devices, online or not.
    #[serde(default)]
    known: Vec<Known>,
    /// Unlinkings that some device has not heard of yet.
    #[serde(default)]
    moves: Vec<Move>,
}

/// A linked device as last heard from.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Known {
    pub dev: String,
    pub name: String,
    pub kind: String,
    /// Its public key (hex), kept from the first time it was heard; empty from an older version.
    #[serde(default)]
    key: String,
    /// Epoch ms, no more than ten minutes behind.
    pub seen: i64,
}

impl Known {
    /// Whether it follows by itself when another device is unlinked; older versions have to be linked again.
    pub fn follows(&self) -> bool {
        !self.key.is_empty()
    }
}

/// The way out of a secret an unlinked device knows: one sealed note per device, delivered in the old room.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Move {
    old: String,
    notes: HashMap<String, String>,
    /// Epoch ms when it is given up.
    until: i64,
}

/// What a note says: the secret to go on with, or none for the device that is out.
#[derive(Serialize, Deserialize)]
struct Note {
    secret: Option<String>,
    gone: String,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { secret: None, device: String::new(), history: true, playback: true, settings: true, playlists: true, searches: false, lyrics: true, renamed: true, plays_cleared: 0, linked_at: 0, settings_skipped: Vec::new(), device_name: String::new(), own_key: String::new(), known: Vec::new(), moves: Vec::new() }
    }
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Play {
    at: i64,
    track: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dev: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    party: bool,
}

/// What a device tells the others about itself.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Who {
    #[serde(default)]
    pub name: String,
    /// `pc` or `phone`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub playback: bool,
    /// Ids of the sources this device can play.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Id of the device whose playback this one mirrors; empty when it follows nobody.
    #[serde(default)]
    pub following: String,
    /// A listening party can move to this device; older versions can't take one.
    #[serde(default)]
    pub party: bool,
    /// The device's public key (hex), see [`Cfg::own_key`].
    #[serde(default)]
    pub key: String,
}

/// A device's playback state. `queue` is the sender's whole queue (capped), or empty when `qkey` says it is unchanged; `cur_index` is
/// the current song's place in it, which is what a `jump` names. `pos_ms` was true at `at_ms` (sender's epoch time).
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Now {
    /// The page the sender's queue was started from.
    #[serde(default)]
    pub from: Option<crate::data::Origin>,
    pub track: Option<Track>,
    pub queue: Vec<Track>,
    pub cur_index: usize,
    pub playing: bool,
    pub pos_ms: i64,
    pub at_ms: i64,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: u8,
    /// Endless mode: when the queue runs out, the radio keeps it going.
    #[serde(default)]
    pub endless: bool,
    /// Hash of the sender's queue (`Player::queue_key`). `queue` is left empty while the receivers already hold that queue.
    #[serde(default)]
    pub qkey: u64,
    /// The id of the last command from another device that the sender has applied.
    #[serde(default)]
    pub ack: u64,
    /// A `Transfer` only: how long the current song has been heard and whether that already counted as a play, so the
    /// device it moves to does not log the same play again.
    #[serde(default)]
    pub heard: Option<(f32, bool)>,
    /// When the sender began playing (its epoch time), which settles who plays when two devices do; 0 from an older version.
    #[serde(default)]
    pub started_ms: i64,
    /// Playback is wanted but no sound is out yet, so the playhead stands still.
    #[serde(default)]
    pub loading: bool,
    /// When the frame left (sender's epoch time), set by the worker: it may have waited in the queue since `at_ms`.
    #[serde(default)]
    pub sent_ms: i64,
    /// The invite of the listening party this playback belongs to; empty for none.
    #[serde(default)]
    pub party: String,
}

impl Now {
    /// Whether the playhead moves.
    pub fn running(&self) -> bool {
        self.playing && !self.loading
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub(crate) enum Msg {
    Hello {
        dev: String,
        have: HashMap<String, i64>,
        reply: bool,
        /// The sender exchanges history (old devices always did).
        #[serde(default = "yes")]
        hist: bool,
        #[serde(default)]
        who: Who,
        /// When the sender's profile (name and picture) last changed, so the receiver sends its own only if newer.
        #[serde(default)]
        pat: i64,
        /// The sender shares settings.
        #[serde(default)]
        sets: bool,
        /// The sender shares recent search history.
        #[serde(default)]
        srch: bool,
        /// `Cfg::plays_cleared`, while the sender shares its history.
        #[serde(default)]
        cleared: i64,
        /// How far the sender has heard of each device's changes to Serafin's playlists; none when it doesn't share them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lists: Option<Have>,
    },
    /// Changes to Serafin's playlists, for the engine (`own::Delta`).
    Edits { delta: serde_json::Value },
    /// The listening history up to `at` was cleared.
    PlaysCleared { at: i64 },
    /// The sender's shared settings, each with when it was changed.
    Settings { set: crate::settings_sync::Fields },
    /// The sender's recent search history, with timestamps and tombstones.
    Searches { state: crate::search_sync::State },
    /// The sender's hand-picked lyrics providers, per song, each with when it was picked.
    LyrPicks { picks: crate::lyrics_sync::Picks },
    /// The shared profile: the latest edit on any device wins. `avatar` is hex PNG.
    Profile { name: String, #[serde(default)] avatar: Option<String>, at: i64 },
    Plays { plays: Vec<Play> },
    /// The 10 s keepalive: who is still here.
    Ping {
        dev: String,
        who: Who,
        /// The sender's epoch time, for telling its clock from ours; 0 from an older version, and in one made from a hello.
        #[serde(default)]
        at: i64,
    },
    Now { dev: String, now: Now },
    /// The sender is closing, so the others can stop counting it as online at once.
    Bye {
        dev: String,
        /// It unlinked itself and won't be back.
        #[serde(default)]
        left: bool,
    },
    /// A device was unlinked: `notes` tells each of the others, under its own key, where to go on (see [`Move`]).
    Rekey { from: String, notes: HashMap<String, String> },
    /// `dev` has read its note.
    Moved { dev: String },
    /// `op` is play, pause, toggle, next, prev, seek (`arg` seconds), volume (`arg` 0..1), jump (`arg` queue index),
    /// shuffle, repeat, endless or queue. `track` is the id of the song a `jump` means, for when the queue has moved on.
    /// `queue` is the new list of upcoming songs for `queue`, whose `track` is the id of the song it follows.
    Cmd { to: String, op: String, #[serde(default)] arg: f64, #[serde(default)] id: u64, #[serde(default)] track: String, #[serde(default, skip_serializing_if = "Vec::is_empty")] queue: Vec<Track> },
    Transfer { to: String, now: Now, #[serde(default)] from: String },
    /// Asks the playing device to `Transfer` its queue to `from`.
    Pull { to: String, from: String },
    /// The listening party `dev` holds, for the others to show; none once it is over. With `to`, that device holds it from now on.
    Party { dev: String, #[serde(default)] to: String, seat: Option<Box<crate::party::Seat>> },
    /// A party envelope (hex): for the device that holds the party, or (without `to`) what its room just told it.
    Ask { #[serde(default)] to: String, frame: String },
    /// A party member's picture, as hex PNG.
    Picture { png: String },
}

#[derive(Deserialize)]
struct Added {
    added: u32,
}

/// Bumped to stop the running worker (`stop` wakes it); a worker only touches `STATUS` while its number is current.
static GEN: AtomicU64 = AtomicU64::new(0);
/// Set by the worker once the bye has left, so `goodbye` can stop waiting.
static BYE_SENT: AtomicBool = AtomicBool::new(false);
/// Present while a worker runs; `notify` wakes it from whatever it waits for.
static POKE: Mutex<Option<Arc<Poller>>> = Mutex::new(None);
/// A `poke` is pending: the worker owes the others a hello.
static POKED: AtomicBool = AtomicBool::new(false);
/// The user did something since the last attempt to connect, so the next one shouldn't wait out its backoff.
static HURRY: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Status> = Mutex::new(Status { linked: false, connected: false, last_sync: None, peers: 0, error: None });
static PENDING: Mutex<Option<String>> = Mutex::new(None);
static CFG: Mutex<Option<Cfg>> = Mutex::new(None);
/// Frames for the UI thread (`take_inbox`) and from it (`send`).
static INBOX: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static OUTBOX: Mutex<Vec<(Instant, Msg)>> = Mutex::new(Vec::new());
static SOURCES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Serafin's playlists were changed here, and up to where the others were told of each device's changes.
static LISTS: AtomicBool = AtomicBool::new(false);
static TOLD: Mutex<Have> = Mutex::new(Have::new());
/// Those that changed on another device, for the UI thread.
static CHANGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Whom this device mirrors.
static ROLE: Mutex<String> = Mutex::new(String::new());
/// The keepalive: a device that is silent for twice this is offline.
const PING: Duration = Duration::from_secs(10);
const IO_WAIT: Duration = Duration::from_secs(8);
/// A playback frame that waited longer than this to leave is no longer what the user means.
const STALE: Duration = Duration::from_secs(3);
const MAX_BACKOFF: Duration = Duration::from_secs(15);

/// When a quiet connection is asked for a sign of life, and when it is given up.
#[derive(Clone, Copy)]
struct Timing {
    ping: Duration,
    dead: Duration,
}

/// How long an unlinking waits for devices that are off.
const MOVE_DAYS: i64 = 30;
/// A connection that only waits for a device to come back.
const SLOW: Timing = Timing { ping: Duration::from_secs(25), dead: Duration::from_secs(60) };
const TIMING: Timing = Timing { ping: Duration::from_secs(5), dead: Duration::from_secs(15) };

type Ws = tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>;

fn path() -> std::path::PathBuf {
    backend::data_dir().join("sync.json")
}

fn load() -> Cfg {
    CFG.lock().unwrap().get_or_insert_with(|| {
        let mut c: Cfg = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !c.renamed {
            (c.settings_skipped, c.renamed) = (crate::settings_sync::renamed(&c.settings_skipped, c.lyrics), true);
        }
        if c.device.is_empty() {
            c.device = hex(&random::<8>());
        }
        if c.own_key.is_empty() {
            c.own_key = hex(&random::<32>());
            // Written at once: the others keep the first key they see.
            write(&c);
        }
        c
    }).clone()
}

fn write(c: &Cfg) {
    let _ = std::fs::create_dir_all(backend::data_dir());
    if let Err(e) = std::fs::write(path(), serde_json::to_vec(c).unwrap_or_default()) {
        eprintln!("sync: can't save {}: {e}", path().display());
    }
}

/// Changes the settings in one step: the worker and the UI both do.
fn edit<R>(f: impl FnOnce(&mut Cfg) -> R) -> R {
    load();
    let mut g = CFG.lock().unwrap();
    let c = g.as_mut().unwrap();
    let r = f(c);
    write(c);
    r
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system randomness");
    b
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn derive(label: &str, secret: &[u8]) -> [u8; 32] {
    Sha256::new().chain_update(label).chain_update([0]).chain_update(secret).finalize().into()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<_>>())?
}

pub(crate) fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = gz.write_all(plain);
    let nonce = random::<24>();
    let ct = XChaCha20Poly1305::new(key.into()).encrypt(XNonce::from_slice(&nonce), gz.finish().unwrap_or_default().as_slice()).unwrap_or_default();
    [nonce.as_slice(), &ct].concat()
}

pub(crate) fn open_bounded(key: &[u8; 32], frame: &[u8], max_plain: u64) -> Option<Vec<u8>> {
    let (nonce, ct) = frame.split_at_checked(24)?;
    let gz = XChaCha20Poly1305::new(key.into()).decrypt(XNonce::from_slice(nonce), ct).ok()?;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(gz.as_slice()).take(max_plain + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max_plain).then_some(out)
}

pub(crate) fn open(key: &[u8; 32], frame: &[u8]) -> Option<Vec<u8>> {
    open_bounded(key, frame, MAX_PLAIN)
}

fn key32(s: &str) -> Option<[u8; 32]> {
    unhex(s)?.try_into().ok()
}

/// The key two devices share for a note about leaving `old`; it proves who wrote the note, too.
fn note_key(mine: &str, theirs: &str, old: &str) -> Option<[u8; 32]> {
    let dh = StaticSecret::from(key32(mine)?).diffie_hellman(&PublicKey::from(key32(theirs)?));
    dh.was_contributory().then(|| derive("serafin-rekey", &[dh.as_bytes().as_slice(), old.as_bytes()].concat()))
}

/// Takes `gone` out of `c`: a new secret, and a note about it for every device that can read one. With nobody left there is no secret.
fn cut(c: &mut Cfg, gone: &str) {
    let Some(old) = c.secret.take() else { return };
    let rest = c.known.iter().any(|k| k.dev != gone && k.follows());
    c.secret = rest.then(|| hex(&random::<32>()));
    let mut notes = HashMap::new();
    for k in &c.known {
        let note = Note { secret: c.secret.clone().filter(|_| k.dev != gone), gone: gone.into() };
        if let Some(key) = note_key(&c.own_key, &k.key, &old) {
            notes.insert(k.dev.clone(), hex(&seal(&key, &serde_json::to_vec(&note).unwrap_or_default())));
        }
    }
    // An older version can't follow, so it is out as well.
    c.known.retain(|k| k.dev != gone && k.follows());
    if !notes.is_empty() {
        c.moves.push(Move { old, notes, until: epoch_ms() + MOVE_DAYS * 86_400_000 });
    }
}

/// This device's note from `from`, if there is one and it is genuine.
fn read_note(c: &Cfg, old: &str, from: &str, notes: &HashMap<String, String>) -> Option<Note> {
    let k = c.known.iter().find(|k| k.dev == from)?;
    let plain = open(&note_key(&c.own_key, &k.key, old)?, &unhex(notes.get(&c.device)?)?)?;
    serde_json::from_slice(&plain).ok()
}

/// Pulls the 64-hex secret out of a bare code, a pairing link or a `serafin://pair/` uri.
pub(crate) fn parse_code(s: &str) -> Option<String> {
    let c = s.trim().rsplit(['#', '/']).next()?.to_ascii_lowercase();
    (c.len() == 64 && unhex(&c).is_some()).then_some(c)
}

/// The plays a peer with `have` is missing: each origin's plays newer than what it has, stamped with their origin.
/// ponytail: only the newest time per origin is compared, so a play that reaches a peer out of order is not resent.
fn missing(plays: &[Play], have: &HashMap<String, i64>, me: &str) -> Vec<Play> {
    plays
        .iter()
        .filter(|p| have.get(p.dev.as_deref().unwrap_or(me)).is_none_or(|&at| p.at > at))
        .map(|p| Play { dev: Some(p.dev.clone().unwrap_or_else(|| me.into())), ..p.clone() })
        .collect()
}

fn newest(plays: &[Play], me: &str) -> HashMap<String, i64> {
    let mut have = HashMap::new();
    for p in plays {
        let at = have.entry(p.dev.clone().unwrap_or_else(|| me.into())).or_insert(p.at);
        *at = (*at).max(p.at);
    }
    have
}

pub(crate) fn relay_url(secret: &str) -> String {
    let s = crate::party::server();
    let room = hex(&derive("serafin-sync-room", &unhex(secret).unwrap_or_default()));
    format!("{}/relay?room={room}", s.strip_suffix("/ws").unwrap_or(&s))
}

pub fn link_url(code: &str) -> String {
    let s = crate::party::server().replacen("wss://", "https://", 1).replacen("ws://", "http://", 1);
    format!("{}/pair#{code}", s.strip_suffix("/ws").unwrap_or(&s))
}

pub fn code() -> Option<String> {
    load().secret
}

pub fn linked() -> bool {
    load().secret.is_some()
}

/// This device's id in the other devices' lists.
pub fn device() -> String {
    load().device
}

pub fn history_on() -> bool {
    load().history
}

pub fn playback_on() -> bool {
    load().playback
}

pub fn settings_on() -> bool {
    load().settings
}

pub fn playlists_on() -> bool {
    load().playlists
}

pub fn set_playlists(on: bool) {
    edit(|c| c.playlists = on);
    poke();
}

/// Serafin's playlists were changed here: tell the other devices what.
pub fn lists_changed() {
    LISTS.store(true, Ordering::Relaxed);
    if let Some(p) = &*POKE.lock().unwrap() {
        let _ = p.notify();
    }
}

/// The playlists other devices changed since the last call.
pub fn take_changed_lists() -> Vec<String> {
    std::mem::take(&mut *CHANGED.lock().unwrap())
}

#[derive(Deserialize)]
struct Mine {
    me: String,
    have: Have,
}

fn my_lists() -> Option<Mine> {
    backend::get("/own/have").map_err(|e| eprintln!("sync: {e}")).ok().filter(|_| playlists_on())
}

/// Sends what a device that has `from` lacks of Serafin's playlists.
fn send_lists(ws: &mut Ws, key: &[u8; 32], from: &Have) -> Result<(), String> {
    match backend::post_json::<_, Option<serde_json::Value>>("/own/since", from) {
        Ok(Some(delta)) => pieces(delta, FRAME).into_iter().try_for_each(|delta| send(ws, key, &Msg::Edits { delta })),
        Ok(None) => Ok(()),
        Err(e) => Ok(eprintln!("sync: {e}")),
    }
}

/// Splits a delta into frames of about `max` bytes. Only the last one says how far they go, so that a part never passes for all of it.
fn pieces(mut delta: serde_json::Value, max: usize) -> Vec<serde_json::Value> {
    let lists = delta["lists"].as_object_mut().map(std::mem::take).unwrap_or_default();
    let mut out = vec![(0, serde_json::Map::new())];
    for (id, l) in lists {
        let size = l.to_string().len();
        if out.last().is_some_and(|o| o.0 > 0 && o.0 + size > max) {
            out.push((0, serde_json::Map::new()));
        }
        let last = out.last_mut().unwrap();
        last.0 += size;
        last.1.insert(id, l);
    }
    let n = out.len();
    out.into_iter().enumerate().map(|(i, (_, lists))| serde_json::json!({ "from": delta["from"], "to": if i + 1 < n { &delta["from"] } else { &delta["to"] }, "lists": lists })).collect()
}

pub fn searches_on() -> bool {
    load().searches
}

/// Whether the lyrics providers picked for single songs are shared, with the rest of the lyrics settings.
pub fn lyrics_on() -> bool {
    let c = load();
    c.settings && !c.settings_skipped.iter().any(|n| n == crate::settings_sync::LYRICS)
}

pub fn set_searches(on: bool) {
    edit(|c| c.searches = on);
    poke();
}

pub fn settings_skipped() -> Vec<String> {
    load().settings_skipped
}

pub fn set_category(name: &str, on: bool) {
    edit(|c| {
        c.settings_skipped.retain(|n| n != name);
        if !on {
            c.settings_skipped.push(name.into());
        }
    });
    poke();
}

pub fn set_settings(on: bool) {
    edit(|c| c.settings = on);
    poke();
}

pub fn set_history(on: bool) {
    edit(|c| c.history = on);
    poke();
}

pub fn set_playback(on: bool) {
    edit(|c| c.playback = on);
    ping();
}

/// The name set in Settings, empty for the default.
pub fn custom_name() -> String {
    load().device_name
}

pub fn set_device_name(name: &str) {
    edit(|c| c.device_name = name.trim().into());
    ping();
}

/// The machine's own name (a computer's hostname, a phone's name in its system settings, else its model), empty when it can't be read.
fn hostname() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        #[cfg_attr(target_os = "ios", allow(unused_variables))]
        let cmd = |prog: &str, args: &[&str]| std::process::Command::new(prog).args(args).output().ok().and_then(|o| String::from_utf8(o.stdout).ok());
        #[cfg(target_os = "ios")]
        return crate::ios::device();
        #[cfg(target_os = "android")]
        let raw = crate::android::device_name().or_else(|| cmd("getprop", &["ro.product.model"]));
        #[cfg(not(target_os = "android"))]
        #[allow(unreachable_code)]
        let raw = if cfg!(windows) {
            std::env::var("COMPUTERNAME").ok()
        } else {
            std::fs::read_to_string("/proc/sys/kernel/hostname").ok().or_else(|| cmd("hostname", &[]))
        };
        raw.map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && n != "localhost").unwrap_or_default()
    })
}

/// What the user named this device, else its hostname, else "<profile name>'s PC" or "My Phone".
pub fn device_name() -> String {
    let n = custom_name();
    if !n.is_empty() {
        return n;
    }
    if !hostname().is_empty() {
        return hostname().into();
    }
    let (me, kind) = (crate::profile::name(), if crate::phone::is_phone() { "Phone" } else { "PC" });
    if me.is_empty() { format!("My {kind}") } else { format!("{me}’s {kind}") }
}

fn own_public() -> String {
    key32(&load().own_key).map(|k| hex(PublicKey::from(&StaticSecret::from(k)).as_bytes())).unwrap_or_default()
}

/// The other linked devices, the last heard from first.
pub fn known() -> Vec<Known> {
    let mut k = load().known;
    // By day, then name: those online are heard from all the time, and a row must not move under a finger.
    k.sort_by_key(|k| (std::cmp::Reverse(k.seen / 86_400_000), k.name.to_lowercase(), k.dev.clone()));
    k
}

/// Notes that `dev` was just heard from. The disk is spared the keepalives that say nothing new.
fn remember(dev: &str, who: &Who) {
    let now = epoch_ms();
    let news = load().known.iter().find(|k| k.dev == dev).is_none_or(|k| k.name != who.name || k.kind != who.kind || k.key.is_empty() && !who.key.is_empty() || now - k.seen > 600_000);
    if !news {
        return;
    }
    edit(|c| {
        let i = c.known.iter().position(|k| k.dev == dev).unwrap_or_else(|| {
            c.known.push(Known { dev: dev.into(), ..Default::default() });
            c.known.len() - 1
        });
        let k = &mut c.known[i];
        (k.name, k.kind, k.seen) = (who.name.clone(), who.kind.clone(), now);
        if k.key.is_empty() {
            k.key = who.key.clone();
        }
        // Heard here, it has already followed.
        for m in &mut c.moves {
            m.notes.remove(dev);
        }
    });
}

/// Unlinks another device: everyone else goes on under a new secret it never learns.
pub fn remove(dev: &str) {
    stop();
    edit(|c| cut(c, dev));
    start();
}

pub fn who() -> Who {
    Who { name: device_name(), kind: if crate::phone::is_phone() { "phone" } else { "pc" }.into(), playback: playback_on(), sources: SOURCES.lock().unwrap().clone(), following: ROLE.lock().unwrap().clone(), party: true, key: own_public() }
}

/// Whom this device mirrors (empty for nobody); the others hear of a change right away.
pub fn set_role(following: &str) {
    let mut g = ROLE.lock().unwrap();
    if *g != following {
        *g = following.into();
        drop(g);
        ping();
    }
}

/// The sources this device can play; the others hear of a change right away.
pub fn set_sources(ids: Vec<String>) {
    let mut g = SOURCES.lock().unwrap();
    if *g != ids {
        *g = ids;
        drop(g);
        ping();
    }
}

/// Tells the other devices who this one is now (a new name, setting or source list).
pub fn ping() {
    send_msg(Msg::Ping { dev: device(), who: who(), at: epoch_ms() });
}

pub fn epoch_ms() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn profile_msg() -> Msg {
    let (name, avatar, at) = crate::profile::shared();
    Msg::Profile { name, avatar: avatar.map(|b| hex(&b)), at }
}

/// The app is closing: tells the other devices, and waits for that frame to leave.
pub fn goodbye() {
    if POKE.lock().unwrap().is_none() {
        return;
    }
    say_bye(false, 100);
}

/// Sends the bye and waits up to `turns` × 20 ms for it to leave.
fn say_bye(left: bool, turns: u32) {
    BYE_SENT.store(false, Ordering::Relaxed);
    send_msg(Msg::Bye { dev: device(), left });
    for _ in 0..turns {
        // Written, not merely taken from the queue: the worker marks it once `send` returned.
        if BYE_SENT.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// This device's profile changed: tell the others.
pub fn send_profile() {
    send_msg(profile_msg());
}

/// Queues a frame for the other devices.
pub(crate) fn send_msg(m: Msg) {
    let Some(poller) = POKE.lock().unwrap().clone() else { return };
    let urgent = matches!(m, Msg::Cmd { .. } | Msg::Transfer { .. } | Msg::Pull { .. } | Msg::Ask { .. });
    let mut out = OUTBOX.lock().unwrap();
    let now = Instant::now();
    out.push((now, m));
    prune(&mut out, now);
    if out.len() > 64 {
        out.remove(0);
    }
    drop(out);
    if urgent {
        HURRY.store(true, Ordering::Relaxed);
    }
    let _ = poller.notify();
}

/// Drops what is no longer worth sending: all but the newest settings, profile, ping and playback state, and playback frames
/// that are older than `STALE`.
fn prune(q: &mut Vec<(Instant, Msg)>, now: Instant) {
    let mut i = 0;
    while i < q.len() {
        let kind = std::mem::discriminant(&q[i].1);
        let latest_only = matches!(q[i].1, Msg::Settings { .. } | Msg::Searches { .. } | Msg::LyrPicks { .. } | Msg::Profile { .. } | Msg::Ping { .. } | Msg::Now { .. }) || matches!(&q[i].1, Msg::Party { to, .. } if to.is_empty());
        let Some(j) = (i + 1..q.len()).rev().find(|&j| latest_only && std::mem::discriminant(&q[j].1) == kind) else {
            i += 1;
            continue;
        };
        // A `Now` without a queue relies on an earlier one that carried it, so it takes that queue along.
        let (head, tail) = q.split_at_mut(j);
        if let (Msg::Now { now: old, .. }, Msg::Now { now: new, .. }) = (&mut head[i].1, &mut tail[0].1) {
            if new.queue.is_empty() && new.qkey == old.qkey {
                new.queue = std::mem::take(&mut old.queue);
            }
        }
        q.remove(i);
    }
    q.retain(|(at, m)| !matches!(m, Msg::Now { .. } | Msg::Cmd { .. } | Msg::Transfer { .. } | Msg::Pull { .. } | Msg::Party { .. } | Msg::Ask { .. }) || now.duration_since(*at) <= STALE);
}

/// Frames that arrived for this device since the last call (pings, `Now`, and commands addressed to it).
pub(crate) fn take_inbox() -> Vec<Msg> {
    std::mem::take(&mut *INBOX.lock().unwrap())
}

/// The current secret, or a new one (which also starts syncing).
pub fn new_code() -> String {
    if let Some(s) = load().secret {
        return s;
    }
    let s = hex(&random::<32>());
    edit(|c| (c.secret, c.linked_at, c.plays_cleared) = (Some(s.clone()), epoch_ms(), 0));
    start();
    s
}

pub fn pair(code: &str) -> Result<(), String> {
    let s = parse_code(code).ok_or("That is not a pairing code")?;
    stop();
    edit(|c| {
        if c.secret.as_ref() != Some(&s) {
            c.known.clear();
            (c.linked_at, c.plays_cleared) = (epoch_ms(), 0);
        }
        c.secret = Some(s);
    });
    start();
    Ok(())
}

pub fn unlink() {
    if status().connected {
        say_bye(true, 25);
    }
    forget();
}

/// Drops the link: the secret, who else had it, and what they were still to be told.
fn forget() {
    stop();
    edit(|c| {
        c.secret = None;
        c.known.clear();
        c.moves.clear();
    });
}

fn stop() {
    GEN.fetch_add(1, Ordering::Relaxed);
    if let Some(p) = POKE.lock().unwrap().take() {
        let _ = p.notify();
    }
    OUTBOX.lock().unwrap().clear();
    *STATUS.lock().unwrap() = Status::default();
}

/// Tells the devices still in the room of `old` what became of it, until each has read its note.
fn courier(old: String) {
    static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
    {
        let mut busy = BUSY.lock().unwrap();
        if busy.contains(&old) {
            return;
        }
        busy.push(old.clone());
    }
    std::thread::spawn(move || {
        let (key, url, me) = (derive("serafin-sync-key", &unhex(&old).unwrap_or_default()), relay_url(&old), device());
        // Read anew each time: a device seen elsewhere is struck off meanwhile, and unlinking this one drops it all.
        let notes = || load().moves.into_iter().find(|m| m.old == old && m.until > epoch_ms()).map(|m| m.notes).filter(|n| !n.is_empty());
        let mut attempt = 0;
        while notes().is_some() {
            if let (Ok(mut ws), Ok(poller)) = (dial(&url), Poller::new()) {
                attempt = 0;
                let mut tell = true;
                pump(&mut ws, &poller, SLOW, |ws, frame| {
                    if let Some(m) = frame.and_then(|b| open(&key, &b)).and_then(|p| serde_json::from_slice::<Msg>(&p).ok()) {
                        match m {
                            Msg::Moved { dev } => edit(|c| c.moves.iter_mut().filter(|m| m.old == old).for_each(|m| drop(m.notes.remove(&dev)))),
                            Msg::Hello { .. } => tell = true,
                            _ => {}
                        }
                        return Ok(Some(Duration::ZERO));
                    }
                    let Some(notes) = notes() else { return Ok(None) };
                    if std::mem::take(&mut tell) {
                        send(ws, &key, &Msg::Rekey { from: me.clone(), notes })?;
                    }
                    Ok(Some(SLOW.ping))
                });
                let _ = ws.close(None);
            }
            if notes().is_some() {
                std::thread::sleep(Duration::from_secs(5 << attempt.min(6)));
                attempt += 1;
            }
        }
        edit(|c| c.moves.retain(|m| m.old != old));
        BUSY.lock().unwrap().retain(|o| *o != old);
    });
}

/// Spawns the worker if a secret is saved and none runs.
pub fn start() {
    for m in load().moves {
        courier(m.old);
    }
    let mut poke = POKE.lock().unwrap();
    let c = load();
    let (Some(secret), None) = (c.secret, &*poke) else { return };
    let poller = match Poller::new() {
        Ok(p) => Arc::new(p),
        Err(e) => return STATUS.lock().unwrap().error = Some(e.to_string()),
    };
    *poke = Some(poller.clone());
    let gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
    STATUS.lock().unwrap().linked = true;
    std::thread::spawn(move || worker(gen, secret, c.device, &poller));
}

/// A play was just logged here: tell the other devices.
pub fn poke() {
    if let Some(p) = &*POKE.lock().unwrap() {
        POKED.store(true, Ordering::Relaxed);
        HURRY.store(true, Ordering::Relaxed);
        let _ = p.notify();
    }
}

pub fn status() -> Status {
    Status { linked: code().is_some(), ..STATUS.lock().unwrap().clone() }
}

pub fn take_pending_link() -> Option<String> {
    PENDING.lock().unwrap().take()
}

/// A pairing link opened on this device (Android deep link); the UI asks before using it.
pub(crate) fn set_pending_link(uri: &str) {
    *PENDING.lock().unwrap() = parse_code(uri);
}

fn inbox(m: Msg) {
    INBOX.lock().unwrap().push(m);
    crate::tray::wake();
}

fn set(gen: u64, f: impl FnOnce(&mut Status)) {
    if GEN.load(Ordering::Relaxed) == gen {
        f(&mut STATUS.lock().unwrap());
        crate::tray::wake();
    }
}

fn local_plays() -> Result<Vec<Play>, String> {
    // ponytail: reads the whole log (like the stats page); send only a tail if it passes ~100k plays.
    backend::get("/history/plays")
}

/// Clears the listening history, on the linked devices too while it is synced (they would send it all back otherwise).
pub fn clear_plays() -> Result<(), String> {
    let now = epoch_ms();
    drop_plays(now)?;
    if linked() && history_on() {
        edit(|c| c.plays_cleared = now);
        send_msg(Msg::PlaysCleared { at: now });
    }
    Ok(())
}

fn drop_plays(until: i64) -> Result<(), String> {
    backend::delete(&format!("/history/plays?before={until}"))?;
    history::mark_logged();
    Ok(())
}

impl Cfg {
    /// Whether a clear at `at` on another device is news here.
    fn takes_clear(&self, at: i64) -> bool {
        self.history && at > self.plays_cleared && at >= self.linked_at
    }
}

/// Another device cleared the history up to `at`. Left for its next hello when it can't be done now.
fn cleared_elsewhere(at: i64) {
    if load().takes_clear(at) {
        match drop_plays(at) {
            Ok(()) => edit(|c| c.plays_cleared = c.plays_cleared.max(at)),
            Err(e) => eprintln!("sync: {e}"),
        }
    }
}

fn send(ws: &mut Ws, key: &[u8; 32], m: &Msg) -> Result<(), String> {
    let body = serde_json::to_vec(m).map_err(|e| e.to_string())?;
    ws.send(Message::Binary(seal(key, &body).into())).map_err(|e| e.to_string())
}

fn tcp(ws: &Ws) -> Option<&std::net::TcpStream> {
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    }
}

/// How far each device's clock is from ours. A frame's age when it arrives is that difference plus the time it travelled, so the
/// smallest of the last few is the closest to the truth.
#[derive(Default)]
struct Clocks(HashMap<String, VecDeque<i64>>);

impl Clocks {
    /// Notes a frame `dev` stamped `at`, and returns what to add to its times to get ours.
    fn offset(&mut self, dev: &str, at: i64, now: i64) -> i64 {
        if dev.is_empty() || at <= 0 {
            return 0;
        }
        let q = self.0.entry(dev.into()).or_default();
        if q.len() >= 8 {
            q.pop_front();
        }
        q.push_back(now - at);
        q.iter().copied().min().unwrap_or(0)
    }

    /// Puts the times in a frame from `dev` on our clock.
    fn localise(&mut self, dev: &str, n: &mut Now, now: i64) {
        let by = self.offset(dev, if n.sent_ms > 0 { n.sent_ms } else { n.at_ms }, now);
        n.at_ms += by;
        if n.started_ms > 0 {
            n.started_ms += by;
        }
    }
}

/// Connects to the relay. Unlike `tungstenite::connect` it gives up on a network that swallows everything, and no later write
/// can block for longer than `IO_WAIT`. The read timeout is `IO_WAIT` too until the caller sets its own.
pub(crate) fn dial(url: &str) -> Result<tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, String> {
    use std::net::ToSocketAddrs;
    let uri: tungstenite::http::Uri = url.parse().map_err(|e| format!("bad address: {e}"))?;
    let host = uri.host().ok_or("bad address")?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let mut last = "no address for the server".to_string();
    for a in (host.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|e| e.to_string())? {
        match std::net::TcpStream::connect_timeout(&a, IO_WAIT) {
            Ok(s) => {
                let _ = (s.set_nodelay(true), s.set_read_timeout(Some(IO_WAIT)), s.set_write_timeout(Some(IO_WAIT)));
                return tungstenite::client_tls(url, s).map(|(ws, _)| ws).map_err(|e| e.to_string());
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

fn hello(ws: &mut Ws, key: &[u8; 32], me: &str, reply: bool) -> Result<(), String> {
    let hist = history_on();
    let have = if hist { local_plays().map(|p| newest(&p, me)).unwrap_or_default() } else { HashMap::new() };
    send(ws, key, &Msg::Hello { dev: me.into(), have, reply, hist, who: who(), pat: crate::profile::stamp(), sets: settings_on(), srch: searches_on(), cleared: if hist { load().plays_cleared } else { 0 }, lists: my_lists().map(|m| m.have) })
}

fn worker(gen: u64, secret: String, me: String, poller: &Poller) {
    let key = derive("serafin-sync-key", &unhex(&secret).unwrap_or_default());
    let url = relay_url(&secret);
    let live = || GEN.load(Ordering::Relaxed) == gen;
    let mut attempt = 0u32;
    while live() {
        HURRY.store(false, Ordering::Relaxed);
        let err = match dial(&url) {
            Ok(mut ws) => {
                attempt = 0;
                BYE_SENT.store(false, Ordering::Relaxed);
                set(gen, |s| (s.connected, s.peers, s.error) = (true, 0, None));
                let e = session(&mut ws, &key, &me, gen, poller);
                let _ = ws.close(None);
                e
            }
            Err(e) => e,
        };
        if !live() {
            return;
        }
        set(gen, |s| (s.connected, s.error) = (false, Some(err)));
        let (since, backoff) = (Instant::now(), Duration::from_secs(1 << attempt.min(4)).min(MAX_BACKOFF));
        while live() {
            // A second at the very least, however busy the user is.
            let wait = if HURRY.load(Ordering::Relaxed) { Duration::from_secs(1) } else { backoff };
            let Some(left) = wait.checked_sub(since.elapsed()).filter(|d| !d.is_zero()) else { break };
            let _ = poller.wait(&mut Events::new(), Some(left));
        }
        attempt += 1;
    }
}

/// Runs one connection until it fails or the worker is stopped; returns why.
fn session(ws: &mut Ws, key: &[u8; 32], me: &str, gen: u64, poller: &Poller) -> String {
    let mut heard = HashSet::new();
    let mut clocks = Clocks::default();
    POKED.store(false, Ordering::Relaxed);
    // The greeting says how far this device goes, and brings what the others lack to them.
    LISTS.store(false, Ordering::Relaxed);
    *TOLD.lock().unwrap() = my_lists().map(|m| m.have).unwrap_or_default();
    if let Err(e) = hello(ws, key, me, false) {
        return e;
    }
    let mut pinged = Instant::now();
    pump(ws, poller, TIMING, |ws, frame| {
        if let Some(b) = frame {
            if let Some(m) = open(key, &b).and_then(|p| serde_json::from_slice::<Msg>(&p).ok()) {
                handle(ws, key, me, gen, &mut heard, &mut clocks, m)?;
            }
            return Ok(Some(Duration::ZERO));
        }
        if GEN.load(Ordering::Relaxed) != gen {
            return Ok(None);
        }
        if pinged.elapsed() >= PING {
            pinged = Instant::now();
            send(ws, key, &Msg::Ping { dev: me.into(), who: who(), at: epoch_ms() })?;
        }
        if POKED.swap(false, Ordering::Relaxed) {
            hello(ws, key, me, false)?;
        }
        if LISTS.swap(false, Ordering::Relaxed) {
            if let Some(mine) = my_lists() {
                let told = TOLD.lock().unwrap().clone();
                send_lists(ws, key, &told)?;
                *TOLD.lock().unwrap() = mine.have;
            }
        }
        let mut out = std::mem::take(&mut *OUTBOX.lock().unwrap());
        prune(&mut out, Instant::now());
        let mut out = out.into_iter();
        while let Some((at, mut m)) = out.next() {
            if let Msg::Now { now, .. } | Msg::Transfer { now, .. } = &mut m {
                now.sent_ms = epoch_ms();
            }
            if let Msg::Party { seat: Some(s), .. } = &mut m {
                s.at_ms = epoch_ms();
            }
            if let Err(e) = send(ws, key, &m) {
                // What didn't leave goes back in front of what was queued meanwhile, for the next connection.
                let mut q = OUTBOX.lock().unwrap();
                if GEN.load(Ordering::Relaxed) == gen {
                    q.splice(0..0, std::iter::once((at, m)).chain(out));
                }
                return Err(e);
            }
            if matches!(m, Msg::Bye { .. }) {
                BYE_SENT.store(true, Ordering::Relaxed);
            }
        }
        Ok(Some(PING.saturating_sub(pinged.elapsed())))
    })
}

/// Drives a connection. `turn(ws, None)` sends what is due and returns how long it can wait to be called again, or `None` to
/// stop; `turn(ws, Some(frame))` takes a frame that arrived. In between, this sleeps until the socket has something to read
/// or `poller` is notified. Returns why the connection ended, empty when `turn` stopped it.
fn pump(ws: &mut Ws, poller: &Poller, t: Timing, mut turn: impl FnMut(&mut Ws, Option<Vec<u8>>) -> Result<Option<Duration>, String>) -> String {
    let text = |e: std::io::Error| e.to_string();
    let sock = match tcp(ws).map(std::net::TcpStream::try_clone) {
        Some(Ok(s)) => s,
        Some(Err(e)) => return text(e),
        None => return "unsupported connection".into(),
    };
    // SAFETY: the socket is taken out of the poller below, before it is dropped.
    if let Err(e) = unsafe { poller.add(&sock, Event::readable(0)) } {
        return text(e);
    }
    let mut run = || -> Result<(), String> {
        let mut events = Events::new();
        let (mut heard, mut pinged) = (Instant::now(), Instant::now());
        loop {
            let Some(next) = turn(ws, None)? else { return Ok(()) };
            // Everything there is must be read before sleeping: TLS may hold data the socket no longer shows.
            loop {
                // Only reads are non-blocking; writes keep blocking for up to `IO_WAIT`.
                sock.set_nonblocking(true).map_err(text)?;
                let got = ws.read();
                sock.set_nonblocking(false).map_err(text)?;
                match got {
                    Ok(Message::Close(_)) => return Err("the relay closed the connection".into()),
                    Ok(m) => {
                        if let Message::Binary(b) = m {
                            turn(ws, Some(b.into()))?;
                        }
                        heard = Instant::now();
                    }
                    Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e.to_string()),
                }
            }
            if heard.elapsed() >= t.dead {
                return Err("the connection went silent".into());
            }
            if heard.max(pinged).elapsed() >= t.ping {
                ws.send(Message::Ping(Default::default())).map_err(|e| e.to_string())?;
                pinged = Instant::now();
            }
            let wait = next.min(t.ping.saturating_sub(heard.max(pinged).elapsed())).min(t.dead.saturating_sub(heard.elapsed()));
            events.clear();
            poller.modify(&sock, Event::readable(0)).map_err(text)?;
            poller.wait(&mut events, Some(wait)).map_err(text)?;
            // Part of a large frame is a sign of life too.
            if !events.is_empty() {
                heard = Instant::now();
            }
        }
    };
    let end = run().err().unwrap_or_default();
    let _ = poller.delete(&sock);
    end
}

fn handle(ws: &mut Ws, key: &[u8; 32], me: &str, gen: u64, heard: &mut HashSet<String>, clocks: &mut Clocks, m: Msg) -> Result<(), String> {
    match m {
        Msg::Hello { dev, have, reply, hist, who, pat, sets, srch, cleared, lists } => {
            heard.insert(dev.clone());
            remember(&dev, &who);
            inbox(Msg::Ping { dev, who, at: 0 });
            // Plays only follow when something is missing, so a hello is also the "in sync" moment.
            set(gen, |s| (s.peers, s.last_sync) = (heard.len() as u32, Some(SystemTime::now())));
            if hist && history_on() {
                cleared_elsewhere(cleared);
                if let Ok(plays) = local_plays() {
                    for chunk in missing(&plays, &have, me).chunks(BATCH) {
                        send(ws, key, &Msg::Plays { plays: chunk.to_vec() })?;
                    }
                }
            }
            if let Some(have) = lists.filter(|_| playlists_on()) {
                send_lists(ws, key, &have)?;
            }
            if pat < crate::profile::stamp() {
                send(ws, key, &profile_msg())?;
            }
            if let Some(m) = (sets && settings_on()).then(crate::settings_sync::message).flatten() {
                send(ws, key, &m)?;
            }
            if let Some(m) = (srch && searches_on()).then(crate::search_sync::message).flatten() {
                send(ws, key, &m)?;
            }
            if let Some(m) = lyrics_on().then(crate::lyrics_sync::message).flatten() {
                send(ws, key, &m)?;
            }
            if !reply {
                hello(ws, key, me, true)?;
            }
        }
        Msg::Profile { name, avatar, at } => {
            if crate::profile::apply(&name, avatar.as_deref().and_then(unhex), at) {
                crate::tray::wake();
            }
        }
        Msg::Edits { delta } if playlists_on() => {
            #[derive(Deserialize)]
            struct Merged {
                changed: Vec<String>,
                gap: bool,
            }
            match backend::post_json::<_, Merged>("/own/merge", &delta) {
                Ok(m) => {
                    if !m.changed.is_empty() {
                        CHANGED.lock().unwrap().extend(m.changed);
                        crate::tray::wake();
                    }
                    if m.gap {
                        return hello(ws, key, me, false);
                    }
                    // Everyone in the room got the same frame, so it needn't be passed on.
                    if let (Some(mine), Ok(to)) = (my_lists(), Have::deserialize(&delta["to"])) {
                        let mut told = TOLD.lock().unwrap();
                        for (dev, at) in to.into_iter().filter(|t| t.0 != mine.me) {
                            let t = told.entry(dev).or_default();
                            *t = at.max(*t);
                        }
                    }
                }
                Err(e) => eprintln!("sync: {e}"),
            }
        }
        Msg::Edits { .. } => {}
        Msg::Settings { set } if settings_on() => crate::settings_sync::receive(set),
        Msg::Settings { .. } => {}
        Msg::Searches { state } if searches_on() => crate::search_sync::receive(state),
        Msg::Searches { .. } => {}
        Msg::LyrPicks { picks } if lyrics_on() => crate::lyrics_sync::receive(picks),
        Msg::LyrPicks { .. } => {}
        Msg::Ping { dev, who, at } => {
            clocks.offset(&dev, at, epoch_ms());
            remember(&dev, &who);
            inbox(Msg::Ping { dev, who, at });
        }
        Msg::Bye { dev, left } => {
            edit(|c| {
                if left {
                    c.known.retain(|k| k.dev != dev);
                } else if let Some(k) = c.known.iter_mut().find(|k| k.dev == dev) {
                    k.seen = epoch_ms();
                }
            });
            inbox(Msg::Bye { dev, left });
        }
        Msg::Rekey { from, notes } => {
            let c = load();
            let Some(old) = c.secret.clone().filter(|_| GEN.load(Ordering::Relaxed) == gen) else { return Ok(()) };
            let Some(note) = read_note(&c, &old, &from, &notes) else { return Ok(()) };
            send(ws, key, &Msg::Moved { dev: me.into() })?;
            match note.secret {
                None => {
                    forget();
                    crate::toast::info("Another device unlinked this one");
                }
                Some(s) => {
                    stop();
                    edit(|c| {
                        c.known.retain(|k| k.dev != note.gone);
                        c.secret = Some(s);
                    });
                    start();
                }
            }
        }
        Msg::Moved { .. } => {}
        Msg::Now { dev, mut now } if playback_on() => {
            clocks.localise(&dev, &mut now, epoch_ms());
            inbox(Msg::Now { dev, now });
        }
        Msg::Cmd { to, op, arg, id, track, queue } if playback_on() && to == me => inbox(Msg::Cmd { to, op, arg, id, track, queue }),
        Msg::Transfer { to, mut now, from } if playback_on() && to == me => {
            clocks.localise(&from, &mut now, epoch_ms());
            inbox(Msg::Transfer { to, now, from });
        }
        Msg::Pull { to, from } if playback_on() && to == me => inbox(Msg::Pull { to, from }),
        Msg::Party { dev, to, mut seat } if playback_on() => {
            if let Some(s) = &mut seat {
                s.shift = clocks.offset(&dev, s.at_ms, epoch_ms());
            }
            inbox(Msg::Party { dev, to, seat });
        }
        Msg::Ask { to, frame } if playback_on() && (to.is_empty() || to == me) => inbox(Msg::Ask { to, frame }),
        Msg::Picture { png } if playback_on() => {
            if let Some(png) = unhex(&png).filter(|p| crate::party_net::valid_avatar_png(p)) {
                crate::profile::remember(png);
                crate::tray::wake();
            }
        }
        Msg::Now { .. } | Msg::Cmd { .. } | Msg::Transfer { .. } | Msg::Pull { .. } | Msg::Party { .. } | Msg::Ask { .. } | Msg::Picture { .. } => {}
        Msg::PlaysCleared { at } => cleared_elsewhere(at),
        Msg::Plays { .. } if !history_on() => {}
        Msg::Plays { plays } => {
            let since = load().plays_cleared;
            let plays: Vec<Play> = plays.into_iter().filter(|p| p.dev.is_some() && p.at > since).collect();
            match backend::post_json::<_, Added>("/history/import", &plays) {
                Ok(a) => {
                    if a.added > 0 {
                        history::mark_logged();
                    }
                    set(gen, |s| s.last_sync = Some(SystemTime::now()));
                }
                Err(e) => eprintln!("sync import: {e}"),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clear_from_before_linking_leaves_this_history_alone() {
        let c = Cfg { linked_at: 100, plays_cleared: 200, ..Default::default() };
        assert!(c.takes_clear(300) && !c.takes_clear(200));
        assert!(!Cfg { plays_cleared: 0, ..c.clone() }.takes_clear(50));
        assert!(!Cfg { history: false, ..c }.takes_clear(300));
    }

    fn play(at: i64, dev: Option<&str>) -> Play {
        Play { at, track: serde_json::json!({"id": at.to_string()}), dev: dev.map(Into::into), party: false }
    }

    #[test]
    fn frames_round_trip_and_reject_tampering() {
        let key = derive("serafin-sync-key", b"secret");
        let mut f = seal(&key, b"hello plays");
        assert_eq!(open(&key, &f).as_deref(), Some(&b"hello plays"[..]));
        assert!(open(&derive("serafin-sync-key", b"other"), &f).is_none());
        *f.last_mut().unwrap() ^= 1;
        assert!(open(&key, &f).is_none());
        assert!(open(&key, b"short").is_none());
    }

    #[test]
    fn an_unlinked_device_never_learns_the_new_secret() {
        let new = |dev: &str| Cfg { device: dev.into(), own_key: hex(&random::<32>()), secret: Some("0a".repeat(32)), ..Default::default() };
        let public = |c: &Cfg| hex(PublicKey::from(&StaticSecret::from(key32(&c.own_key).unwrap())).as_bytes());
        let (mut a, mut b, mut lost) = (new("a"), new("b"), new("lost"));
        let all: Vec<Known> = [&a, &b, &lost].map(|c| Known { dev: c.device.clone(), key: public(c), ..Default::default() }).into();
        for c in [&mut a, &mut b, &mut lost] {
            c.known = all.iter().filter(|k| k.dev != c.device).cloned().collect();
        }
        a.known.push(Known { dev: "older".into(), ..Default::default() });
        cut(&mut a, "lost");
        let m = &a.moves[0];
        assert!(a.secret.is_some() && a.secret != b.secret && m.old == *b.secret.as_ref().unwrap());
        assert_eq!(a.known.iter().map(|k| k.dev.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(read_note(&b, &m.old, "a", &m.notes).unwrap().secret, a.secret);
        // The lost one reads that it is out, and can't read the other's note.
        assert_eq!(read_note(&lost, &m.old, "a", &m.notes).unwrap().secret, None);
        let stolen = HashMap::from([("lost".to_string(), m.notes["b"].clone())]);
        assert!(read_note(&lost, &m.old, "a", &stolen).is_none());
        // Nobody else can write one, and one can't be used again under a later secret.
        assert!(read_note(&b, &m.old, "lost", &m.notes).is_none());
        assert!(read_note(&b, a.secret.as_ref().unwrap(), "a", &m.notes).is_none());
        cut(&mut a, "b");
        assert!(a.secret.is_none() && a.known.is_empty());
    }

    #[test]
    fn times_from_a_wrong_clock_come_out_on_ours() {
        // The other clock is an hour ahead, and the first frame took a second to get here.
        let (h, mut c) = (3_600_000, Clocks::default());
        let at = |t: i64| Now { at_ms: t + h, started_ms: 500 + h, ..Default::default() };
        c.localise("b", &mut at(1_000), 2_000);
        let mut n = at(5_000);
        c.localise("b", &mut n, 5_040);
        assert_eq!((n.at_ms, n.started_ms), (5_040, 540));
        // A slow frame leans on the quick one before it.
        let mut late = at(9_000);
        c.localise("b", &mut late, 11_000);
        assert_eq!(late.at_ms, 9_040);
        // One that waited two seconds to leave is old, not from another clock.
        let mut held = Now { sent_ms: 3_000 + h, ..at(1_000) };
        Clocks::default().localise("b", &mut held, 3_000);
        assert_eq!((held.at_ms, held.started_ms), (1_000, 500));
    }

    #[test]
    fn hello_gets_only_what_the_peer_lacks() {
        let plays = [play(1, None), play(5, None), play(2, Some("b")), play(9, Some("b")), play(3, Some("c"))];
        let have = HashMap::from([("me".to_string(), 1), ("b".to_string(), 9)]);
        let got: Vec<_> = missing(&plays, &have, "me").iter().map(|p| (p.at, p.dev.clone().unwrap())).collect();
        assert_eq!(got, [(5, "me".to_string()), (3, "c".to_string())]);
        assert_eq!(newest(&plays, "me"), HashMap::from([("me".to_string(), 5), ("b".to_string(), 9), ("c".to_string(), 3)]));
    }

    /// A relay on localhost. When `reads`, it passes on what arrives (and so answers pings), else it stays mute but open.
    fn peer(reads: bool) -> (Ws, std::sync::mpsc::Receiver<Vec<u8>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
            while reads {
                match ws.read() {
                    Ok(Message::Binary(b)) => drop(tx.send(b.to_vec())),
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
            std::thread::sleep(Duration::from_secs(10));
        });
        (dial(&url).unwrap(), rx)
    }

    #[test]
    fn a_queued_frame_leaves_an_idle_connection_at_once() {
        let (mut ws, got) = peer(true);
        let poller = Arc::new(Poller::new().unwrap());
        let queue = Arc::new(Mutex::new(None::<&str>));
        let (p, q) = (poller.clone(), queue.clone());
        let worker = std::thread::spawn(move || {
            pump(&mut ws, &p, TIMING, |ws, _| match q.lock().unwrap().take() {
                Some("stop") => Ok(None),
                m => {
                    if let Some(m) = m {
                        ws.send(Message::Binary(m.as_bytes().to_vec().into())).map_err(|e| e.to_string())?;
                    }
                    Ok(Some(PING))
                }
            })
        });
        for m in ["one", "two"] {
            std::thread::sleep(Duration::from_millis(100));
            let t0 = Instant::now();
            *queue.lock().unwrap() = Some(m);
            poller.notify().unwrap();
            assert_eq!(got.recv_timeout(Duration::from_secs(1)).unwrap(), m.as_bytes());
            assert!(t0.elapsed() < Duration::from_millis(500), "took {:?}", t0.elapsed());
        }
        *queue.lock().unwrap() = Some("stop");
        poller.notify().unwrap();
        assert_eq!(worker.join().unwrap(), "");
    }

    #[test]
    fn silence_ends_a_connection_and_pongs_keep_it() {
        let t = Timing { ping: Duration::from_millis(100), dead: Duration::from_millis(400) };
        let poller = Poller::new().unwrap();
        for (reads, end) in [(false, "the connection went silent"), (true, "")] {
            let (mut ws, _got) = peer(reads);
            let (t0, mut turns) = (Instant::now(), 0);
            let why = pump(&mut ws, &poller, t, |_, _| {
                turns += 1;
                Ok((t0.elapsed() < t.dead * 2).then_some(t.dead))
            });
            assert_eq!(why, end);
            assert!(t0.elapsed() >= t.dead && t0.elapsed() < Duration::from_millis(1500), "{:?}", t0.elapsed());
            // It sleeps between pings instead of spinning.
            assert!(turns < 30, "{turns} turns");
        }
    }

    #[test]
    fn a_queue_keeps_only_what_is_still_worth_sending() {
        let t0 = Instant::now();
        let now = t0 + STALE * 2;
        let state = |qkey, songs: usize, pos_ms| Msg::Now { dev: "a".into(), now: Now { qkey, pos_ms, queue: vec![Track::default(); songs], ..Default::default() } };
        let cmd = |op: &str| Msg::Cmd { to: "b".into(), op: op.into(), arg: 0., id: 0, track: String::new(), queue: vec![] };
        let profile = |name: &str| Msg::Profile { name: name.into(), avatar: None, at: 0 };
        let kept = |mut q: Vec<(Instant, Msg)>| {
            prune(&mut q, now);
            q.iter().map(|(_, m)| serde_json::to_string(m).unwrap()).collect::<Vec<_>>()
        };
        let want = |m: &[Msg]| m.iter().map(|m| serde_json::to_string(m).unwrap()).collect::<Vec<_>>();

        // Old playback frames go; the latest profile stays however old it is.
        let q = vec![(t0, profile("x")), (t0, cmd("next")), (t0, profile("y")), (t0, state(1, 1, 0)), (now, cmd("play")), (now, cmd("play"))];
        assert_eq!(kept(q), want(&[profile("y"), cmd("play"), cmd("play")]));
        // The newest state takes over the queue it relies on, even from a frame that is itself too old.
        assert_eq!(kept(vec![(t0, state(1, 2, 0)), (now, state(1, 0, 5))]), want(&[state(1, 2, 5)]));
        // Another queue's songs are not its own.
        assert_eq!(kept(vec![(now, state(1, 2, 0)), (now, state(2, 0, 5))]), want(&[state(2, 0, 5)]));
        assert_eq!(kept(vec![(now, state(1, 2, 0)), (now, state(1, 0, 5)), (now, state(1, 0, 9))]), want(&[state(1, 2, 9)]));
    }

    #[test]
    fn goodbye_without_a_worker_returns_at_once() {
        assert!(POKE.lock().unwrap().is_none());
        let t0 = std::time::Instant::now();
        goodbye();
        assert!(t0.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn only_the_last_piece_says_how_far_it_goes() {
        let delta = serde_json::json!({ "from": { "a": 1 }, "to": { "a": 9 }, "lists": { "x": "0123456789", "y": "0123456789", "z": "0" } });
        let got = pieces(delta.clone(), 15);
        assert_eq!(got.iter().map(|p| p["to"]["a"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 9]);
        assert_eq!(got.iter().map(|p| p["lists"].as_object().unwrap().len()).sum::<usize>(), 3);
        assert_eq!(pieces(delta.clone(), 1000), [delta]);
    }

    #[test]
    fn codes_parse_from_links() {
        let c = "ab".repeat(32);
        assert_eq!(parse_code(&format!(" https://party.aveline.fish/pair#{c}\n")), Some(c.clone()));
        assert_eq!(parse_code(&format!("serafin://pair/{}", c.to_uppercase())), Some(c.clone()));
        assert_eq!(parse_code(&c), Some(c));
        assert_eq!(parse_code("abcd"), None);
    }
}
