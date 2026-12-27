//! The party's encrypted transport. The server is a dumb relay (`/relay?room=`): everything on it is sealed with a key
//! from the invite, and the host's app runs the room (`room_engine`). Members talk only to the host, each pair under its
//! own X25519 key, so a member can neither read nor forge another's frames. The host's beacon tells guests who it is.
//! party.rs keeps its channels of encoded `Envelope`s: this thread is what used to be the metroserver socket.

use crate::party::{pb, Clock, In, Report};
use crate::room_engine::{Engine, Out, To};
use crate::sync::{derive, dial, hex, open_bounded, random, seal, unhex};
use eframe::egui::Context;
use prost::Message;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{stream::MaybeTlsStream, Message as Ws};
use x25519_dalek::{PublicKey, StaticSecret};

const BEACON_EVERY: Duration = Duration::from_secs(3);
const TICK_EVERY: Duration = Duration::from_millis(250);
/// A member the host has not heard from for this long counts as disconnected.
const SILENT: Duration = Duration::from_secs(15);
const FIRST_BEACON: Duration = Duration::from_secs(10);
/// The relay drops a connection's frames past 60 in 5 s. We stay under that: this many at once, then so many a second.
const BURST: f32 = 40.;
const REFILL: f32 = 3.;
/// Frames of the allowance only beacons and hellos may use.
const RESERVE: f32 = 3.;
/// Most sealed bytes that share one frame (the relay takes 2 MiB, and queues 4 MiB for a slow member).
const MAX_BATCH: usize = 512 << 10;
const PING_EVERY: Duration = Duration::from_secs(5);
const MAX_AVATAR: usize = 256 << 10;
const MAX_PARTY_PLAIN: u64 = 2 << 20;

/// Checks PNG magic, size limit, and IHDR dimensions (<= 256x256) without decoding pixels (blocks PNG decompression bombs).
pub(crate) fn valid_avatar_png(png: &[u8]) -> bool {
    if png.len() < 24 || png.len() > MAX_AVATAR || !png.starts_with(b"\x89PNG\r\n\x1a\n") || &png[12..16] != b"IHDR" {
        return false;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (1..=256).contains(&w) && (1..=256).contains(&h)
}

/// How long the connection may take over things; tests shorten these.
#[derive(Clone)]
pub struct Times {
    /// Between WebSocket pings, which the relay answers itself.
    pub ping: Duration,
    /// Nothing at all from the relay for this long, answers included: the connection is dead.
    pub quiet: Duration,
    /// A guest who is connected but has no beacon for this long takes the host as gone.
    pub host_gone: Duration,
    /// The first pause between dials; it grows to four times this.
    pub retry: Duration,
    /// Offline for this long ends the party here. The host keeps a seat for 90 s, counted from when it noticed.
    pub give_up: Duration,
}

impl Default for Times {
    fn default() -> Times {
        let s = Duration::from_secs;
        Times { ping: s(5), quiet: s(15), host_gone: s(45), retry: s(1), give_up: s(180) }
    }
}

type Sock = tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>;

/// What goes on the relay (inside the invite-key seal). An empty `to` is a beacon (`body` empty) or a host request (`body` = [1]).
/// With `parts` it carries several bodies and `to` is `BATCH`, which is nobody's key, so versions without `parts` skip it.
#[derive(Clone, PartialEq, Message)]
struct Frame {
    #[prost(bytes = "vec", tag = "1")]
    from: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    to: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    body: Vec<u8>,
    /// Sender's ephemeral X25519 public key for forward secrecy (32 bytes).
    #[prost(bytes = "vec", tag = "4")]
    eph: Vec<u8>,
    /// Monotonic sequence number for beacons.
    #[prost(uint64, tag = "5")]
    seq: u64,
    #[prost(message, repeated, tag = "6")]
    parts: Vec<Part>,
}

const BATCH: [u8; 1] = [0];

/// One member's sealed body in a shared frame.
#[derive(Clone, PartialEq, Message)]
struct Part {
    #[prost(bytes = "vec", tag = "1")]
    to: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    body: Vec<u8>,
}

/// Pairwise-encrypted payload with a monotonic per-direction sequence number for replay protection.
#[derive(Clone, PartialEq, Message)]
struct SealedBody {
    #[prost(uint64, tag = "1")]
    seq: u64,
    #[prost(bytes = "vec", tag = "2")]
    payload: Vec<u8>,
}

/// 64-frame sliding replay window (RFC 6479 style).
#[derive(Default)]
struct ReplayWindow {
    max: u64,
    bits: u64,
}

impl ReplayWindow {
    fn accept(&mut self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        if seq > self.max {
            let shift = seq - self.max;
            self.bits = if shift >= 64 { 1 } else { (self.bits << shift) | 1 };
            self.max = seq;
            true
        } else {
            let delta = self.max - seq;
            if delta >= 64 {
                return false;
            }
            let mask = 1u64 << delta;
            if self.bits & mask != 0 {
                return false;
            }
            self.bits |= mask;
            true
        }
    }
}

struct PeerSession {
    eph: [u8; 32],
    tx_key: [u8; 32],
    rx_key: [u8; 32],
    tx_seq: u64,
    rx_win: ReplayWindow,
    retired_ephs: Vec<[u8; 32]>,
}

struct BeaconTrack {
    eph: [u8; 32],
    win: ReplayWindow,
    retired_ephs: Vec<[u8; 32]>,
}

/// A member's picture; `png` is empty from a member without one.
#[derive(Clone, PartialEq, Message)]
struct Avatar {
    #[prost(bytes = "vec", tag = "1")]
    png: Vec<u8>,
}

pub struct Cfg {
    /// The party server's base (ws or wss, with or without the trailing `/ws`).
    pub server: String,
    /// 64 hex.
    pub invite: String,
    pub secret: [u8; 32],
    pub name: String,
    /// The uri others see (`bytes://avatar/..` or a Google picture).
    pub avatar: String,
    pub png: Option<Vec<u8>>,
    pub host: bool,
    pub times: Times,
    /// Hosting goes on from what another device of ours kept.
    pub kept: Option<Kept>,
    /// Where a host leaves its room for the next device.
    pub keep: Arc<Mutex<Kept>>,
}

/// A hosted room as it can move to another of the host's devices.
#[derive(Clone, Default)]
pub struct Kept {
    /// `Engine::pack`.
    pub engine: Vec<u8>,
    /// The others' ephemeral public keys, by id: with them the next device can address everyone at once.
    pub peers: Vec<(String, String)>,
    /// What to add to the times in it to get ours.
    pub shift: i64,
    /// Taken: the worker must not act for this room any more.
    pub gone: bool,
}

enum Exit {
    Lost(String),
    Failed(String),
    Done,
}

impl From<String> for Exit {
    fn from(e: String) -> Exit {
        Exit::Lost(e)
    }
}

type R = Result<(), Exit>;

enum Got {
    Beacon(String),
    Hello,
    /// A member still seals to the device that hosted before this one.
    Stale(String),
    Msg(String, Vec<u8>),
}

fn env(kind: &str, payload: Vec<u8>) -> Vec<u8> {
    pb::Envelope { r#type: kind.into(), payload, compressed: false }.encode_to_vec()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn capabilities() -> Vec<u8> {
    let features = ["start_gate", "modes", "reactions", "member_status", "batch"].map(String::from).into();
    env("client_capabilities", pb::Capabilities { supports_protobuf: true, supports_compression: true, client_version: env!("CARGO_PKG_VERSION").into(), features }.encode_to_vec())
}

/// A token bucket, so our own frames wait here rather than being dropped by the relay.
struct Pacer {
    left: f32,
    at: Instant,
}

impl Pacer {
    fn take(&mut self, reserve: f32, now: Instant) -> bool {
        self.left = (self.left + now.saturating_duration_since(self.at).as_secs_f32() * REFILL).min(BURST);
        self.at = now;
        let ok = self.left >= 1. + reserve;
        if ok {
            self.left -= 1.;
        }
        ok
    }
}

struct Net {
    ws: Option<Sock>,
    times: Times,
    /// When the relay was last heard from, and last pinged.
    last_in: Instant,
    pinged: Instant,
    pacer: Pacer,
    /// Sealed bodies on their way out, by member, oldest first.
    outbox: Vec<(String, Vec<u8>)>,
    /// Members whose version reads `Frame::parts`.
    batch: HashSet<String>,
    key: [u8; 32],
    sk: StaticSecret,
    public: [u8; 32],
    eph_sk: StaticSecret,
    eph_public: [u8; 32],
    beacon_seq: u64,
    peers: HashMap<String, PeerSession>,
    beacons: HashMap<String, BeaconTrack>,
}

impl Net {
    fn dir_key(&self, peer_static: &[u8; 32], peer_eph: &[u8; 32], sending: bool) -> Option<[u8; 32]> {
        let ss_static = self.sk.diffie_hellman(&PublicKey::from(*peer_static));
        let ss_eph = self.eph_sk.diffie_hellman(&PublicKey::from(*peer_eph));
        // A low-order key would make the shared secret guessable.
        if !ss_static.was_contributory() || !ss_eph.was_contributory() {
            return None;
        }
        let mut mat = Vec::with_capacity(32 * 6);
        mat.extend_from_slice(ss_static.as_bytes());
        mat.extend_from_slice(ss_eph.as_bytes());
        if sending {
            mat.extend_from_slice(&self.public);
            mat.extend_from_slice(peer_static);
            mat.extend_from_slice(&self.eph_public);
            mat.extend_from_slice(peer_eph);
        } else {
            mat.extend_from_slice(peer_static);
            mat.extend_from_slice(&self.public);
            mat.extend_from_slice(peer_eph);
            mat.extend_from_slice(&self.eph_public);
        }
        Some(derive("serafin-party-session-v2", &mat))
    }

    fn learn_eph(&mut self, peer: &str, peer_static: [u8; 32], peer_eph: [u8; 32]) {
        if self.peers.contains_key(peer) {
            return;
        }
        if let (Some(tx_key), Some(rx_key)) = (self.dir_key(&peer_static, &peer_eph, true), self.dir_key(&peer_static, &peer_eph, false)) {
            self.peers.insert(
                peer.into(),
                PeerSession { eph: peer_eph, tx_key, rx_key, tx_seq: 0, rx_win: ReplayWindow::default(), retired_ephs: Vec::new() },
            );
        }
    }

    fn accept_beacon(&mut self, from: &str, peer_static: [u8; 32], peer_eph: [u8; 32], seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        let ok = match self.beacons.get_mut(from) {
            Some(b) if b.eph == peer_eph => b.win.accept(seq),
            Some(b) => {
                if b.retired_ephs.contains(&peer_eph) {
                    false
                } else {
                    if b.retired_ephs.len() >= 32 {
                        b.retired_ephs.remove(0);
                    }
                    b.retired_ephs.push(b.eph);
                    b.eph = peer_eph;
                    b.win = ReplayWindow::default();
                    b.win.accept(seq)
                }
            }
            None => {
                let mut win = ReplayWindow::default();
                let accepted = win.accept(seq);
                self.beacons.insert(from.into(), BeaconTrack { eph: peer_eph, win, retired_ephs: Vec::new() });
                accepted
            }
        };
        if ok {
            self.learn_eph(from, peer_static, peer_eph);
        }
        ok
    }

    fn frame(&mut self, to: Vec<u8>, body: Vec<u8>, seq: u64, parts: Vec<Part>) -> Result<(), String> {
        let f = Frame { from: self.public.to_vec(), to, body, eph: self.eph_public.to_vec(), seq, parts }.encode_to_vec();
        let sealed = seal(&self.key, &f);
        self.ws.as_mut().ok_or("not connected")?.send(Ws::Binary(sealed.into())).map_err(|e| e.to_string())
    }

    fn send_beacon(&mut self) -> Result<(), String> {
        self.beacon_seq = self.beacon_seq.checked_add(1).ok_or("beacon sequence overflow")?;
        let seq = self.beacon_seq;
        self.frame(vec![], vec![], seq, vec![])
    }

    /// `plain` to one member, under the forward-secret directional key only the two of them have. It leaves with the next `flush`.
    fn tell(&mut self, to: &str, plain: &[u8]) -> Result<(), String> {
        let Some(p) = self.peers.get_mut(to) else { return Ok(()) };
        p.tx_seq = p.tx_seq.checked_add(1).ok_or("sequence overflow")?;
        let inner = SealedBody { seq: p.tx_seq, payload: plain.to_vec() }.encode_to_vec();
        let sealed = seal(&p.tx_key, &inner);
        self.outbox.push((to.into(), sealed));
        Ok(())
    }

    /// Sends what is queued, as far as the relay's limit allows. Members who can share a frame do; what has to wait shares
    /// the next one.
    fn flush(&mut self) -> Result<(), String> {
        while !self.outbox.is_empty() && self.pacer.take(RESERVE, Instant::now()) {
            let (mut parts, mut rest, mut size) = (vec![], vec![], 0);
            for (to, body) in std::mem::take(&mut self.outbox) {
                // Once one body does not fit, the later ones wait too: each member's frames stay in order.
                if self.batch.contains(&to) && (parts.is_empty() || size + body.len() <= MAX_BATCH) {
                    size += body.len();
                    parts.push(Part { to: unhex(&to).unwrap_or_default(), body });
                } else {
                    size = if self.batch.contains(&to) { MAX_BATCH } else { size };
                    rest.push((to, body));
                }
            }
            if parts.is_empty() {
                let (to, body) = rest.remove(0);
                parts.push(Part { to: unhex(&to).unwrap_or_default(), body });
            }
            self.outbox = rest;
            if parts.len() == 1 {
                let p = parts.remove(0);
                self.frame(p.to, p.body, 0, vec![])?;
            } else {
                self.frame(BATCH.to_vec(), vec![], 0, parts)?;
            }
        }
        Ok(())
    }

    /// Flushes the last words before the connection closes.
    fn drain(&mut self) {
        let end = Instant::now() + Duration::from_secs(5);
        while self.flush().is_ok() && !self.outbox.is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Notes whether `peer` reads `Frame::parts`, from its capabilities (or the host's answer to ours, which has the same shape).
    fn learn_batch(&mut self, peer: &str, caps: &[u8]) {
        if pb::Capabilities::decode(caps).is_ok_and(|c| c.features.iter().any(|f| f == "batch")) {
            self.batch.insert(peer.into());
        } else {
            self.batch.remove(peer);
        }
    }

    fn keep_alive(&mut self) -> Result<(), String> {
        if self.pinged.elapsed() >= self.times.ping {
            self.pinged = Instant::now();
            self.ws.as_mut().ok_or("not connected")?.send(Ws::Ping(Default::default())).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn open_msg(&mut self, from: &str, peer_static: [u8; 32], peer_eph: [u8; 32], body: &[u8]) -> Option<Vec<u8>> {
        if let Some(p) = self.peers.get_mut(from) {
            if p.eph == peer_eph {
                let raw = open_bounded(&p.rx_key, body, MAX_PARTY_PLAIN)?;
                let sb = SealedBody::decode(&raw[..]).ok()?;
                return p.rx_win.accept(sb.seq).then_some(sb.payload);
            }
            if p.retired_ephs.contains(&peer_eph) {
                return None;
            }
        }
        // New peer or rotated ephemeral key: authenticate via hybrid DH before mutating session state.
        let tx_key = self.dir_key(&peer_static, &peer_eph, true)?;
        let rx_key = self.dir_key(&peer_static, &peer_eph, false)?;
        let raw = open_bounded(&rx_key, body, MAX_PARTY_PLAIN)?;
        let sb = SealedBody::decode(&raw[..]).ok()?;
        let mut rx_win = ReplayWindow::default();
        if !rx_win.accept(sb.seq) {
            return None;
        }
        let mut retired_ephs = match self.peers.remove(from) {
            Some(mut old) => {
                if old.retired_ephs.len() >= 32 {
                    old.retired_ephs.remove(0);
                }
                old.retired_ephs.push(old.eph);
                old.retired_ephs
            }
            None => Vec::new(),
        };
        if retired_ephs.len() > 32 {
            retired_ephs.drain(..retired_ephs.len() - 32);
        }
        self.peers.insert(from.into(), PeerSession { eph: peer_eph, tx_key, rx_key, tx_seq: 0, rx_win, retired_ephs });
        Some(sb.payload)
    }

    fn read(&mut self) -> Result<Vec<Got>, String> {
        let Some(ws) = self.ws.as_mut() else { return Err("not connected".into()) };
        let got = ws.read();
        if got.is_ok() {
            self.last_in = Instant::now();
        }
        match got {
            Ok(Ws::Binary(b)) => {
                let Some(f) = open_bounded(&self.key, &b, MAX_PARTY_PLAIN)
                    .and_then(|p| Frame::decode(&p[..]).ok())
                    .filter(|f| f.from.len() == 32 && f.eph.len() == 32 && f.from != self.public)
                else {
                    return Ok(vec![]);
                };
                let Ok(peer_static): Result<[u8; 32], _> = f.from.as_slice().try_into() else { return Ok(vec![]) };
                let Ok(peer_eph): Result<[u8; 32], _> = f.eph.as_slice().try_into() else { return Ok(vec![]) };
                let from = hex(&f.from);
                if f.to.is_empty() {
                    return Ok(if f.body.is_empty() {
                        self.accept_beacon(&from, peer_static, peer_eph, f.seq).then_some(Got::Beacon(from)).into_iter().collect()
                    } else {
                        vec![Got::Hello]
                    });
                }
                let parts = if f.to == BATCH { f.parts } else { vec![Part { to: f.to, body: f.body }] };
                let mine = parts.into_iter().filter(|p| p.to == self.public).collect::<Vec<_>>();
                Ok(mine
                    .into_iter()
                    .filter_map(|p| match self.open_msg(&from, peer_static, peer_eph, &p.body) {
                        Some(m) => Some(Got::Msg(from.clone(), m)),
                        None => self.peers.get(&from).is_some_and(|s| s.eph == peer_eph && s.rx_win.max == 0).then(|| Got::Stale(from.clone())),
                    })
                    .collect())
            }
            Ok(Ws::Close(_)) => Err("the relay closed the connection".into()),
            Ok(_) => Ok(vec![]),
            // Only once there is nothing left to read, so a thread that was itself held up doesn't blame the relay.
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if self.last_in.elapsed() > self.times.quiet {
                    return Err("the relay went quiet".into());
                }
                Ok(vec![])
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The room, while this app is its host.
struct Hosting {
    engine: Engine,
    /// Members (and applicants) by when a frame last came from them.
    heard: HashMap<String, Instant>,
    avatars: HashMap<String, Vec<u8>>,
    beacon: Option<Instant>,
    tick: Instant,
}

impl Hosting {
    fn new(engine: Engine) -> Hosting {
        Hosting { engine, heard: HashMap::new(), avatars: HashMap::new(), beacon: None, tick: Instant::now() }
    }
}

/// A guest's view of the room.
struct Guest {
    host: Option<String>,
    /// Heard the host, so frames can go.
    ready: bool,
    /// The host the capabilities (and a reconnect) were last sent to; frames for a new host wait until then.
    announced: Option<String>,
    /// The connection or the beacon lapsed: say hello again at the next beacon.
    gap: bool,
    last_beacon: Instant,
    started: Instant,
    hello: Option<Instant>,
}

struct W {
    ctx: Context,
    inbox: Sender<In>,
    clock: Arc<Mutex<Clock>>,
    report: Arc<Mutex<Report>>,
    net: Net,
    me: String,
    name: String,
    avatar: String,
    png: Vec<u8>,
    host: Option<Hosting>,
    guest: Guest,
    seq: u64,
    next_ping: Instant,
    /// Quick pings still to go, to settle a new clock.
    quick: u32,
    /// Frames from party.rs while a guest is still waiting for the host's beacon.
    held: Vec<Vec<u8>>,
    keep: Arc<Mutex<Kept>>,
    /// Members told that the host's device changed, by when.
    told: HashMap<String, Instant>,
}

pub fn run(ctx: Context, cfg: Cfg, out: Receiver<Vec<u8>>, inbox: Sender<In>, clock: Arc<Mutex<Clock>>, report: Arc<Mutex<Report>>) {
    let secret = crate::party::decode_invite(&cfg.invite).unwrap_or_default();
    let sk = StaticSecret::from(cfg.secret);
    let public = PublicKey::from(&sk).to_bytes();
    let eph_sk = StaticSecret::from(random::<32>());
    let eph_public = PublicKey::from(&eph_sk).to_bytes();
    let base = cfg.server.strip_suffix("/ws").unwrap_or(&cfg.server);
    let url = format!("{base}/relay?room={}", hex(&derive("serafin-party-room", &secret)));
    let me = hex(&public);
    let times = cfg.times;
    let net = Net {
        ws: None,
        times: times.clone(),
        last_in: Instant::now(),
        pinged: Instant::now(),
        pacer: Pacer { left: BURST, at: Instant::now() },
        outbox: vec![],
        batch: HashSet::new(),
        key: derive("serafin-party-key", &secret),
        sk,
        public,
        eph_sk,
        eph_public,
        beacon_seq: 0,
        peers: HashMap::new(),
        beacons: HashMap::new(),
    };
    let guest = Guest { host: None, ready: false, announced: None, gap: false, last_beacon: Instant::now(), started: Instant::now(), hello: None };
    let mut w = W { ctx, inbox, clock, report, net, me, name: cfg.name, avatar: cfg.avatar, png: cfg.png.unwrap_or_default(), host: None, guest, seq: 0, next_ping: Instant::now(), quick: 3, held: vec![], keep: cfg.keep, told: HashMap::new() };
    if let Some(k) = cfg.kept.filter(|_| cfg.host) {
        w.go_on(k);
    } else if cfg.host {
        let (engine, o) = Engine::new(&w.me, &w.name, &w.avatar, now_ms());
        w.host = Some(Hosting::new(engine));
        let _ = w.route(o);
        let _ = w.mine(capabilities());
    }
    let mut attempt = 0u32;
    let mut connected_before = false;
    let mut offline = Instant::now();
    loop {
        match dial(&url) {
            Ok(ws) => {
                attempt = 0;
                match ws.get_ref() {
                    MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(Duration::from_millis(50))),
                    MaybeTlsStream::Rustls(s) => s.get_ref().set_read_timeout(Some(Duration::from_millis(50))),
                    _ => Ok(()),
                }
                .ok();
                w.net.ws = Some(ws);
                w.guest.gap |= connected_before;
                connected_before = true;
                // While we were away nobody could be heard, so everyone's silence is counted from now.
                let now = Instant::now();
                (w.net.last_in, w.net.pinged) = (now, now);
                (w.guest.last_beacon, w.guest.started, w.guest.hello) = (now, now, None);
                if let Some(h) = &mut w.host {
                    h.beacon = None;
                    h.heard.values_mut().for_each(|t| *t = now);
                }
                match w.session(&out) {
                    Exit::Done => {
                        w.net.drain();
                        if let Some(ws) = w.net.ws.as_mut() {
                            let _ = ws.close(None);
                            let _ = ws.flush();
                        }
                        return;
                    }
                    Exit::Failed(e) => {
                        let _ = w.inbox.send(In::Failed(e));
                        w.ctx.request_repaint();
                        return;
                    }
                    Exit::Lost(e) => eprintln!("party: connection lost: {e}"),
                }
                offline = Instant::now();
            }
            Err(e) => {
                attempt += 1;
                if offline.elapsed() > times.give_up {
                    let _ = w.inbox.send(In::Failed(format!("can't reach the party server: {e}")));
                    w.ctx.request_repaint();
                    return;
                }
            }
        }
        w.net.ws = None;
        let _ = w.inbox.send(In::Lost);
        w.ctx.request_repaint();
        // Short, so a phone leaving a tunnel is back within seconds.
        std::thread::sleep(times.retry * (1 << attempt.min(2)));
    }
}

impl W {
    fn session(&mut self, out: &Receiver<Vec<u8>>) -> Exit {
        match self.session_inner(out) {
            Err(e) => e,
            Ok(()) => Exit::Done,
        }
    }

    /// Hosts on from where another device of ours left off.
    fn go_on(&mut self, k: Kept) {
        let Some(engine) = Engine::unpack(&self.me, &k.engine, k.shift, now_ms()) else {
            let _ = self.inbox.send(In::Failed("Couldn’t move the party".into()));
            return;
        };
        let live = engine.connected();
        let mut h = Hosting::new(engine);
        // Whoever stays silent from here on is gone.
        h.heard = live.iter().filter(|i| **i != self.me).map(|i| (i.clone(), Instant::now())).collect();
        self.host = Some(h);
        for (id, eph) in k.peers {
            let key = |s: &str| unhex(s).and_then(|b| <[u8; 32]>::try_from(b).ok());
            if let (Some(st), Some(eph)) = (key(&id), key(&eph)) {
                self.net.learn_eph(&id, st, eph);
                let _ = self.new_device(&id);
            }
        }
        let _ = self.mine(env("reconnect", pb::Id::default().encode_to_vec()));
    }

    /// Tells a member that the host is this device now: they take our key and clock, and ask where the room is.
    fn new_device(&mut self, id: &str) -> R {
        if self.told.get(id).is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return Ok(());
        }
        self.told.insert(id.into(), Instant::now());
        let us = pb::User { user_id: self.me.clone(), username: self.name.clone(), avatar_url: String::new() };
        Ok(self.net.tell(id, &env("host_changed", us.encode_to_vec()))?)
    }

    /// Whether frames can go: we run the room, or its host has heard who we are.
    fn linked(&self) -> bool {
        self.host.is_some() || (self.guest.ready && self.guest.announced.is_some())
    }

    /// The room's clock is another machine's now (or we were away): nothing from the old one may colour it.
    fn new_clock(&mut self) {
        *self.clock.lock().unwrap() = Clock::default();
        (self.quick, self.next_ping) = (3, Instant::now());
    }

    fn session_inner(&mut self, out: &Receiver<Vec<u8>>) -> R {
        loop {
            if self.linked() {
                for f in std::mem::take(&mut self.held) {
                    self.mine(f)?;
                }
            }
            loop {
                match out.try_recv() {
                    Ok(f) if self.linked() => self.mine(f)?,
                    Ok(f) => self.held.push(f),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Err(Exit::Done),
                }
            }
            self.timers()?;
            self.net.flush()?;
            for g in self.net.read()? {
                if self.keep.lock().unwrap().gone {
                    return Err(Exit::Done);
                }
                self.got(g)?;
            }
        }
    }

    /// A frame from this app's own party.rs.
    fn mine(&mut self, frame: Vec<u8>) -> R {
        if pb::Envelope::decode(&frame[..]).is_ok_and(|e| e.r#type == "profile") {
            self.new_picture()?;
        }
        if let Some(h) = &mut self.host {
            let o = h.engine.handle(&self.me, &frame, now_ms());
            self.route(o)?;
            return self.after();
        }
        match self.guest.host.clone().filter(|_| self.linked()) {
            Some(host) => Ok(self.net.tell(&host, &frame)?),
            None => Ok(()),
        }
    }

    /// Ships a changed profile picture, ahead of the roster update that names it.
    fn new_picture(&mut self) -> R {
        let png = crate::profile::shared().1.unwrap_or_default();
        if png == self.png {
            return Ok(());
        }
        let msg = env("avatar", Avatar { png: png.clone() }.encode_to_vec());
        let to = match &self.host {
            Some(h) => h.engine.connected(),
            None => self.guest.host.clone().into_iter().collect(),
        };
        for id in to.iter().filter(|i| **i != self.me) {
            self.net.tell(id, &msg)?;
        }
        // Only once it is out: a dropped connection sends it again.
        self.png = png;
        Ok(())
    }

    /// Sends the engine's output: to this app's party.rs, or sealed to the member.
    fn route(&mut self, o: Out) -> R {
        if let Some(h) = self.host.as_ref().filter(|_| !o.is_empty()) {
            let mut k = self.keep.lock().unwrap();
            if !k.gone {
                (k.engine, k.peers) = (h.engine.pack(), self.net.peers.iter().map(|(id, p)| (id.clone(), hex(&p.eph))).collect());
            }
        }
        for (to, frame) in o {
            let Some(h) = &self.host else { return Ok(()) };
            let ids = match to {
                To::One(id) => vec![id],
                To::All => h.engine.connected(),
                To::AllBut(x) => h.engine.connected().into_iter().filter(|i| *i != x).collect(),
            };
            for id in ids {
                if id == self.me {
                    self.deliver(&frame);
                } else {
                    self.net.tell(&id, &frame)?;
                }
            }
        }
        Ok(())
    }

    /// To party.rs; a pong only sets the clock.
    fn deliver(&self, frame: &[u8]) {
        let Ok(e) = pb::Envelope::decode(frame) else { return };
        if e.r#type == "pong" {
            if let Ok(p) = pb::Pong::decode(&e.payload[..]) {
                self.clock.lock().unwrap().pong(&p);
            }
            return;
        }
        let _ = self.inbox.send(In::Msg(e.r#type, e.payload));
        self.ctx.request_repaint();
    }

    /// Ends the thread when the room is over; hands the room to a new host when the engine says so.
    fn after(&mut self) -> R {
        let Some(h) = &self.host else { return Ok(()) };
        if h.engine.ended() {
            return Err(Exit::Done);
        }
        let new = h.engine.host_id().to_string();
        if new != self.me {
            let state = h.engine.state();
            self.host = None;
            self.keep.lock().unwrap().engine.clear();
            self.guest = Guest { host: Some(new.clone()), ready: true, announced: None, gap: false, last_beacon: Instant::now(), started: Instant::now(), hello: None };
            self.new_clock();
            self.net.tell(&new, &env("handoff", state.encode_to_vec()))?;
        }
        Ok(())
    }

    fn timers(&mut self) -> R {
        let now = Instant::now();
        self.net.keep_alive()?;
        if let Some(h) = &mut self.host {
            if h.beacon.is_none_or(|t| now - t >= BEACON_EVERY) && self.net.pacer.take(0., now) {
                let first = h.beacon.replace(now).is_none();
                self.net.send_beacon()?;
                // After whatever was queued while away, so party.rs has heard its own changes by then.
                if first {
                    let _ = self.inbox.send(In::Back);
                    self.ctx.request_repaint();
                }
            }
            if now - h.tick >= TICK_EVERY {
                h.tick = now;
                let mut o = h.engine.tick(now_ms());
                let silent: Vec<String> = h.heard.iter().filter(|(_, t)| now - **t > SILENT).map(|(i, _)| i.clone()).collect();
                for id in silent {
                    h.heard.remove(&id);
                    o.extend(h.engine.disconnected(&id, now_ms()));
                }
                self.route(o)?;
                self.after()?;
            }
        } else {
            let g = &mut self.guest;
            if (!g.ready || g.gap || g.announced.is_none()) && g.hello.is_none_or(|t| now - t >= Duration::from_secs(1)) && self.net.pacer.take(0., now) {
                g.hello = Some(now);
                self.net.frame(vec![], vec![1], 0, vec![])?;
            }
            if !g.ready {
                if g.started.elapsed() > FIRST_BEACON {
                    return Err(Exit::Failed("can't reach the party".into()));
                }
                return Ok(());
            }
            let silence = g.last_beacon.elapsed();
            if silence > self.net.times.host_gone {
                // ponytail: no failover when the host's app dies; the party ends. A deputy (first connected member after
                // the host in the last RoomState, `Engine::from_state`) could take over, with guests following its beacon.
                return Err(Exit::Failed("Lost contact with the host".into()));
            }
            if silence > SILENT && !g.gap {
                g.gap = true;
                let _ = self.inbox.send(In::Lost);
                self.ctx.request_repaint();
            }
        }
        if self.linked() && now >= self.next_ping {
            self.ping()?;
        }
        Ok(())
    }

    /// Our playhead goes with each ping, so the host can tell the room when we drift; three quick ones settle the clock.
    fn ping(&mut self) -> R {
        self.seq += 1;
        let r = self.report.lock().unwrap().clone();
        let at = self.clock.lock().unwrap().now().unwrap_or(0);
        let ping = pb::Ping { client_time: crate::party::mono_ms(), sequence: self.seq, has_position: !r.track.is_empty() && at > 0, track_id: r.track, position: r.pos_ms, position_captured_at_server_time: at };
        self.quick = self.quick.saturating_sub(1);
        self.next_ping = Instant::now() + if self.quick > 0 { Duration::from_millis(250) } else { PING_EVERY };
        self.mine(env("ping", ping.encode_to_vec()))
    }

    fn got(&mut self, g: Got) -> R {
        match g {
            Got::Hello => {
                if let Some(h) = &mut self.host {
                    h.beacon = None;
                }
                Ok(())
            }
            Got::Stale(from) if self.host.is_some() => self.new_device(&from),
            Got::Stale(_) => Ok(()),
            Got::Beacon(from) if self.host.is_none() => self.beacon(from),
            Got::Beacon(_) => Ok(()),
            Got::Msg(from, plain) if self.host.is_some() => self.host_in(&from, &plain),
            Got::Msg(from, plain) => self.guest_in(&from, &plain),
        }
    }

    fn beacon(&mut self, from: String) -> R {
        let g = &mut self.guest;
        // The first beacon names the host; after that only a host change (told by the host itself) moves it.
        if g.host.is_none() {
            g.host = Some(from.clone());
        }
        if g.host.as_ref() != Some(&from) {
            return Ok(());
        }
        g.last_beacon = Instant::now();
        let first = !g.ready;
        if first || g.gap || g.announced.as_ref() != Some(&from) {
            (g.ready, g.gap, g.announced) = (true, false, Some(from.clone()));
            self.new_clock();
            self.net.tell(&from, &capabilities())?;
            self.net.tell(&from, &env("avatar", Avatar { png: self.png.clone() }.encode_to_vec()))?;
            if !first {
                self.net.tell(&from, &env("reconnect", pb::Id::default().encode_to_vec()))?;
            }
        }
        Ok(())
    }

    fn guest_in(&mut self, from: &str, plain: &[u8]) -> R {
        if self.guest.host.as_deref() != Some(from) {
            return Ok(());
        }
        let Ok(e) = pb::Envelope::decode(plain) else { return Ok(()) };
        match e.r#type.as_str() {
            "avatar" => {
                if let Ok(a) = Avatar::decode(&e.payload[..]) {
                    if valid_avatar_png(&a.png) {
                        crate::profile::remember(a.png);
                        self.ctx.request_repaint();
                    }
                }
            }
            "handoff" => {
                let Ok(mut st) = pb::RoomState::decode(&e.payload[..]) else { return Ok(()) };
                if st.host_id != self.me {
                    return Ok(());
                }
                // The position is timed by the old host's clock, and from here on by ours.
                if let Some(now) = self.clock.lock().unwrap().now().filter(|_| st.is_playing) {
                    st.position += (now - st.last_update).max(0);
                    st.last_update = now_ms();
                }
                let (engine, o) = Engine::from_state(&self.me, st, now_ms());
                self.host = Some(Hosting::new(engine));
                self.new_clock();
                self.route(o)?;
                self.mine(capabilities())?;
            }
            kind => {
                if kind == "host_changed" {
                    if let Ok(u) = pb::User::decode(&e.payload[..]) {
                        if !u.user_id.is_empty() {
                            self.guest.announced = None;
                        }
                        // A host change to us arrives with the handoff, from the host that is leaving.
                        if !u.user_id.is_empty() && u.user_id != self.me {
                            self.guest.host = Some(u.user_id);
                            self.new_clock();
                        }
                    }
                }
                if kind == "server_capabilities" {
                    self.net.learn_batch(from, &e.payload);
                }
                self.deliver(plain);
                if matches!(kind, "join_approved" | "reconnected") {
                    let png = self.png.clone();
                    self.net.tell(from, &env("avatar", Avatar { png }.encode_to_vec()))?;
                }
            }
        }
        Ok(())
    }

    fn host_in(&mut self, from: &str, plain: &[u8]) -> R {
        let Some(h) = &mut self.host else { return Ok(()) };
        // Someone marked silent who is still on the books comes back as a reconnect.
        let back = h.heard.insert(from.into(), Instant::now()).is_none() && h.engine.state().users.iter().any(|u| u.user_id == from) && !h.engine.connected().iter().any(|i| i == from);
        if back {
            let o = h.engine.handle(from, &env("reconnect", pb::Id::default().encode_to_vec()), now_ms());
            self.route(o)?;
        }
        let Some(h) = &mut self.host else { return Ok(()) };
        let Ok(e) = pb::Envelope::decode(plain) else { return Ok(()) };
        if e.r#type == "avatar" {
            return self.avatar_in(from, Avatar::decode(&e.payload[..]).map(|a| a.png).unwrap_or_default());
        }
        if e.r#type == "client_capabilities" {
            self.net.learn_batch(from, &e.payload);
        }
        let o = h.engine.handle(from, plain, now_ms());
        self.route(o)?;
        self.after()
    }

    /// A member's picture: kept (so the host can see an applicant's). Once they are in, it goes to everyone else and they get everyone else's.
    fn avatar_in(&mut self, from: &str, png: Vec<u8>) -> R {
        let Some(h) = &mut self.host else { return Ok(()) };
        let live = h.engine.connected();
        let member = live.iter().any(|i| i == from);
        if valid_avatar_png(&png) {
            crate::profile::remember(png.clone());
            if h.avatars.len() >= 32 {
                h.avatars.retain(|id, _| live.contains(id));
            }
            if member || h.avatars.len() < 32 {
                h.avatars.insert(from.into(), png.clone());
            }
            if member {
                let msg = env("avatar", Avatar { png }.encode_to_vec());
                for id in live.iter().filter(|i| *i != from && **i != self.me) {
                    self.net.tell(id, &msg)?;
                }
            }
        }
        if member {
            let mut all: Vec<&Vec<u8>> = h.avatars.iter().filter(|(id, _)| *id != from && live.contains(id)).map(|(_, p)| p).collect();
            all.extend(Some(&self.png).filter(|p| !p.is_empty()));
            for p in all {
                self.net.tell(from, &env("avatar", Avatar { png: p.clone() }.encode_to_vec()))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::random;
    use std::net::TcpListener;

    /// A relay in a thread: forwards each binary frame to the other connections of its room, within the real one's limit.
    #[derive(Clone, Default)]
    struct Relay {
        url: String,
        /// (connection, sender) by room.
        peers: Arc<Mutex<Vec<(String, usize, Sender<Vec<u8>>)>>>,
        /// Connections whose socket stays open with nobody behind it any more.
        dead: Arc<Mutex<HashSet<usize>>>,
        /// Refuses new connections.
        down: Arc<Mutex<bool>>,
        /// Which connection each frame came from, and those over the limit.
        frames: Arc<Mutex<Vec<(usize, Instant)>>>,
        dropped: Arc<Mutex<usize>>,
    }

    impl Relay {
        fn sent_by(&self, n: usize) -> usize {
            self.frames.lock().unwrap().iter().filter(|f| f.0 == n).count()
        }
    }

    fn fake_relay() -> Relay {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Relay { url: format!("ws://{}/ws", l.local_addr().unwrap()), ..Default::default() };
        let r = relay.clone();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().flatten().enumerate() {
                if *r.down.lock().unwrap() {
                    continue;
                }
                let r = r.clone();
                std::thread::spawn(move || {
                    let mut room = String::new();
                    let Ok(mut ws) = tungstenite::accept_hdr(s.try_clone().unwrap(), |req: &tungstenite::handshake::server::Request, r| {
                        room = req.uri().query().unwrap_or_default().to_string();
                        Ok(r)
                    }) else { return };
                    let (tx, rx) = std::sync::mpsc::channel();
                    r.peers.lock().unwrap().push((room.clone(), n, tx));
                    s.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
                    let (mut window, mut count) = (Instant::now(), 0);
                    loop {
                        if r.dead.lock().unwrap().contains(&n) {
                            std::thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        while let Ok(b) = rx.try_recv() {
                            if ws.send(Ws::Binary(b.into())).is_err() {
                                return;
                            }
                        }
                        match ws.read() {
                            Ok(Ws::Binary(b)) => {
                                if window.elapsed() >= Duration::from_secs(5) {
                                    (window, count) = (Instant::now(), 0);
                                }
                                count += 1;
                                if count > 60 {
                                    *r.dropped.lock().unwrap() += 1;
                                    continue;
                                }
                                r.frames.lock().unwrap().push((n, Instant::now()));
                                r.peers.lock().unwrap().iter().filter(|p| p.0 == room && p.1 != n).for_each(|p| drop(p.2.send(b.to_vec())))
                            }
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                            Err(_) => return,
                        }
                    }
                });
            }
        });
        relay
    }

    struct Conn {
        out: Sender<Vec<u8>>,
        inbox: Receiver<In>,
        clock: Arc<Mutex<Clock>>,
    }

    fn connect(server: &str, invite: &str, host: bool, name: &str) -> Conn {
        connect_with(server, invite, host, name, Times::default())
    }

    fn connect_with(server: &str, invite: &str, host: bool, name: &str, times: Times) -> Conn {
        let (out, out_rx) = std::sync::mpsc::channel();
        let (in_tx, inbox) = std::sync::mpsc::channel();
        let clock: Arc<Mutex<Clock>> = Default::default();
        let cfg = Cfg { server: server.into(), invite: invite.into(), secret: random::<32>(), name: name.into(), avatar: String::new(), png: None, host, times, kept: None, keep: Default::default() };
        let c = clock.clone();
        std::thread::spawn(move || run(Context::default(), cfg, out_rx, in_tx, c, Default::default()));
        Conn { out, inbox, clock }
    }

    fn until_back(host: &Conn) {
        while !matches!(host.inbox.recv_timeout(Duration::from_secs(10)).expect("the host never got (back) on the relay"), In::Back) {}
    }

    /// A host, who is the relay's first connection.
    fn open_room(relay: &Relay, invite: &str, times: Times) -> Conn {
        let host = connect_with(&relay.url, invite, true, "host", times);
        until_back(&host);
        host
    }

    /// A guest who has been let in, and their id.
    fn let_in(relay: &Relay, invite: &str, host: &Conn, name: &str, times: Times) -> (Conn, String) {
        let guest = connect_with(&relay.url, invite, false, name, times);
        send(&guest, "join_room", &pb::Join { username: name.into(), ..Default::default() });
        let id = pb::User::decode(&wait(host, "join_request")[..]).unwrap().user_id;
        send(host, "approve_join", &pb::Id { id: id.clone(), reason: String::new() });
        wait(&guest, "join_approved");
        (guest, id)
    }

    fn change(id: &str) -> pb::PlaybackAction {
        let song = pb::TrackInfo { id: id.into(), title: id.into(), artist: "a".into(), duration: 200_000, ..Default::default() };
        pb::PlaybackAction { action: "change_track".into(), track_info: Some(song), replace_queue: true, volume: 1., ..Default::default() }
    }

    /// Times under which a dead connection shows within a second.
    fn quick() -> Times {
        let ms = Duration::from_millis;
        Times { ping: ms(100), quiet: ms(600), retry: ms(50), ..Default::default() }
    }

    fn send(c: &Conn, kind: &str, m: &impl Message) {
        c.out.send(env(kind, m.encode_to_vec())).unwrap();
    }

    fn wait(c: &Conn, kind: &str) -> Vec<u8> {
        let end = Instant::now() + Duration::from_secs(15);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match c.inbox.recv_timeout(left) {
                Ok(In::Msg(k, b)) if k == kind => return b,
                Ok(In::Failed(e)) => panic!("{e}"),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        panic!("no {kind} within 15s");
    }

    #[test]
    fn a_guest_joins_plays_and_is_kicked_over_the_relay() {
        let server = fake_relay().url;
        let invite = hex(&random::<32>());
        let host = connect(&server, &invite, true, "host");
        let created = pb::Session::decode(&wait(&host, "room_created")[..]).unwrap();
        let guest = connect(&server, &invite, false, "guest");
        send(&guest, "join_room", &pb::Join { room_code: String::new(), username: "guest".into(), avatar_url: String::new() });
        assert_eq!(pb::JoinPending::decode(&wait(&guest, "join_pending")[..]).unwrap().host_name, "host");
        let req = pb::User::decode(&wait(&host, "join_request")[..]).unwrap();
        send(&host, "approve_join", &pb::Id { id: req.user_id.clone(), reason: String::new() });
        let state = pb::Session::decode(&wait(&guest, "join_approved")[..]).unwrap().state.unwrap();
        assert_eq!(state.host_id, created.user_id);

        let song = pb::TrackInfo { id: "one".into(), title: "one".into(), artist: "a".into(), duration: 200_000, ..Default::default() };
        let change = pb::PlaybackAction { action: "change_track".into(), track_info: Some(song), replace_queue: true, volume: 1., ..Default::default() };
        send(&guest, "playback_action", &change);
        let got = pb::PlaybackAction::decode(&wait(&host, "sync_playback")[..]).unwrap();
        assert_eq!((got.action.as_str(), got.origin_user_id.as_str()), ("change_track", req.user_id.as_str()));

        send(&host, "kick_user", &pb::Id { id: req.user_id, reason: String::new() });
        wait(&guest, "kicked");
        send(&host, "playback_action", &pb::PlaybackAction { action: "pause".into(), track_id: "one".into(), ..Default::default() });
        wait(&host, "sync_playback");
        let end = Instant::now() + Duration::from_millis(800);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Ok(In::Msg(k, _)) = guest.inbox.recv_timeout(left) {
                assert_ne!(k, "sync_playback", "a kicked guest still hears the room");
            }
        }
    }

    #[test]
    fn a_host_is_back_after_a_drop() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = connect(&format!("ws://{}/ws", l.local_addr().unwrap()), &hex(&random::<32>()), true, "host");
        let next = || host.inbox.recv_timeout(Duration::from_secs(15)).expect("nothing from the worker within 15s");
        drop(tungstenite::accept(l.accept().unwrap().0).unwrap());
        while !matches!(next(), In::Lost) {}
        send(&host, "profile", &pb::User { username: "New".into(), ..Default::default() });
        let _ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
        // Only the change made meanwhile, then back: no `reconnected` or playback that would move the host's player.
        let In::Msg(kind, b) = next() else { panic!("the profile change was lost") };
        assert_eq!((kind.as_str(), pb::User::decode(&b[..]).unwrap().username.as_str()), ("profile", "New"));
        assert!(matches!(next(), In::Back));
    }

    #[test]
    fn the_room_follows_a_host_handoff() {
        let server = fake_relay().url;
        let invite = hex(&random::<32>());
        let host = connect(&server, &invite, true, "host");
        wait(&host, "room_created");
        let guest = connect(&server, &invite, false, "guest");
        send(&guest, "join_room", &pb::Join { username: "guest".into(), ..Default::default() });
        let req = pb::User::decode(&wait(&host, "join_request")[..]).unwrap();
        send(&host, "approve_join", &pb::Id { id: req.user_id.clone(), reason: String::new() });
        wait(&guest, "join_approved");

        send(&host, "transfer_host", &pb::Id { id: req.user_id.clone(), reason: String::new() });
        assert_eq!(pb::User::decode(&wait(&guest, "host_changed")[..]).unwrap().user_id, req.user_id);
        // The old host rejoins the new one's room and hears it.
        wait(&host, "reconnected");
        let song = pb::TrackInfo { id: "one".into(), title: "one".into(), artist: "a".into(), duration: 200_000, ..Default::default() };
        send(&guest, "playback_action", &pb::PlaybackAction { action: "change_track".into(), track_info: Some(song), replace_queue: true, volume: 1., ..Default::default() });
        wait(&host, "sync_playback");
    }

    #[test]
    fn the_host_can_move_to_another_device() {
        let relay = fake_relay();
        let invite = crate::party::encode_invite(&random::<16>());
        let open = |secret: [u8; 32], kept: Option<Kept>| {
            let (out, out_rx) = std::sync::mpsc::channel();
            let (in_tx, inbox) = std::sync::mpsc::channel();
            let (clock, keep): (Arc<Mutex<Clock>>, Arc<Mutex<Kept>>) = Default::default();
            let cfg = Cfg { server: relay.url.clone(), invite: invite.clone(), secret, name: "host".into(), avatar: String::new(), png: None, host: true, times: Times::default(), kept, keep: keep.clone() };
            let c = clock.clone();
            std::thread::spawn(move || run(Context::default(), cfg, out_rx, in_tx, c, Default::default()));
            (Conn { out, inbox, clock }, keep)
        };
        let secret = random::<32>();
        let (pc, keep) = open(secret, None);
        until_back(&pc);
        let (guest, gid) = let_in(&relay, &invite, &pc, "guest", Times::default());
        send(&pc, "playback_action", &change("a"));
        wait(&guest, "sync_playback");
        // As `Party::show` does it: what is kept is taken, and the worker ends without a word.
        let kept = {
            let mut k = keep.lock().unwrap();
            k.gone = true;
            Kept { gone: false, ..k.clone() }
        };
        drop(pc);
        let (phone, _) = open(secret, Some(kept));
        let st = pb::Reconnected::decode(&wait(&phone, "reconnected")[..]).unwrap();
        assert!(st.is_host);
        assert_eq!(st.state.unwrap().current_track.unwrap().id, "a");
        // The guest is in the same room without asking to join again, and both directions work.
        let st = pb::Reconnected::decode(&wait(&guest, "reconnected")[..]).unwrap();
        assert_eq!((st.user_id, st.state.unwrap().users.len()), (gid, 2));
        send(&phone, "playback_action", &change("b"));
        let a = pb::PlaybackAction::decode(&wait(&guest, "sync_playback")[..]).unwrap();
        assert_eq!(a.track_id, "b");
        send(&guest, "playback_action", &change("c"));
        while pb::PlaybackAction::decode(&wait(&phone, "sync_playback")[..]).unwrap().track_id != "c" {}
    }

    #[test]
    fn a_dead_connection_is_dialled_again() {
        let relay = fake_relay();
        let invite = hex(&random::<32>());
        let host = open_room(&relay, &invite, quick());
        let (guest, _) = let_in(&relay, &invite, &host, "guest", quick());
        relay.dead.lock().unwrap().insert(1);
        wait(&guest, "reconnected");
        // The host's own connection too, and the room goes on over the new one.
        while host.inbox.try_recv().is_ok() {}
        relay.dead.lock().unwrap().insert(0);
        until_back(&host);
        send(&host, "playback_action", &change("one"));
        wait(&guest, "sync_playback");
    }

    #[test]
    fn a_host_who_says_nothing_keeps_the_connection_but_not_the_party() {
        let relay = fake_relay();
        let invite = hex(&random::<32>());
        let host = open_room(&relay, &invite, Times::default());
        let (guest, _) = let_in(&relay, &invite, &host, "guest", Times { host_gone: Duration::from_millis(3500), ..quick() });
        relay.dead.lock().unwrap().insert(0);
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match guest.inbox.recv_timeout(end - Instant::now()).expect("the guest never gave up") {
                In::Failed(e) => break assert_eq!(e, "Lost contact with the host"),
                In::Lost => panic!("the relay still answers, so the connection is fine"),
                In::Msg(k, _) => assert_ne!(k, "kicked", "nobody ended it"),
                In::Back => {}
            }
        }
    }

    #[test]
    fn a_long_time_offline_does_not_end_the_party() {
        let relay = fake_relay();
        let invite = hex(&random::<32>());
        let host = open_room(&relay, &invite, Times::default());
        // Away for longer than the host may be silent.
        let (guest, _) = let_in(&relay, &invite, &host, "guest", Times { host_gone: Duration::from_millis(3500), ..quick() });
        *relay.down.lock().unwrap() = true;
        relay.dead.lock().unwrap().insert(1);
        std::thread::sleep(Duration::from_secs(4));
        *relay.down.lock().unwrap() = false;
        wait(&guest, "reconnected");
    }

    #[test]
    fn a_full_room_stays_under_the_relays_limit() {
        let relay = fake_relay();
        let invite = hex(&random::<32>());
        let host = open_room(&relay, &invite, Times::default());
        let guests: Vec<Conn> = (1..8).map(|i| let_in(&relay, &invite, &host, &format!("g{i}"), Times::default()).0).collect();
        let before = relay.sent_by(0);
        // Skipping through ten songs, with everyone loading each of them.
        for n in 0..10 {
            let id = format!("s{n}");
            send(&host, "playback_action", &change(&id));
            for g in &guests {
                while pb::PlaybackAction::decode(&wait(g, "sync_playback")[..]).unwrap().track_id != id {}
                send(g, "buffer_ready", &pb::Id { id: id.clone(), reason: String::new() });
            }
            send(&host, "buffer_ready", &pb::Id { id: id.clone(), reason: String::new() });
            for g in &guests {
                while pb::Id::decode(&wait(g, "buffer_complete")[..]).unwrap().id != id {}
            }
        }
        let sent = relay.sent_by(0) - before;
        assert_eq!(*relay.dropped.lock().unwrap(), 0);
        assert!(sent < 130, "{sent} frames for ten songs");
    }

    fn net() -> (Net, std::net::TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let ws = tungstenite::WebSocket::from_raw_socket(MaybeTlsStream::Plain(s), tungstenite::protocol::Role::Client, None);
        let (sk, eph_sk) = (StaticSecret::from(random::<32>()), StaticSecret::from(random::<32>()));
        let (public, eph_public) = (PublicKey::from(&sk).to_bytes(), PublicKey::from(&eph_sk).to_bytes());
        let now = Instant::now();
        let net = Net { ws: Some(ws), times: Times::default(), last_in: now, pinged: now, pacer: Pacer { left: BURST, at: now }, outbox: vec![], batch: HashSet::new(), key: [1; 32], sk, public, eph_sk, eph_public, beacon_seq: 0, peers: HashMap::new(), beacons: HashMap::new() };
        (net, l.accept().unwrap().0)
    }

    #[test]
    fn members_share_a_frame_and_older_ones_get_their_own() {
        let (mut host, wire) = net();
        let mut wire = tungstenite::WebSocket::from_raw_socket(wire, tungstenite::protocol::Role::Server, None);
        let mut members: Vec<Net> = (0..3).map(|_| net().0).collect();
        let ids: Vec<String> = members.iter().map(|m| hex(&m.public)).collect();
        for (m, id) in members.iter().zip(&ids) {
            host.learn_eph(id, m.public, m.eph_public);
        }
        let caps = pb::Capabilities { features: vec!["batch".into()], ..Default::default() }.encode_to_vec();
        host.learn_batch(&ids[0], &caps);
        host.learn_batch(&ids[1], &caps);
        for word in ["one", "two"] {
            for id in &ids {
                host.tell(id, word.as_bytes()).unwrap();
            }
        }
        host.flush().unwrap();
        let mut next = || {
            let Ws::Binary(b) = wire.read().unwrap() else { panic!("not a frame") };
            Frame::decode(&open_bounded(&[1; 32], &b, MAX_PARTY_PLAIN).unwrap()[..]).unwrap()
        };
        let open = |m: usize, members: &mut [Net], body: &[u8]| String::from_utf8(members[m].open_msg(&hex(&host.public), host.public, host.eph_public, body).unwrap()).unwrap();
        let f = next();
        // An older version takes an empty `to` for a beacon or a hello, and its own key for a body.
        assert!(!f.to.is_empty() && f.to.len() != 32 && f.body.is_empty());
        let got: Vec<(usize, String)> = f.parts.iter().map(|p| (ids.iter().position(|i| *i == hex(&p.to)).unwrap(), p)).map(|(m, p)| (m, open(m, &mut members, &p.body))).collect();
        assert_eq!(got, [(0, "one".into()), (1, "one".into()), (0, "two".into()), (1, "two".into())]);
        for word in ["one", "two"] {
            let f = next();
            assert!(f.parts.is_empty() && f.to == members[2].public);
            assert_eq!(open(2, &mut members, &f.body), word);
        }
    }

    #[test]
    fn frames_past_the_limit_wait_and_beacons_still_go() {
        let (mut n, _wire) = net();
        let peer = net().0;
        let id = hex(&peer.public);
        n.learn_eph(&id, peer.public, peer.eph_public);
        for _ in 0..100 {
            n.tell(&id, b"x").unwrap();
        }
        n.flush().unwrap();
        let sent = 100 - n.outbox.len();
        assert!((30..45).contains(&sent), "{sent} at once");
        assert!(n.pacer.take(0., Instant::now()), "a beacon still goes");
        // Over any five seconds, the first ones included, it stays under the relay's 60.
        let (mut p, t) = (Pacer { left: BURST, at: Instant::now() }, Instant::now());
        let total = (0..=500).filter(|i| p.take(0., t + Duration::from_millis(i * 10))).count();
        assert!((50..60).contains(&total), "{total} in 5 s");
    }

    #[test]
    fn the_clock_starts_afresh_with_a_new_host() {
        let relay = fake_relay();
        let invite = hex(&random::<32>());
        let host = open_room(&relay, &invite, Times::default());
        let (next, id) = let_in(&relay, &invite, &host, "next", Times::default());
        let (guest, _) = let_in(&relay, &invite, &host, "guest", Times::default());
        send(&host, "playback_action", &change("one"));
        send(&host, "playback_action", &pb::PlaybackAction { action: "play".into(), position: 30_000, ..Default::default() });
        wait(&guest, "buffer_complete");
        std::thread::sleep(Duration::from_millis(800));
        // As if the old host's clock were an hour ahead of the others'.
        let off = |c: &Conn| (c.clock.lock().unwrap().now().unwrap_or(0) - now_ms()).abs();
        for c in [&host, &next, &guest] {
            let mut clock = c.clock.lock().unwrap();
            let sample = |at: i64| pb::Pong { client_time: crate::party::mono_ms(), server_receive_time: at, server_send_time: at };
            *clock = Clock::default();
            clock.pong(&sample(now_ms() + 3_600_000));
        }
        send(&host, "transfer_host", &pb::Id { id, reason: String::new() });
        for c in [&host, &guest] {
            let r = pb::Reconnected::decode(&wait(c, "reconnected")[..]).unwrap();
            assert!(!r.is_host);
        }
        std::thread::sleep(Duration::from_millis(800));
        for (who, c) in [("old host", &host), ("new host", &next), ("guest", &guest)] {
            assert!(off(c) < 1000, "{who} is {} ms off", off(c));
        }
    }

    #[test]
    fn a_song_keeps_its_place_across_a_handover_between_clocks() {
        let (n, _wire) = net();
        let me = hex(&n.public);
        let clock: Arc<Mutex<Clock>> = Default::default();
        // The old host's clock is an hour behind ours.
        let theirs = now_ms() - 3_600_000;
        clock.lock().unwrap().pong(&pb::Pong { client_time: crate::party::mono_ms(), server_receive_time: theirs, server_send_time: theirs });
        let guest = Guest { host: Some("old".into()), ready: true, announced: Some("old".into()), gap: false, last_beacon: Instant::now(), started: Instant::now(), hello: None };
        let mut w = W { ctx: Context::default(), inbox: std::sync::mpsc::channel().0, clock, report: Default::default(), net: n, me: me.clone(), name: String::new(), avatar: String::new(), png: vec![], host: None, guest, seq: 9, next_ping: Instant::now(), quick: 0, held: vec![], keep: Default::default(), told: HashMap::new() };
        let st = pb::RoomState { host_id: me, current_track: change("one").track_info, is_playing: true, position: 10_000, last_update: theirs - 20_000, ..Default::default() };
        assert!(w.guest_in("old", &env("handoff", st.encode_to_vec())).is_ok());
        let st = w.host.as_ref().unwrap().engine.state();
        let at = st.position + now_ms() - st.last_update;
        assert!((30_000..31_000).contains(&at), "at {at} ms");
        // Whatever the old host still answers is not about this clock.
        let pong = pb::Pong { client_time: crate::party::mono_ms(), server_receive_time: theirs, server_send_time: theirs };
        (w.host, w.guest.host) = (None, Some("new".into()));
        assert!(w.guest_in("old", &env("pong", pong.encode_to_vec())).is_ok());
        assert!(w.clock.lock().unwrap().now().is_none());
    }
}
