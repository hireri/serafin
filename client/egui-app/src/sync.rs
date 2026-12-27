//! Listening-history sync between paired devices, and the channel their settings, profile and playback share. Every frame is end-to-end encrypted with a key derived from a shared
//! secret and goes through the party server's `/relay` room, which stores nothing. Devices announce what they have
//! (`hello`) and answer with the plays the other lacks, so any set of devices converges without server state.

use crate::data::Track;
use crate::{backend, history};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use tungstenite::{stream::MaybeTlsStream, Message};

/// Plays per frame, well under the relay's 16 MiB limit even for long track lists.
const BATCH: usize = 2000;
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
    /// What the other devices call this one; empty is the default name.
    #[serde(default)]
    device_name: String,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { secret: None, device: String::new(), history: true, playback: true, settings: true, device_name: String::new() }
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
}

/// A device's playback state. `queue` is the sender's whole queue (capped), or empty when `qkey` says it is unchanged; `cur_index` is
/// the current song's place in it, which is what a `jump` names. `pos_ms` was true at `at_ms` (sender's epoch time).
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Now {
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
    },
    /// The sender's shared settings, each with when it was changed.
    Settings { set: crate::settings_sync::Fields },
    /// The shared profile: the latest edit on any device wins. `avatar` is hex PNG.
    Profile { name: String, #[serde(default)] avatar: Option<String>, at: i64 },
    Plays { plays: Vec<Play> },
    /// The 10 s keepalive: who is still here.
    Ping { dev: String, who: Who },
    Now { dev: String, now: Now },
    /// The sender is closing, so the others can stop counting it as online at once.
    Bye { dev: String },
    /// `op` is play, pause, toggle, next, prev, seek (`arg` seconds), volume (`arg` 0..1), jump (`arg` queue index),
    /// shuffle, repeat or endless.
    Cmd { to: String, op: String, #[serde(default)] arg: f64, #[serde(default)] id: u64 },
    Transfer { to: String, now: Now },
    /// Asks the playing device to `Transfer` its queue to `from`.
    Pull { to: String, from: String },
}

#[derive(Deserialize)]
struct Added {
    added: u32,
}

/// Bumped to stop the running worker (it notices within a read timeout); a worker only touches `STATUS` while its number is current.
static GEN: AtomicU64 = AtomicU64::new(0);
/// Set by `goodbye`: stop idling, so the queued bye leaves on the next loop instead of at the end of a slow poll.
static BYE: AtomicBool = AtomicBool::new(false);
/// Set by the worker once the bye has left, so `goodbye` can stop waiting.
static BYE_SENT: AtomicBool = AtomicBool::new(false);
/// The connected socket. A read timeout is a socket option, so a clone lets `goodbye` cut a blocking read short.
static SOCK: Mutex<Option<std::net::TcpStream>> = Mutex::new(None);
/// Present while a worker runs.
static POKE: Mutex<Option<Sender<()>>> = Mutex::new(None);
static STATUS: Mutex<Status> = Mutex::new(Status { linked: false, connected: false, last_sync: None, peers: 0, error: None });
static PENDING: Mutex<Option<String>> = Mutex::new(None);
static CFG: Mutex<Option<Cfg>> = Mutex::new(None);
/// Frames for the UI thread (`take_inbox`) and from it (`send`).
static INBOX: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static OUTBOX: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static SOURCES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The worker polls fast while something plays or was just sent, so a remote's taps feel immediate.
static LIVE: AtomicBool = AtomicBool::new(false);
static BURST: AtomicI64 = AtomicI64::new(0);
const FAST: Duration = Duration::from_millis(150);
const SLOW: Duration = Duration::from_secs(2);
/// The keepalive: a device that is silent for twice this is offline.
const PING: Duration = Duration::from_secs(10);

fn path() -> std::path::PathBuf {
    backend::data_dir().join("sync.json")
}

fn load() -> Cfg {
    CFG.lock().unwrap().get_or_insert_with(|| {
        let mut c: Cfg = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if c.device.is_empty() {
            c.device = hex(&random::<8>());
        }
        c
    }).clone()
}

fn save(c: &Cfg) {
    *CFG.lock().unwrap() = Some(c.clone());
    let _ = std::fs::create_dir_all(backend::data_dir());
    if let Err(e) = std::fs::write(path(), serde_json::to_vec(c).unwrap_or_default()) {
        eprintln!("sync: can't save {}: {e}", path().display());
    }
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
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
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

pub fn set_settings(on: bool) {
    let mut c = load();
    c.settings = on;
    save(&c);
    poke();
}

pub fn set_history(on: bool) {
    let mut c = load();
    c.history = on;
    save(&c);
    poke();
}

pub fn set_playback(on: bool) {
    let mut c = load();
    c.playback = on;
    save(&c);
    ping();
}

/// The name set in Settings, empty for the default.
pub fn custom_name() -> String {
    load().device_name
}

pub fn set_device_name(name: &str) {
    let mut c = load();
    c.device_name = name.trim().into();
    save(&c);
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

pub fn who() -> Who {
    Who { name: device_name(), kind: if crate::phone::is_phone() { "phone" } else { "pc" }.into(), playback: playback_on(), sources: SOURCES.lock().unwrap().clone() }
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
    send_msg(Msg::Ping { dev: device(), who: who() });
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
    // The worker is asleep in a slow poll; a queued frame alone would wait for it to end. Cut the read short instead.
    BYE.store(true, Ordering::Relaxed);
    if let Some(s) = SOCK.lock().unwrap().as_ref() {
        wake(s);
    }
    send_msg(Msg::Bye { dev: device() });
    for _ in 0..100 {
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
    if POKE.lock().unwrap().is_none() {
        return;
    }
    let mut out = OUTBOX.lock().unwrap();
    if out.len() >= 64 {
        out.remove(0);
    }
    out.push(m);
    drop(out);
    BURST.store(epoch_ms() + 3000, Ordering::Relaxed);
}

/// Frames that arrived for this device since the last call (pings, `Now`, and commands addressed to it).
pub(crate) fn take_inbox() -> Vec<Msg> {
    std::mem::take(&mut *INBOX.lock().unwrap())
}

/// Whether something plays here or is mirrored, which makes the worker listen more often.
pub fn set_live(on: bool) {
    LIVE.store(on, Ordering::Relaxed);
}

/// The current secret, or a new one (which also starts syncing).
pub fn new_code() -> String {
    let mut c = load();
    if let Some(s) = &c.secret {
        return s.clone();
    }
    let s = hex(&random::<32>());
    c.secret = Some(s.clone());
    save(&c);
    start();
    s
}

pub fn pair(code: &str) -> Result<(), String> {
    let s = parse_code(code).ok_or("That is not a pairing code")?;
    stop();
    let mut c = load();
    c.secret = Some(s);
    save(&c);
    start();
    Ok(())
}

pub fn unlink() {
    stop();
    let mut c = load();
    c.secret = None;
    save(&c);
}

fn stop() {
    GEN.fetch_add(1, Ordering::Relaxed);
    *POKE.lock().unwrap() = None;
    *STATUS.lock().unwrap() = Status::default();
}

/// Spawns the worker if a secret is saved and none runs.
pub fn start() {
    let mut poke = POKE.lock().unwrap();
    let c = load();
    let (Some(secret), None) = (c.secret, &*poke) else { return };
    let (tx, rx) = channel();
    *poke = Some(tx);
    let gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
    STATUS.lock().unwrap().linked = true;
    std::thread::spawn(move || worker(gen, secret, c.device, rx));
}

/// A play was just logged here: tell the other devices.
pub fn poke() {
    if let Some(tx) = &*POKE.lock().unwrap() {
        let _ = tx.send(());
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

fn send(ws: &mut tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, key: &[u8; 32], m: &Msg) -> Result<(), String> {
    let body = serde_json::to_vec(m).map_err(|e| e.to_string())?;
    ws.send(Message::Binary(seal(key, &body).into())).map_err(|e| e.to_string())
}

fn tcp(ws: &tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>) -> Option<&std::net::TcpStream> {
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    }
}

fn read_timeout(ws: &tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, d: Duration) {
    tcp(ws).and_then(|s| s.set_read_timeout(Some(d)).ok());
}

/// Cuts a blocking read short: the timeout is on the socket, so this wakes the worker even mid-read.
fn wake(s: &std::net::TcpStream) {
    let _ = s.set_read_timeout(Some(Duration::from_millis(1)));
}

fn hello(ws: &mut tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, key: &[u8; 32], me: &str, reply: bool) -> Result<(), String> {
    let hist = history_on();
    let have = if hist { local_plays().map(|p| newest(&p, me)).unwrap_or_default() } else { HashMap::new() };
    send(ws, key, &Msg::Hello { dev: me.into(), have, reply, hist, who: who(), pat: crate::profile::stamp(), sets: settings_on() })
}

fn worker(gen: u64, secret: String, me: String, pokes: Receiver<()>) {
    let key = derive("serafin-sync-key", &unhex(&secret).unwrap_or_default());
    let url = relay_url(&secret);
    let live = || GEN.load(Ordering::Relaxed) == gen;
    let mut attempt = 0u32;
    while live() {
        let err = match tungstenite::connect(url.as_str()) {
            Ok((mut ws, _)) => {
                attempt = 0;
                read_timeout(&ws, SLOW);
                *SOCK.lock().unwrap() = tcp(&ws).and_then(|s| s.try_clone().ok());
                BYE_SENT.store(false, Ordering::Relaxed);
                set(gen, |s| (s.connected, s.peers, s.error) = (true, 0, None));
                let e = session(&mut ws, &key, &me, gen, &pokes);
                *SOCK.lock().unwrap() = None;
                let _ = ws.close(None);
                e
            }
            Err(e) => e.to_string(),
        };
        if !live() {
            return;
        }
        set(gen, |s| (s.connected, s.error) = (false, Some(err)));
        for _ in 0..(1u32 << attempt.min(6)).min(60) {
            if !live() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        attempt += 1;
    }
}

/// Runs one connection until it fails or the worker is stopped; returns why.
fn session(ws: &mut tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, key: &[u8; 32], me: &str, gen: u64, pokes: &Receiver<()>) -> String {
    let mut heard = HashSet::new();
    if let Err(e) = hello(ws, key, me, false) {
        return e;
    }
    let mut slow = true;
    let mut pinged = std::time::Instant::now();
    while GEN.load(Ordering::Relaxed) == gen {
        if pinged.elapsed() >= PING {
            pinged = std::time::Instant::now();
            if let Err(e) = send(ws, key, &Msg::Ping { dev: me.into(), who: who() }) {
                return e;
            }
        }
        if pokes.try_iter().count() > 0 {
            if let Err(e) = hello(ws, key, me, false) {
                return e;
            }
        }
        let out = std::mem::take(&mut *OUTBOX.lock().unwrap());
        for m in out {
            if let Err(e) = send(ws, key, &m) {
                return e;
            }
            if matches!(m, Msg::Bye { .. }) {
                BYE_SENT.store(true, Ordering::Relaxed);
            }
        }
        let want_slow = !BYE.load(Ordering::Relaxed) && !LIVE.load(Ordering::Relaxed) && epoch_ms() > BURST.load(Ordering::Relaxed);
        if want_slow != slow {
            slow = want_slow;
            read_timeout(ws, if slow { SLOW } else { FAST });
        }
        match ws.read() {
            Ok(Message::Binary(b)) => {
                let Some(m) = open(key, &b).and_then(|p| serde_json::from_slice::<Msg>(&p).ok()) else { continue };
                if let Err(e) = handle(ws, key, me, gen, &mut heard, m) {
                    return e;
                }
            }
            Ok(Message::Close(_)) => return "the relay closed the connection".into(),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return e.to_string(),
        }
    }
    String::new()
}

fn handle(ws: &mut tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, key: &[u8; 32], me: &str, gen: u64, heard: &mut HashSet<String>, m: Msg) -> Result<(), String> {
    match m {
        Msg::Hello { dev, have, reply, hist, who, pat, sets } => {
            heard.insert(dev.clone());
            inbox(Msg::Ping { dev, who });
            // Plays only follow when something is missing, so a hello is also the "in sync" moment.
            set(gen, |s| (s.peers, s.last_sync) = (heard.len() as u32, Some(SystemTime::now())));
            if hist && history_on() {
                if let Ok(plays) = local_plays() {
                    for chunk in missing(&plays, &have, me).chunks(BATCH) {
                        send(ws, key, &Msg::Plays { plays: chunk.to_vec() })?;
                    }
                }
            }
            if pat < crate::profile::stamp() {
                send(ws, key, &profile_msg())?;
            }
            if let Some(m) = (sets && settings_on()).then(crate::settings_sync::message).flatten() {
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
        Msg::Settings { set } if settings_on() => crate::settings_sync::receive(set),
        Msg::Settings { .. } => {}
        Msg::Ping { dev, who } => inbox(Msg::Ping { dev, who }),
        Msg::Bye { dev } => inbox(Msg::Bye { dev }),
        Msg::Now { dev, now } if playback_on() => inbox(Msg::Now { dev, now }),
        Msg::Cmd { to, op, arg, id } if playback_on() && to == me => inbox(Msg::Cmd { to, op, arg, id }),
        Msg::Transfer { to, now } if playback_on() && to == me => inbox(Msg::Transfer { to, now }),
        Msg::Pull { to, from } if playback_on() && to == me => inbox(Msg::Pull { to, from }),
        Msg::Now { .. } | Msg::Cmd { .. } | Msg::Transfer { .. } | Msg::Pull { .. } => {}
        Msg::Plays { .. } if !history_on() => {}
        Msg::Plays { plays } => {
            let plays: Vec<Play> = plays.into_iter().filter(|p| p.dev.is_some()).collect();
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

    fn play(at: i64, dev: Option<&str>) -> Play {
        Play { at, track: serde_json::json!({"id": at.to_string()}), dev: dev.map(Into::into) }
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
    fn hello_gets_only_what_the_peer_lacks() {
        let plays = [play(1, None), play(5, None), play(2, Some("b")), play(9, Some("b")), play(3, Some("c"))];
        let have = HashMap::from([("me".to_string(), 1), ("b".to_string(), 9)]);
        let got: Vec<_> = missing(&plays, &have, "me").iter().map(|p| (p.at, p.dev.clone().unwrap())).collect();
        assert_eq!(got, [(5, "me".to_string()), (3, "c".to_string())]);
        assert_eq!(newest(&plays, "me"), HashMap::from([("me".to_string(), 5), ("b".to_string(), 9), ("c".to_string(), 3)]));
    }

    #[test]
    fn a_cut_timeout_wakes_a_read_blocked_on_the_socket() {
        // Without this the exit path waits a whole slow poll (seconds) before the bye leaves, or gives up first.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let holder = std::thread::spawn(move || l.accept().map(|_| ()));
        let s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        holder.join().unwrap().unwrap();
        let reader = s.try_clone().unwrap();
        let t0 = std::time::Instant::now();
        let blocked = std::thread::spawn(move || {
            let mut b = [0u8; 1];
            let _ = (&reader).read(&mut b).map_err(|e| e.kind());
        });
        std::thread::sleep(Duration::from_millis(50));
        wake(&s);
        blocked.join().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2), "still blocked after {:?}", t0.elapsed());
    }

    #[test]
    fn goodbye_without_a_worker_returns_at_once() {
        assert!(POKE.lock().unwrap().is_none());
        let t0 = std::time::Instant::now();
        goodbye();
        assert!(t0.elapsed() < Duration::from_millis(200));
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
