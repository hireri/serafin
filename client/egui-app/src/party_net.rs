//! The party's encrypted transport. The server is a dumb relay (`/relay?room=`): everything on it is sealed with a key
//! from the invite, and the host's app runs the room (`room_engine`). Members talk only to the host, each pair under its
//! own X25519 key, so a member can neither read nor forge another's frames. The host's beacon tells guests who it is.
//! party.rs keeps its channels of encoded `Envelope`s: this thread is what used to be the metroserver socket.

use crate::party::{pb, Clock, In, Report};
use crate::room_engine::{Engine, Out, To};
use crate::sync::{derive, hex, open, seal, unhex};
use eframe::egui::Context;
use prost::Message;
use std::collections::HashMap;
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
/// A guest whose host's beacon stays away this long takes the party as ended.
const HOST_GONE: Duration = Duration::from_secs(45);
const PING_EVERY: Duration = Duration::from_secs(5);
const MAX_AVATAR: usize = 256 << 10;

type Sock = tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>;

/// What goes on the relay (inside the invite-key seal). An empty `to` is a beacon (`body` empty) or a host request (`body` = [1]).
#[derive(Clone, PartialEq, Message)]
struct Frame {
    #[prost(bytes = "vec", tag = "1")]
    from: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    to: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    body: Vec<u8>,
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
    Msg(String, Vec<u8>),
}

fn env(kind: &str, payload: Vec<u8>) -> Vec<u8> {
    pb::Envelope { r#type: kind.into(), payload, compressed: false }.encode_to_vec()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Net {
    ws: Option<Sock>,
    key: [u8; 32],
    sk: StaticSecret,
    public: [u8; 32],
    pairs: HashMap<String, [u8; 32]>,
}

impl Net {
    fn pair(&mut self, peer: &str) -> Option<[u8; 32]> {
        if let Some(k) = self.pairs.get(peer) {
            return Some(*k);
        }
        let p: [u8; 32] = unhex(peer)?.try_into().ok()?;
        let shared = self.sk.diffie_hellman(&PublicKey::from(p));
        // A low-order key would make the shared secret guessable.
        let k = shared.was_contributory().then(|| derive("serafin-party-pair", shared.as_bytes()))?;
        self.pairs.insert(peer.into(), k);
        Some(k)
    }

    fn frame(&mut self, to: Vec<u8>, body: Vec<u8>) -> Result<(), String> {
        let f = Frame { from: self.public.to_vec(), to, body }.encode_to_vec();
        let sealed = seal(&self.key, &f);
        self.ws.as_mut().ok_or("not connected")?.send(Ws::Binary(sealed.into())).map_err(|e| e.to_string())
    }

    /// `plain` to one member, under the key only the two of them have.
    fn tell(&mut self, to: &str, plain: &[u8]) -> Result<(), String> {
        let Some(k) = self.pair(to) else { return Ok(()) };
        self.frame(unhex(to).unwrap_or_default(), seal(&k, plain))
    }

    fn read(&mut self) -> Result<Option<Got>, String> {
        let Some(ws) = self.ws.as_mut() else { return Err("not connected".into()) };
        match ws.read() {
            Ok(Ws::Binary(b)) => {
                let Some(f) = open(&self.key, &b).and_then(|p| Frame::decode(&p[..]).ok()).filter(|f| f.from.len() == 32 && f.from != self.public) else { return Ok(None) };
                let from = hex(&f.from);
                Ok(if f.to.is_empty() {
                    Some(if f.body.is_empty() { Got::Beacon(from) } else { Got::Hello })
                } else if f.to == self.public {
                    self.pair(&from).and_then(|k| open(&k, &f.body)).map(|p| Got::Msg(from, p))
                } else {
                    None
                })
            }
            Ok(Ws::Close(_)) => Err("the relay closed the connection".into()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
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
    /// The host the capabilities (and a reconnect) were last sent to.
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
    /// Frames from party.rs while a guest is still waiting for the host's beacon.
    held: Vec<Vec<u8>>,
}

pub fn run(ctx: Context, cfg: Cfg, out: Receiver<Vec<u8>>, inbox: Sender<In>, clock: Arc<Mutex<Clock>>, report: Arc<Mutex<Report>>) {
    let secret = unhex(&cfg.invite).unwrap_or_default();
    let sk = StaticSecret::from(cfg.secret);
    let public = PublicKey::from(&sk).to_bytes();
    let base = cfg.server.strip_suffix("/ws").unwrap_or(&cfg.server);
    let url = format!("{base}/relay?room={}", hex(&derive("serafin-party-room", &secret)));
    let me = hex(&public);
    let net = Net { ws: None, key: derive("serafin-party-key", &secret), sk, public, pairs: HashMap::new() };
    let guest = Guest { host: None, ready: false, announced: None, gap: false, last_beacon: Instant::now(), started: Instant::now(), hello: None };
    let mut w = W { ctx, inbox, clock, report, net, me, name: cfg.name, avatar: cfg.avatar, png: cfg.png.unwrap_or_default(), host: None, guest, seq: 0, next_ping: Instant::now(), held: vec![] };
    if cfg.host {
        let (engine, o) = Engine::new(&w.me, &w.name, &w.avatar, now_ms());
        w.host = Some(Hosting::new(engine));
        let caps = pb::Capabilities { supports_protobuf: true, supports_compression: true, client_version: env!("CARGO_PKG_VERSION").into(), features: vec!["start_gate".into(), "modes".into()] };
        let _ = w.route(o);
        let _ = w.mine(env("client_capabilities", caps.encode_to_vec()));
    }
    let mut attempt = 0u32;
    let mut connected_before = false;
    loop {
        match tungstenite::connect(url.as_str()) {
            Ok((ws, _)) => {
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
                match w.session(&out) {
                    Exit::Done => {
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
            }
            Err(e) => {
                attempt += 1;
                if attempt > 8 {
                    let _ = w.inbox.send(In::Failed(format!("can't reach the party server: {e}")));
                    w.ctx.request_repaint();
                    return;
                }
            }
        }
        w.net.ws = None;
        let _ = w.inbox.send(In::Lost);
        w.ctx.request_repaint();
        std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 1 << attempt.min(5) }));
    }
}

impl W {
    fn session(&mut self, out: &Receiver<Vec<u8>>) -> Exit {
        match self.session_inner(out) {
            Err(e) => e,
            Ok(()) => Exit::Done,
        }
    }

    fn session_inner(&mut self, out: &Receiver<Vec<u8>>) -> R {
        loop {
            if self.host.is_some() || self.guest.ready {
                for f in std::mem::take(&mut self.held) {
                    self.mine(f)?;
                }
            }
            loop {
                match out.try_recv() {
                    Ok(f) if self.host.is_some() || self.guest.ready => self.mine(f)?,
                    Ok(f) => self.held.push(f),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Err(Exit::Done),
                }
            }
            self.timers()?;
            if let Some(g) = self.net.read()? {
                self.got(g)?;
            }
        }
    }

    /// A frame from this app's own party.rs.
    fn mine(&mut self, frame: Vec<u8>) -> R {
        if let Some(h) = &mut self.host {
            let o = h.engine.handle(&self.me, &frame, now_ms());
            self.route(o)?;
            return self.after();
        }
        match self.guest.host.clone().filter(|_| self.guest.ready) {
            Some(host) => Ok(self.net.tell(&host, &frame)?),
            None => Ok(()),
        }
    }

    /// Sends the engine's output: to this app's party.rs, or sealed to the member.
    fn route(&mut self, o: Out) -> R {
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
            self.guest = Guest { host: Some(new.clone()), ready: true, announced: None, gap: false, last_beacon: Instant::now(), started: Instant::now(), hello: None };
            self.net.tell(&new, &env("handoff", state.encode_to_vec()))?;
        }
        Ok(())
    }

    fn timers(&mut self) -> R {
        let now = Instant::now();
        if let Some(h) = &mut self.host {
            if h.beacon.is_none_or(|t| now - t >= BEACON_EVERY) {
                h.beacon = Some(now);
                self.net.frame(vec![], vec![])?;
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
            if !g.ready {
                if g.started.elapsed() > FIRST_BEACON {
                    return Err(Exit::Failed("can't reach the party".into()));
                }
                if g.hello.is_none_or(|t| now - t >= Duration::from_secs(1)) {
                    g.hello = Some(now);
                    self.net.frame(vec![], vec![1])?;
                }
                return Ok(());
            }
            let silence = g.last_beacon.elapsed();
            if silence > HOST_GONE {
                // ponytail: no failover when the host's app dies; the party ends. A deputy (first connected member after
                // the host in the last RoomState, `Engine::from_state`) could take over, with guests following its beacon.
                let _ = self.inbox.send(In::Msg("kicked".into(), pb::Id { id: "The host ended the party".into(), reason: String::new() }.encode_to_vec()));
                self.ctx.request_repaint();
                return Err(Exit::Done);
            }
            if silence > SILENT && !g.gap {
                g.gap = true;
                let _ = self.inbox.send(In::Lost);
                self.ctx.request_repaint();
            }
        }
        if (self.host.is_some() || self.guest.ready) && now >= self.next_ping {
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
        self.next_ping = Instant::now() + if self.seq < 3 { Duration::from_millis(250) } else { PING_EVERY };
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
            let caps = pb::Capabilities { supports_protobuf: true, supports_compression: true, client_version: env!("CARGO_PKG_VERSION").into(), features: vec!["start_gate".into(), "modes".into()] };
            self.net.tell(&from, &env("client_capabilities", caps.encode_to_vec()))?;
            self.net.tell(&from, &env("avatar", Avatar { png: self.png.clone() }.encode_to_vec()))?;
            if !first {
                self.net.tell(&from, &env("reconnect", pb::Id::default().encode_to_vec()))?;
            }
            self.next_ping = Instant::now();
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
                    crate::profile::remember(a.png);
                    self.ctx.request_repaint();
                }
            }
            "handoff" => {
                let Ok(st) = pb::RoomState::decode(&e.payload[..]) else { return Ok(()) };
                if st.host_id != self.me {
                    return Ok(());
                }
                let (engine, o) = Engine::from_state(&self.me, st, now_ms());
                self.host = Some(Hosting::new(engine));
                self.route(o)?;
            }
            kind => {
                if kind == "host_changed" {
                    let id = pb::User::decode(&e.payload[..]).unwrap_or_default().user_id;
                    // A host change to us arrives with the handoff, from the host that is leaving.
                    if id != self.me {
                        (self.guest.host, self.guest.announced) = (Some(id), None);
                    }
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
        let o = h.engine.handle(from, plain, now_ms());
        self.route(o)?;
        self.after()
    }

    /// A member's picture: kept (so the host can see an applicant's). Once they are in, it goes to everyone else and they get everyone else's.
    fn avatar_in(&mut self, from: &str, png: Vec<u8>) -> R {
        let Some(h) = &mut self.host else { return Ok(()) };
        let live = h.engine.connected();
        let member = live.iter().any(|i| i == from);
        if !png.is_empty() && png.len() <= MAX_AVATAR {
            crate::profile::remember(png.clone());
            if h.avatars.len() >= 32 {
                h.avatars.clear();
            }
            h.avatars.insert(from.into(), png.clone());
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

    /// A relay in a thread: forwards each binary frame to the other connections of its room.
    fn fake_relay() -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let peers: Arc<Mutex<Vec<(String, usize, Sender<Vec<u8>>)>>> = Arc::default();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().flatten().enumerate() {
                let peers = peers.clone();
                std::thread::spawn(move || {
                    let mut room = String::new();
                    let Ok(mut ws) = tungstenite::accept_hdr(s.try_clone().unwrap(), |req: &tungstenite::handshake::server::Request, r| {
                        room = req.uri().query().unwrap_or_default().to_string();
                        Ok(r)
                    }) else { return };
                    let (tx, rx) = std::sync::mpsc::channel();
                    peers.lock().unwrap().push((room.clone(), n, tx));
                    s.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
                    loop {
                        while let Ok(b) = rx.try_recv() {
                            if ws.send(Ws::Binary(b.into())).is_err() {
                                return;
                            }
                        }
                        match ws.read() {
                            Ok(Ws::Binary(b)) => peers.lock().unwrap().iter().filter(|p| p.0 == room && p.1 != n).for_each(|p| drop(p.2.send(b.to_vec()))),
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                            Err(_) => return,
                        }
                    }
                });
            }
        });
        format!("ws://{addr}/ws")
    }

    struct Conn {
        out: Sender<Vec<u8>>,
        inbox: Receiver<In>,
    }

    fn connect(server: &str, invite: &str, host: bool, name: &str) -> Conn {
        let (out, out_rx) = std::sync::mpsc::channel();
        let (in_tx, inbox) = std::sync::mpsc::channel();
        let cfg = Cfg { server: server.into(), invite: invite.into(), secret: random::<32>(), name: name.into(), avatar: String::new(), png: None, host };
        std::thread::spawn(move || run(Context::default(), cfg, out_rx, in_tx, Default::default(), Default::default()));
        Conn { out, inbox }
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
        let server = fake_relay();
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
    fn the_room_follows_a_host_handoff() {
        let server = fake_relay();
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
}
