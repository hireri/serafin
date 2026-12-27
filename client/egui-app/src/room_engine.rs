//! The party room's logic, as the host's app runs it: a transport-free port of the Go party server's per-room behavior
//! (party-server/internal/server: rooms, playback, hosts, lifecycle, ping/capabilities), so the client in party.rs keeps
//! working unchanged against it. Deterministic: no threads, no I/O, no clock (`now_ms` is the engine's "server time").
//! Frames in and out are encoded `Envelope`s; member ids are opaque strings the transport picked.
//!
//! Addressing: `To::All` is every member the engine currently counts as connected (see `connected()`), resolved after the
//! call returns; `To::One` goes to that id even if it just left (a kicked member's `kicked`).

use crate::party::pb;
use prost::Message;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;

pub enum To {
    One(String),
    All,
    AllBut(String),
}
pub type Out = Vec<(To, Vec<u8>)>;

const MAX_MEMBERS: usize = 8;
const MAX_PENDING: usize = 100;
const MAX_QUEUE: usize = 1000;
const MAX_QUEUE_BYTES: usize = 200 * 1024;
const MAX_DURATION: i64 = 24 * 60 * 60 * 1000;
const MAX_DECODED: u64 = 2 * 1024 * 1024;
const GRACE_MS: i64 = 90_000;
const FAILOVER_MS: i64 = 30_000;
const START_WAIT_MS: i64 = 5_000;
const MATCH_WAIT_MS: i64 = 12_000;
const REACT_COOLDOWN_MS: i64 = 800;
const REACTIONS: [&str; 6] = ["🔥", "❤️", "👀", "👏", "☢️", "❌"];
const DUPLICATE_CHANGE_MS: i64 = 5_000;
const MAX_TRANSIT_MS: i64 = 30_000;
const SYNC_INTERVAL_MS: i64 = 1_000;
const MAX_DRIFT_SKEW_MS: i64 = 10_000;
const MAX_IN_SYNC_MS: i64 = 2_500;
const FEATURES: [&str; 15] = [
    "request_id", "origin_tag", "drift_report", "desync_canary", "server_restarting", "suggestion_ack", "replace_queue", "host_sequence",
    "track_revision", "update_track", "start_gate", "modes", "reactions", "member_status", "batch",
];

/// The full wire shapes (listentogether.proto); party.rs's `pb` only declares the fields the client reads.
mod w {
    use super::pb;
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    pub struct Envelope {
        #[prost(string, tag = "1")]
        pub r#type: String,
        #[prost(bytes = "vec", tag = "2")]
        pub payload: Vec<u8>,
        #[prost(bool, tag = "3")]
        pub compressed: bool,
        #[prost(uint64, tag = "4")]
        pub request_id: u64,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct RoomState {
        #[prost(string, tag = "1")]
        pub room_code: String,
        #[prost(string, tag = "2")]
        pub host_id: String,
        #[prost(message, repeated, tag = "3")]
        pub users: Vec<pb::UserInfo>,
        #[prost(message, optional, tag = "4")]
        pub current_track: Option<pb::TrackInfo>,
        #[prost(bool, tag = "5")]
        pub is_playing: bool,
        #[prost(int64, tag = "6")]
        pub position: i64,
        #[prost(int64, tag = "7")]
        pub last_update: i64,
        #[prost(float, tag = "8")]
        pub volume: f32,
        #[prost(message, repeated, tag = "9")]
        pub queue: Vec<pb::TrackInfo>,
        #[prost(uint64, tag = "10")]
        pub revision: u64,
        #[prost(string, tag = "11")]
        pub queue_title: String,
        #[prost(uint32, tag = "12")]
        pub modes: u32,
    }

    /// room_created, join_approved.
    #[derive(Clone, PartialEq, Message)]
    pub struct Session {
        #[prost(string, tag = "1")]
        pub room_code: String,
        #[prost(string, tag = "2")]
        pub user_id: String,
        #[prost(string, tag = "3")]
        pub session_token: String,
        #[prost(message, optional, tag = "4")]
        pub state: Option<RoomState>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Reconnected {
        #[prost(string, tag = "1")]
        pub room_code: String,
        #[prost(string, tag = "2")]
        pub user_id: String,
        #[prost(message, optional, tag = "3")]
        pub state: Option<RoomState>,
        #[prost(bool, tag = "4")]
        pub is_host: bool,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Action {
        #[prost(string, tag = "1")]
        pub action: String,
        #[prost(string, tag = "2")]
        pub track_id: String,
        #[prost(int64, tag = "3")]
        pub position: i64,
        #[prost(message, optional, tag = "4")]
        pub track_info: Option<pb::TrackInfo>,
        #[prost(bool, tag = "5")]
        pub insert_next: bool,
        #[prost(message, repeated, tag = "6")]
        pub queue: Vec<pb::TrackInfo>,
        #[prost(string, tag = "7")]
        pub queue_title: String,
        #[prost(float, tag = "8")]
        pub volume: f32,
        #[prost(int64, tag = "9")]
        pub server_time: i64,
        #[prost(uint64, tag = "10")]
        pub revision: u64,
        #[prost(int64, tag = "11")]
        pub captured_at_server_time: i64,
        #[prost(bool, tag = "12")]
        pub replace_queue: bool,
        #[prost(string, tag = "13")]
        pub origin_user_id: String,
        #[prost(uint64, tag = "14")]
        pub host_sequence: u64,
        #[prost(uint32, tag = "15")]
        pub modes: u32,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Ping {
        #[prost(int64, tag = "1")]
        pub client_time: i64,
        #[prost(uint64, tag = "2")]
        pub sequence: u64,
        #[prost(bool, tag = "3")]
        pub has_position: bool,
        #[prost(string, tag = "4")]
        pub track_id: String,
        #[prost(int64, tag = "5")]
        pub position: i64,
        #[prost(int64, tag = "6")]
        pub position_captured_at_server_time: i64,
        #[prost(bool, tag = "7")]
        pub has_state_hash: bool,
        #[prost(uint32, tag = "8")]
        pub state_hash: u32,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Pong {
        #[prost(int64, tag = "1")]
        pub client_time: i64,
        #[prost(int64, tag = "2")]
        pub server_receive_time: i64,
        #[prost(int64, tag = "3")]
        pub server_send_time: i64,
        #[prost(uint64, tag = "4")]
        pub sequence: u64,
        #[prost(bool, tag = "5")]
        pub drift_valid: bool,
        #[prost(int64, tag = "6")]
        pub drift_ms: i64,
        #[prost(bool, tag = "7")]
        pub state_mismatch: bool,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct SyncState {
        #[prost(message, optional, tag = "1")]
        pub current_track: Option<pb::TrackInfo>,
        #[prost(bool, tag = "2")]
        pub is_playing: bool,
        #[prost(int64, tag = "3")]
        pub position: i64,
        #[prost(int64, tag = "4")]
        pub last_update: i64,
        #[prost(message, repeated, tag = "5")]
        pub queue: Vec<pb::TrackInfo>,
        #[prost(float, tag = "6")]
        pub volume: f32,
        #[prost(uint64, tag = "7")]
        pub revision: u64,
        #[prost(string, tag = "8")]
        pub queue_title: String,
        #[prost(uint32, tag = "9")]
        pub modes: u32,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct BufferReady {
        #[prost(string, tag = "1")]
        pub track_id: String,
        #[prost(uint64, tag = "2")]
        pub track_revision: u64,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct ServerCaps {
        #[prost(bool, tag = "1")]
        pub supports_protobuf: bool,
        #[prost(bool, tag = "2")]
        pub supports_compression: bool,
        #[prost(string, tag = "3")]
        pub server_version: String,
        #[prost(string, repeated, tag = "4")]
        pub features: Vec<String>,
        #[prost(bool, tag = "5")]
        pub can_host: bool,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Reaction {
        #[prost(string, tag = "1")]
        pub user_id: String,
        #[prost(string, tag = "2")]
        pub emoji: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct TrackStatus {
        #[prost(string, tag = "1")]
        pub user_id: String,
        #[prost(string, tag = "2")]
        pub track_id: String,
        #[prost(uint64, tag = "3")]
        pub track_revision: u64,
        #[prost(uint32, tag = "4")]
        pub status: u32,
        #[prost(string, tag = "5")]
        pub reason: String,
    }
}

/// The room between two devices of its host: `state` plus what that leaves out.
#[derive(Clone, PartialEq, Message)]
struct Kept {
    #[prost(message, optional, tag = "1")]
    state: Option<pb::RoomState>,
    #[prost(uint64, tag = "2")]
    revision: u64,
    #[prost(uint64, tag = "3")]
    track_rev: u64,
    #[prost(float, tag = "4")]
    volume: f32,
    #[prost(string, tag = "5")]
    queue_title: String,
    #[prost(message, repeated, tag = "6")]
    members: Vec<KeptMember>,
    #[prost(message, repeated, tag = "7")]
    pending: Vec<pb::User>,
    #[prost(string, tag = "8")]
    owner: String,
    /// Who a new song is held for, if it is.
    #[prost(string, repeated, tag = "9")]
    waiting: Vec<String>,
    #[prost(bool, tag = "10")]
    held: bool,
    #[prost(int64, tag = "11")]
    wait_until: i64,
}

#[derive(Clone, PartialEq, Message)]
struct KeptMember {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(uint64, tag = "2")]
    seq: u64,
    #[prost(string, repeated, tag = "3")]
    features: Vec<String>,
    #[prost(uint32, tag = "4")]
    status: u32,
    #[prost(string, tag = "5")]
    reason: String,
}

struct Mem {
    id: String,
    name: String,
    avatar: String,
    connected: bool,
    /// When the connection dropped (grace runs from here).
    since: i64,
    /// Newest host_sequence applied from this member.
    seq: u64,
    off_sync: bool,
    last_sync: Option<i64>,
    status: u32,
    status_reason: String,
    last_react: i64,
}

struct Pend {
    id: String,
    name: String,
    avatar: String,
}

struct HostChange {
    host: String,
    announce: Option<pb::User>,
    joins: Vec<pb::User>,
}

pub struct Engine {
    members: Vec<Mem>,
    pending: Vec<Pend>,
    host: String,
    /// Set while the host's connection is down.
    host_away: Option<i64>,
    /// The host a failover deputy replaced; takes the room back on return.
    owner: String,
    feats: HashMap<String, Vec<String>>,
    track: Option<pb::TrackInfo>,
    playing: bool,
    position: i64,
    last_update: i64,
    volume: f32,
    queue: Vec<pb::TrackInfo>,
    revision: u64,
    queue_title: String,
    modes: u32,
    track_rev: u64,
    changed_at: i64,
    waiting: Option<BTreeSet<String>>,
    wait_until: i64,
    ended: bool,
    // Per-call context.
    cur: String,
    now: i64,
    req: u64,
    replied: bool,
    out: Out,
}

fn env(kind: &str, payload: Vec<u8>, request_id: u64) -> Vec<u8> {
    w::Envelope { r#type: kind.into(), payload, compressed: false, request_id }.encode_to_vec()
}

fn clean(s: &str, max: usize) -> String {
    let t: String = s.chars().filter(|c| !(*c == '\0' || (*c < ' ' && !matches!(c, '\t' | '\n' | '\r')))).collect();
    let t = t.trim();
    let mut end = t.len().min(max);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    t[..end].to_string()
}

/// A picture sent along by the transport (`bytes://avatar/<hex>.png`), or an https one on Google's image hosts: members
/// fetch the URL themselves.
pub(crate) fn avatar(raw: &str) -> String {
    let s = clean(raw, 300);
    if let Some(h) = s.strip_prefix("bytes://avatar/").and_then(|r| r.strip_suffix(".png")) {
        return if !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()) { s } else { String::new() };
    }
    let Some(rest) = s.strip_prefix("https://") else { return String::new() };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.split(':').next().unwrap_or("");
    if auth.contains('@') || !(host.ends_with(".ggpht.com") || host.ends_with(".googleusercontent.com")) {
        return String::new();
    }
    s
}

/// Only trusted YouTube/Google HTTPS CDN hosts are allowed for remote track thumbnails (prevents IP leaks, SSRF, and `file://` loads).
pub(crate) fn thumbnail(raw: &str) -> String {
    let s = clean(raw, 2048);
    let Some(rest) = s.strip_prefix("https://") else { return String::new() };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.split(':').next().unwrap_or("").to_ascii_lowercase();
    let ok = host == "ytimg.com" || host.ends_with(".ytimg.com") || host.ends_with(".ggpht.com") || host.ends_with(".googleusercontent.com");
    if auth.contains('@') || !ok {
        return String::new();
    }
    s
}

/// Strict YouTube video ID character allowlist (blocks path traversal and cross-source `:` prefixes).
pub(crate) fn valid_track_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A usable track, cleaned in place (an id is compared byte for byte, so it is checked rather than rewritten).
fn track_ok(t: &mut pb::TrackInfo) -> bool {
    if !valid_track_id(&t.id) {
        return false;
    }
    t.title = clean(&t.title, 200);
    t.artist = clean(&t.artist, 200);
    t.album = clean(&t.album, 200);
    t.thumbnail = thumbnail(&t.thumbnail);
    t.suggested_by = clean(&t.suggested_by, 50);
    if t.title.is_empty() {
        t.title = clean(&t.id, 200);
    }
    t.duration = t.duration.clamp(0, MAX_DURATION);
    true
}

fn sanitize_queue(q: &[pb::TrackInfo]) -> Vec<pb::TrackInfo> {
    q.iter().cloned().filter_map(|mut t| track_ok(&mut t).then_some(t)).take(MAX_QUEUE).collect()
}

fn queue_bytes(q: &[pb::TrackInfo]) -> usize {
    q.iter().map(|t| t.id.len() + t.title.len() + t.artist.len() + t.album.len() + t.thumbnail.len() + t.suggested_by.len() + 32).sum()
}

fn advance_queue(q: &[pb::TrackInfo], id: &str) -> Vec<pb::TrackInfo> {
    match q.iter().position(|t| t.id == id) {
        Some(i) => q[i + 1..].to_vec(),
        None => q.to_vec(),
    }
}

/// A playing position advanced by how long the action spent in transit; a capture time from a bad clock is ignored.
fn compensate(position: i64, captured: i64, now: i64) -> i64 {
    let elapsed = if captured > 0 { now - captured } else { 0 };
    if elapsed <= 0 || elapsed > MAX_TRANSIT_MS {
        position
    } else {
        position.saturating_add(elapsed)
    }
}

fn clamp_pos(p: i64) -> i64 {
    p.clamp(0, MAX_DURATION)
}

/// The desync canary: CRC-32 (IEEE) of the current id and each upcoming id, each ended by a newline.
fn state_hash(track: &Option<pb::TrackInfo>, queue: &[pb::TrackInfo]) -> u32 {
    let mut c = !0u32;
    let mut feed = |b: &[u8]| {
        for &x in b {
            c ^= x as u32;
            for _ in 0..8 {
                c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
            }
        }
    };
    if let Some(t) = track {
        feed(t.id.as_bytes());
    }
    feed(b"\n");
    for t in queue {
        feed(t.id.as_bytes());
        feed(b"\n");
    }
    !c
}

fn gunzip(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    flate2::read::GzDecoder::new(b).take(MAX_DECODED + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_DECODED).then_some(out)
}

impl Engine {
    fn blank(host_id: &str) -> Engine {
        Engine {
            members: vec![],
            pending: vec![],
            host: host_id.into(),
            host_away: None,
            owner: String::new(),
            feats: HashMap::new(),
            track: None,
            playing: false,
            position: 0,
            last_update: 0,
            volume: 1.0,
            queue: vec![],
            revision: 0,
            queue_title: String::new(),
            modes: 0,
            track_rev: 0,
            changed_at: i64::MIN / 2,
            waiting: None,
            wait_until: 0,
            ended: false,
            cur: String::new(),
            now: 0,
            req: 0,
            replied: false,
            out: vec![],
        }
    }

    /// The host creates the room; the host gets what the server sends on create_room.
    pub fn new(host_id: &str, name: &str, avatar_url: &str, now_ms: i64) -> (Engine, Out) {
        let mut e = Engine::blank(host_id);
        e.now = now_ms;
        e.members.push(Mem { id: host_id.into(), name: clean(name, 50), avatar: avatar(avatar_url), connected: true, since: 0, seq: 0, off_sync: false, last_sync: None, status: 0, status_reason: String::new(), last_react: i64::MIN / 2 });
        e.last_update = now_ms;
        e.one(host_id, "room_created", &w::Session { room_code: String::new(), user_id: host_id.into(), session_token: host_id.into(), state: None });
        let out = std::mem::take(&mut e.out);
        (e, out)
    }

    /// A new host rebuilding the room from what it last knew. Everyone but the host is offline until they reconnect.
    /// (`pb::RoomState` carries no revision, volume or queue title, so those restart.)
    pub fn from_state(host_id: &str, st: pb::RoomState, now_ms: i64) -> (Engine, Out) {
        let mut e = Engine::blank(host_id);
        e.now = now_ms;
        for u in st.users.into_iter().take(MAX_MEMBERS) {
            let id = clean(&u.user_id, 128);
            if id.is_empty() || e.members.iter().any(|m| m.id == id) {
                continue;
            }
            let me = id == host_id;
            e.members.push(Mem { id, name: clean(&u.username, 50), avatar: avatar(&u.avatar_url), connected: me, since: now_ms, seq: 0, off_sync: false, last_sync: None, status: 0, status_reason: String::new(), last_react: i64::MIN / 2 });
        }
        if !e.members.iter().any(|m| m.id == host_id) {
            e.members.push(Mem { id: host_id.into(), name: String::new(), avatar: String::new(), connected: true, since: now_ms, seq: 0, off_sync: false, last_sync: None, status: 0, status_reason: String::new(), last_react: i64::MIN / 2 });
        }
        let track = st.current_track.and_then(|mut t| track_ok(&mut t).then_some(t));
        let mut queue = sanitize_queue(&st.queue);
        while queue_bytes(&queue) > MAX_QUEUE_BYTES {
            queue.pop();
        }
        let pos = clamp_pos(st.position);
        (e.track, e.playing, e.position, e.last_update, e.queue, e.modes) = (track, st.is_playing, pos, st.last_update.clamp(0, now_ms), queue, st.modes);
        (e, vec![])
    }

    /// The room as it is now, for handing over.
    pub fn state(&self) -> pb::RoomState {
        pb::RoomState {
            room_code: String::new(),
            host_id: self.host.clone(),
            users: self.users(),
            current_track: self.track.clone(),
            is_playing: self.playing,
            position: self.position,
            last_update: self.last_update,
            queue: self.queue.clone(),
            modes: self.modes,
        }
    }

    /// Everything a device needs to go on hosting this room in our place.
    pub fn pack(&self) -> Vec<u8> {
        let members = self.members.iter().map(|m| KeptMember { id: m.id.clone(), seq: m.seq, features: self.feats.get(&m.id).cloned().unwrap_or_default(), status: m.status, reason: m.status_reason.clone() }).collect();
        Kept {
            state: Some(self.state()),
            revision: self.revision,
            track_rev: self.track_rev,
            volume: self.volume,
            queue_title: self.queue_title.clone(),
            members,
            pending: self.pending.iter().map(|p| pb::User { user_id: p.id.clone(), username: p.name.clone(), avatar_url: p.avatar.clone() }).collect(),
            owner: self.owner.clone(),
            waiting: self.waiting.iter().flatten().cloned().collect(),
            held: self.waiting.is_some(),
            wait_until: self.wait_until,
        }
        .encode_to_vec()
    }

    /// The room another device of ours packed; `shift` puts that device's times on this one's clock.
    pub fn unpack(host_id: &str, kept: &[u8], shift: i64, now_ms: i64) -> Option<Engine> {
        let k = Kept::decode(kept).ok()?;
        let mut st = k.state?;
        st.last_update += shift;
        let here: BTreeSet<String> = st.users.iter().filter(|u| u.is_connected).map(|u| u.user_id.clone()).collect();
        let (mut e, _) = Engine::from_state(host_id, st, now_ms);
        for m in &mut e.members {
            m.connected |= here.contains(&m.id);
            if let Some(x) = k.members.iter().find(|x| x.id == m.id) {
                (m.seq, m.status, m.status_reason) = (x.seq, x.status, x.reason.clone());
                e.feats.insert(m.id.clone(), x.features.clone());
            }
        }
        e.pending = k.pending.into_iter().take(MAX_PENDING).map(|p| Pend { id: p.user_id, name: p.username, avatar: p.avatar_url }).collect();
        (e.revision, e.track_rev, e.volume, e.queue_title, e.owner) = (k.revision, k.track_rev, k.volume, k.queue_title, k.owner);
        (e.waiting, e.wait_until) = (k.held.then(|| k.waiting.into_iter().collect()), k.wait_until + shift);
        Some(e)
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn host_id(&self) -> &str {
        &self.host
    }

    /// Who `To::All` means right now.
    pub fn connected(&self) -> Vec<String> {
        self.members.iter().filter(|m| m.connected).map(|m| m.id.clone()).collect()
    }

    // ---- output helpers ----

    fn put(&mut self, to: To, kind: &str, m: &impl Message) {
        self.out.push((to, env(kind, m.encode_to_vec(), 0)));
    }

    fn one(&mut self, id: &str, kind: &str, m: &impl Message) {
        self.put(To::One(id.into()), kind, m);
    }

    fn all(&mut self, kind: &str, m: &impl Message) {
        self.put(To::All, kind, m);
    }

    fn reply(&mut self, kind: &str, m: &impl Message) {
        self.replied = true;
        let id = self.cur.clone();
        let req = if self.has(&id, "request_id") { self.req } else { 0 };
        self.out.push((To::One(id), env(kind, m.encode_to_vec(), req)));
    }

    fn err(&mut self, code: &str, msg: &str) {
        self.reply("error", &pb::Error { code: code.into(), message: msg.into() });
    }

    fn has(&self, id: &str, feature: &str) -> bool {
        self.feats.get(id).is_some_and(|f| f.iter().any(|x| x == feature))
    }

    // ---- room helpers ----

    fn mem(&self, id: &str) -> Option<&Mem> {
        self.members.iter().find(|m| m.id == id)
    }

    fn mem_mut(&mut self, id: &str) -> Option<&mut Mem> {
        self.members.iter_mut().find(|m| m.id == id)
    }

    fn live(&self, id: &str) -> bool {
        self.mem(id).is_some_and(|m| m.connected)
    }

    fn is_host(&self, id: &str) -> bool {
        self.host == id && self.host_away.is_none() && self.live(id)
    }

    fn name_of(&self, id: &str) -> String {
        self.mem(id).map(|m| m.name.clone()).unwrap_or_default()
    }

    fn users(&self) -> Vec<pb::UserInfo> {
        self.members
            .iter()
            .map(|m| pb::UserInfo { user_id: m.id.clone(), username: m.name.clone(), is_host: m.id == self.host, is_connected: m.connected, avatar_url: m.avatar.clone() })
            .collect()
    }

    fn position_at(&self, now: i64) -> i64 {
        let mut p = self.position.max(0);
        if self.playing && self.last_update > 0 && now > self.last_update {
            p = p.saturating_add(now - self.last_update);
        }
        p.min(MAX_DURATION)
    }

    fn live_state(&self, now: i64) -> w::RoomState {
        w::RoomState {
            room_code: String::new(),
            host_id: self.host.clone(),
            users: self.users(),
            current_track: self.track.clone(),
            is_playing: self.playing,
            position: self.position_at(now),
            last_update: now,
            volume: self.volume,
            queue: self.queue.clone(),
            revision: self.revision,
            queue_title: self.queue_title.clone(),
            modes: self.modes,
        }
    }

    fn snapshot(&self, now: i64) -> w::SyncState {
        w::SyncState {
            current_track: self.track.clone(),
            is_playing: self.playing,
            position: self.position_at(now),
            last_update: now,
            queue: self.queue.clone(),
            volume: self.volume,
            revision: self.revision,
            queue_title: self.queue_title.clone(),
            modes: self.modes,
        }
    }

    /// Who is still being waited for: held members who are still here.
    fn still_loading(&self) -> Vec<String> {
        self.waiting.iter().flatten().filter(|id| self.live(id)).cloned().collect()
    }

    fn all_sitting_out(&self) -> bool {
        let mut any = false;
        for m in self.members.iter().filter(|m| m.connected) {
            any = true;
            if m.status != 3 {
                return false;
            }
        }
        any
    }

    fn advance_start_gate(&mut self, removed: Option<&str>) {
        let Some(wait) = &mut self.waiting else { return };
        if let Some(id) = removed {
            wait.remove(id);
        }
        let left = self.still_loading();
        if left.is_empty() {
            if self.all_sitting_out() {
                self.pause_waiting();
            } else if self.members.iter().any(|m| m.connected && m.status != 3) {
                self.start_song();
            } else {
                self.waiting = None;
            }
        } else if removed.is_some() {
            if let Some(id) = self.track.as_ref().map(|t| t.id.clone()) {
                self.all("buffer_wait", &pb::BufferWait { track_id: id, waiting_for: left });
            }
        }
    }

    fn broadcast_member_status(&mut self, user_id: &str, track_id: &str, status: u32, reason: String) {
        let msg = w::TrackStatus {
            user_id: user_id.into(),
            track_id: track_id.into(),
            track_revision: self.track_rev,
            status,
            reason,
        };
        let to: Vec<String> = self.connected().into_iter().filter(|id| self.has(id, "member_status")).collect();
        for id in to {
            self.one(&id, "member_status", &msg);
        }
    }

    /// The eligible connected member to take over: the lowest id (the engine measures no round trips).
    fn deputy(&self) -> Option<String> {
        self.members.iter().filter(|m| m.connected).map(|m| m.id.clone()).min()
    }

    fn assign_host(&mut self, new: Option<String>) -> HostChange {
        let prev = std::mem::replace(&mut self.host, new.clone().unwrap_or_default());
        self.host_away = None;
        let announce = new.as_ref().filter(|n| **n != prev).map(|n| pb::User { user_id: n.clone(), username: self.name_of(n), avatar_url: String::new() });
        let joins = self.pending.iter().map(|p| pb::User { user_id: p.id.clone(), username: p.name.clone(), avatar_url: p.avatar.clone() }).collect();
        HostChange { host: self.host.clone(), announce, joins }
    }

    fn deliver(&mut self, c: HostChange, but: Option<&str>) {
        if let Some(a) = c.announce {
            match but {
                Some(b) => self.put(To::AllBut(b.into()), "host_changed", &a),
                None => self.all("host_changed", &a),
            }
        }
        if !c.host.is_empty() {
            for j in c.joins {
                self.one(&c.host, "join_request", &j);
            }
        }
    }

    /// Closes the room: everyone still here (but `except`) is told why, and so is every applicant.
    fn close(&mut self, reason: &str, except: &str) {
        let k = pb::Id { id: reason.into(), reason: String::new() };
        for id in self.connected().into_iter().filter(|i| i != except) {
            self.one(&id, "kicked", &k);
        }
        for p in std::mem::take(&mut self.pending) {
            self.one(&p.id, "join_rejected", &k);
        }
        self.members.clear();
        self.host.clear();
        self.waiting = None;
        self.ended = true;
    }

    /// A member whose grace ran out (or who is replaced by a newer identity) goes for good.
    fn expire(&mut self, id: &str) {
        let Some(i) = self.members.iter().position(|m| m.id == id) else { return };
        let gone = self.members.remove(i);
        self.feats.remove(id);
        if self.owner == id {
            self.owner.clear();
        }
        let change = (self.host == id).then(|| {
            let d = self.deputy();
            self.assign_host(d)
        });
        if self.members.is_empty() {
            self.ended = true;
            return;
        }
        self.all("user_left", &pb::User { user_id: gone.id, username: gone.name, avatar_url: String::new() });
        if let Some(c) = change {
            self.deliver(c, None);
        }
        // Nobody left can host and nobody offline can come back.
        if self.host.is_empty() && self.members.iter().all(|m| m.connected) {
            self.close("Room closed: nobody left can host it", "");
            return;
        }
        if self.waiting.is_some() && self.still_loading().is_empty() && self.members.iter().any(|m| m.connected && m.status != 3) {
            self.start_song();
        }
    }

    // ---- entry points ----

    /// A frame from `from`.
    pub fn handle(&mut self, from: &str, frame: &[u8], now_ms: i64) -> Out {
        (self.cur, self.now, self.replied) = (from.into(), now_ms, false);
        let e = w::Envelope::decode(frame).ok().filter(|e| !e.r#type.is_empty());
        self.req = e.as_ref().map_or(0, |e| e.request_id);
        match e {
            None => self.err("invalid_message", "Invalid message format"),
            Some(_) if self.ended => self.err("room_not_found", "Room no longer exists"),
            Some(e) => match if e.compressed { gunzip(&e.payload) } else { Some(e.payload) } {
                None => self.err("message_too_large", "Message is too large after decompression"),
                Some(p) => self.dispatch(&e.r#type, &p),
            },
        }
        if self.req != 0 && !self.replied && self.has(from, "request_id") {
            self.reply("ack", &pb::Id::default());
        }
        std::mem::take(&mut self.out)
    }

    fn dispatch(&mut self, kind: &str, p: &[u8]) {
        match kind {
            "join_room" => self.join(p),
            "reconnect" => self.reconnect(),
            "profile" => self.profile(p),
            "leave_room" => self.leave(),
            "approve_join" => self.approve(p),
            "reject_join" => self.reject(p),
            "kick_user" => self.kick(p),
            "transfer_host" => self.transfer(p),
            "playback_action" => self.playback(p),
            "buffer_ready" => self.buffer_ready(p),
            "track_status" => self.track_status(p),
            "react" => self.react(p),
            "ping" => self.ping(p),
            "request_sync" => self.request_sync(),
            "client_capabilities" => self.capabilities(p),
            "create_room" => self.err("already_in_room", "You are already in a room"),
            _ => self.err("unknown_message_type", &format!("Unknown message type: {kind}")),
        }
    }

    /// The connection of `id` dropped (as opposed to leaving).
    pub fn disconnected(&mut self, id: &str, now_ms: i64) -> Out {
        self.now = now_ms;
        if let Some(i) = self.pending.iter().position(|p| p.id == id) {
            let p = self.pending.remove(i);
            if self.is_host(&self.host.clone()) {
                let h = self.host.clone();
                self.one(&h, "join_cancelled", &pb::User { user_id: p.id, username: p.name, avatar_url: String::new() });
            }
        } else if self.live(id) && !self.ended {
            let m = self.mem_mut(id).unwrap();
            (m.connected, m.since) = (false, now_ms);
            let u = pb::User { user_id: id.into(), username: m.name.clone(), avatar_url: String::new() };
            if self.host == id {
                self.host_away = Some(now_ms);
            }
            self.all("user_disconnected", &u);
            self.advance_start_gate(Some(id));
        }
        std::mem::take(&mut self.out)
    }

    /// Timers: the start hold's timeout, host failover, and members whose grace ran out.
    pub fn tick(&mut self, now_ms: i64) -> Out {
        self.now = now_ms;
        if self.ended {
            return vec![];
        }
        if self.waiting.is_some() && now_ms >= self.wait_until {
            if self.all_sitting_out() {
                self.pause_waiting();
            } else {
                self.start_song();
            }
        }
        if self.host_away.is_some_and(|t| now_ms - t >= FAILOVER_MS) && !self.host.is_empty() {
            if let Some(d) = self.deputy() {
                if self.owner.is_empty() {
                    self.owner = self.host.clone();
                }
                let c = self.assign_host(Some(d));
                self.deliver(c, None);
            }
        }
        let due: Vec<String> = self.members.iter().filter(|m| !m.connected && now_ms - m.since > GRACE_MS).map(|m| m.id.clone()).collect();
        for id in due {
            self.expire(&id);
        }
        std::mem::take(&mut self.out)
    }

    // ---- handlers ----

    fn capabilities(&mut self, p: &[u8]) {
        let Ok(c) = pb::Capabilities::decode(p) else { return self.err("invalid_payload", "Invalid client capabilities payload") };
        if !c.supports_protobuf {
            return self.err("unsupported_client", "Protobuf support is required");
        }
        // ponytail: unlike the server, capabilities may be re-sent at any time (the host sends them after creating the room).
        let on: Vec<String> = c.features.into_iter().filter(|f| FEATURES.contains(&f.as_str())).collect();
        self.feats.insert(self.cur.clone(), on.clone());
        self.reply("server_capabilities", &w::ServerCaps { supports_protobuf: true, supports_compression: true, server_version: "2".into(), features: on, can_host: true });
    }

    fn join(&mut self, p: &[u8]) {
        let Ok(j) = pb::Join::decode(p) else { return self.err("invalid_payload", "Invalid join room payload") };
        let me = self.cur.clone();
        if self.mem(&me).is_some() {
            return self.reconnect();
        }
        if j.username.is_empty() {
            return self.err("missing_username", "Username is required");
        }
        let name = clean(&j.username, 50);
        if name.is_empty() {
            return self.err("invalid_username", "Username is invalid");
        }
        if self.pending.iter().any(|q| q.id == me) {
            return self.err("already_pending", "Your join request is already pending");
        }
        if self.members.len() >= MAX_MEMBERS {
            return self.err("room_full", &format!("This party is full ({MAX_MEMBERS} of {MAX_MEMBERS})"));
        }
        if self.pending.len() >= MAX_PENDING {
            return self.err("too_many_pending", "Too many pending join requests");
        }
        let av = avatar(&j.avatar_url);
        self.pending.push(Pend { id: me.clone(), name: name.clone(), avatar: av.clone() });
        let host_here = self.is_host(&self.host.clone());
        let (hn, ha) = self.mem(&self.host).map(|m| (m.name.clone(), m.avatar.clone())).unwrap_or_default();
        let waiting = pb::JoinPending { host_name: hn, position: self.pending.len() as u32, host_away: !host_here, host_avatar_url: ha };
        self.one(&me, "join_pending", &waiting);
        if host_here {
            let h = self.host.clone();
            self.one(&h, "join_request", &pb::User { user_id: me, username: name, avatar_url: av });
        }
    }

    /// A known member comes back, from either join_room or reconnect.
    fn reconnect(&mut self) {
        let me = self.cur.clone();
        let Some(m) = self.mem(&me) else { return self.err("session_not_found", "Session not found or expired") };
        if !m.connected && self.now - m.since > GRACE_MS {
            return self.err("session_expired", "Session has expired");
        }
        let m = self.mem_mut(&me).unwrap();
        m.connected = true;
        let name = m.name.clone();
        // The seat is still theirs, a failover deputy has it and they take it back, or the room has no host.
        let change = (self.host == me || self.owner == me || self.host.is_empty()).then(|| {
            if self.owner == me {
                self.owner.clear();
            }
            self.assign_host(Some(me.clone()))
        });
        let state = self.live_state(self.now);
        self.reply("reconnected", &w::Reconnected { room_code: String::new(), user_id: me.clone(), state: Some(state), is_host: self.host == me });
        self.put(To::AllBut(me.clone()), "user_reconnected", &pb::User { user_id: me.clone(), username: name, avatar_url: String::new() });
        if let Some(c) = change {
            self.deliver(c, Some(&me));
        }
    }

    /// A member's new name or picture. The roster keeps what they joined with, so this also brings a returning one up to date.
    fn profile(&mut self, p: &[u8]) {
        let Ok(u) = pb::User::decode(p) else { return self.err("invalid_payload", "Invalid profile payload") };
        let (me, name, av) = (self.cur.clone(), clean(&u.username, 50), avatar(&u.avatar_url));
        let Some(m) = self.mem_mut(&me).filter(|m| m.connected) else { return };
        let name = if name.is_empty() { m.name.clone() } else { name };
        if (&m.name, &m.avatar) == (&name, &av) {
            return;
        }
        (m.name, m.avatar) = (name.clone(), av.clone());
        self.all("profile", &pb::User { user_id: me, username: name, avatar_url: av });
    }

    fn leave(&mut self) {
        let me = self.cur.clone();
        if let Some(i) = self.pending.iter().position(|p| p.id == me) {
            let p = self.pending.remove(i);
            if self.is_host(&self.host.clone()) {
                let h = self.host.clone();
                self.one(&h, "join_cancelled", &pb::User { user_id: p.id, username: p.name, avatar_url: String::new() });
            }
            return;
        }
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        if self.host == me {
            // The host's app is the room: without a hand-over, it ends.
            return self.close("The host ended the party", &me);
        }
        self.expire(&me);
    }

    fn need_host(&mut self, what: &str) -> bool {
        let ok = self.is_host(&self.cur.clone());
        if !ok {
            if self.live(&self.cur.clone()) {
                self.err("not_host", &format!("Only the host can {what}"));
            } else {
                self.err("not_in_room", "You are not in a room");
            }
        }
        ok
    }

    fn approve(&mut self, p: &[u8]) {
        let Ok(a) = pb::Id::decode(p) else { return self.err("invalid_payload", "Invalid approve join payload") };
        if a.id.is_empty() {
            return self.err("missing_user_id", "User ID is required");
        }
        if !self.need_host("approve join requests") {
            return;
        }
        let Some(i) = self.pending.iter().position(|q| q.id == a.id) else { return self.err("join_request_not_found", "Join request not found") };
        if self.members.len() >= MAX_MEMBERS {
            return self.err("room_full", &format!("This party is full ({MAX_MEMBERS} of {MAX_MEMBERS})"));
        }
        let q = self.pending.remove(i);
        self.members.push(Mem { id: q.id.clone(), name: q.name.clone(), avatar: q.avatar.clone(), connected: true, since: 0, seq: 0, off_sync: false, last_sync: None, status: 0, status_reason: String::new(), last_react: i64::MIN / 2 });
        let state = self.live_state(self.now);
        self.one(&q.id, "join_approved", &w::Session { room_code: String::new(), user_id: q.id.clone(), session_token: q.id.clone(), state: Some(state) });
        self.put(To::AllBut(q.id.clone()), "user_joined", &pb::User { user_id: q.id.clone(), username: q.name.clone(), avatar_url: q.avatar });
        // Closing the app and joining again looks like a new identity with the old one still waiting out its grace.
        let stale: Vec<String> = self.members.iter().filter(|m| !m.connected && m.id != q.id && m.name == q.name).map(|m| m.id.clone()).collect();
        for id in stale {
            self.expire(&id);
        }
    }

    fn reject(&mut self, p: &[u8]) {
        let Ok(a) = pb::Id::decode(p) else { return self.err("invalid_payload", "Invalid reject join payload") };
        if a.id.is_empty() {
            return self.err("missing_user_id", "User ID is required");
        }
        if !self.need_host("reject join requests") {
            return;
        }
        let Some(i) = self.pending.iter().position(|q| q.id == a.id) else { return self.err("join_request_not_found", "Join request not found") };
        let q = self.pending.remove(i);
        let mut reason = clean(&a.reason, 200);
        if reason.is_empty() {
            reason = "Join request rejected by host".into();
        }
        self.one(&q.id, "join_rejected", &pb::Id { id: reason, reason: String::new() });
    }

    fn kick(&mut self, p: &[u8]) {
        let Ok(k) = pb::Id::decode(p) else { return self.err("invalid_payload", "Invalid kick user payload") };
        if k.id.is_empty() {
            return self.err("missing_user_id", "User ID is required");
        }
        if !self.need_host("kick users") {
            return;
        }
        if k.id == self.cur {
            return self.err("cannot_kick_self", "You cannot kick yourself");
        }
        let Some(m) = self.mem(&k.id) else { return self.err("user_not_found", "User not found in room") };
        let (was_live, name) = (m.connected, m.name.clone());
        let mut reason = clean(&k.reason, 200);
        if reason.is_empty() {
            reason = "You have been kicked from the room".into();
        }
        if was_live {
            self.one(&k.id, "kicked", &pb::Id { id: reason, reason: String::new() });
        }
        self.members.retain(|m| m.id != k.id);
        self.feats.remove(&k.id);
        if self.owner == k.id {
            self.owner.clear();
        }
        self.all("user_left", &pb::User { user_id: k.id, username: name, avatar_url: String::new() });
    }

    fn transfer(&mut self, p: &[u8]) {
        let Ok(t) = pb::Id::decode(p) else { return self.err("invalid_payload", "Invalid transfer host payload") };
        if t.id.is_empty() {
            return self.err("missing_user_id", "New host user ID is required");
        }
        if !self.need_host("transfer ownership") {
            return;
        }
        if t.id == self.cur {
            return self.err("cannot_transfer_to_self", "You are already the host");
        }
        if !self.live(&t.id) {
            return self.err("user_not_found", "Target user not found in room");
        }
        self.owner.clear();
        let c = self.assign_host(Some(t.id));
        self.deliver(c, None);
    }

    fn validate_track(&mut self, p: &mut w::Action) -> bool {
        let Some(cur) = &self.track else { return true };
        if p.track_id.is_empty() {
            p.track_id = cur.id.clone();
        } else if p.track_id != cur.id {
            self.err("stale_track", "Playback action targets a stale track");
            return false;
        }
        true
    }

    fn playback(&mut self, raw: &[u8]) {
        let me = self.cur.clone();
        let now = self.now;
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        let Ok(mut p) = w::Action::decode(raw) else { return self.err("invalid_payload", "Invalid playback action payload") };
        if p.action.is_empty() {
            return self.err("missing_action", "Action is required");
        }
        p.queue_title = clean(&p.queue_title, 200);
        if p.host_sequence > 0 {
            // Observations sampled before a newer action must not overwrite it.
            let m = self.mem_mut(&me).unwrap();
            if p.host_sequence <= m.seq {
                return self.err("stale_action", "Playback action is older than one already applied");
            }
            m.seq = p.host_sequence;
        }
        let mut flows = false;
        match p.action.as_str() {
            "play" => {
                if self.track.is_none() {
                    return self.err("no_track", "Cannot play without a track");
                }
                if p.position < 0 {
                    return self.err("invalid_position", "Position cannot be negative");
                }
                if !self.validate_track(&mut p) {
                    return;
                }
                p.position = clamp_pos(compensate(p.position, p.captured_at_server_time, now));
                (self.playing, self.position, self.last_update) = (true, p.position, now);
            }
            "pause" | "seek" => {
                if p.position < 0 {
                    return self.err("invalid_position", "Position cannot be negative");
                }
                if !self.validate_track(&mut p) {
                    return;
                }
                if p.action == "seek" && self.playing {
                    p.position = compensate(p.position, p.captured_at_server_time, now);
                }
                p.position = clamp_pos(p.position);
                if p.action == "pause" {
                    self.playing = false;
                }
                (self.position, self.last_update) = (p.position, now);
            }
            "change_track" => {
                let Some(ti) = p.track_info.as_mut() else { return self.err("missing_track_info", "Track info is required for track change") };
                if !track_ok(ti) {
                    return self.err("invalid_track_info", "Track must have ID and title");
                }
                let ti = ti.clone();
                // Everyone's player advances at the end of a song, so the same change arrives from each member.
                if self.track.as_ref().is_some_and(|c| c.id == ti.id) && now - self.changed_at < DUPLICATE_CHANGE_MS {
                    return;
                }
                self.changed_at = now;
                // An empty replacement queue needs the explicit flag; protobuf cannot tell it from an omitted one.
                let mut queue = advance_queue(&self.queue, &ti.id);
                let mut title = None;
                if !p.queue.is_empty() || p.replace_queue {
                    queue = sanitize_queue(&p.queue);
                    title = Some(p.queue_title.clone());
                }
                if queue_bytes(&queue) > MAX_QUEUE_BYTES {
                    return self.err("queue_too_large", "Queue is too large");
                }
                // The announcer's player ran on into this song and is already at `position`.
                flows = p.insert_next;
                let into = if flows { clamp_pos(compensate(p.position, p.captured_at_server_time, now)) } else { 0 };
                if let Some(t) = title {
                    self.queue_title = t;
                }
                self.queue = queue;
                p.track_id = ti.id.clone();
                (self.track, self.position, self.playing, self.last_update, p.position) = (Some(ti), 0, true, now - into, 0);
            }
            "skip_next" => {
                if self.queue.is_empty() {
                    return;
                }
                self.changed_at = now;
                // Rewritten as change_track so every client takes the one transition path.
                let next = self.queue.remove(0);
                p = w::Action { action: "change_track".into(), track_id: next.id.clone(), track_info: Some(next.clone()), ..Default::default() };
                (self.track, self.position, self.playing, self.last_update) = (Some(next), 0, true, now);
            }
            "skip_prev" => {
                // ponytail: no history is kept, so previous restarts the track; add a history list if wanted.
                let Some(cur) = &self.track else { return };
                p = w::Action { action: "seek".into(), track_id: cur.id.clone(), ..Default::default() };
                (self.position, self.last_update) = (0, now);
            }
            "queue_add" => {
                let Some(ti) = p.track_info.as_mut() else { return self.err("missing_track_info", "Track info is required for queue add") };
                if !track_ok(ti) {
                    return self.err("invalid_track_info", "Track must have ID and title");
                }
                let ti = ti.clone();
                if self.queue.len() >= MAX_QUEUE {
                    return self.err("queue_full", "Queue is full");
                }
                if self.track.as_ref().is_some_and(|c| c.id == ti.id) || self.queue.iter().any(|t| t.id == ti.id) {
                    return self.err("duplicate_track", "Track is already playing or queued");
                }
                let mut queue = self.queue.clone();
                if p.insert_next {
                    queue.insert(0, ti);
                } else {
                    queue.push(ti);
                }
                if queue_bytes(&queue) > MAX_QUEUE_BYTES {
                    return self.err("queue_too_large", "Queue is too large");
                }
                self.queue = queue;
                if self.track.is_none() {
                    self.changed_at = now;
                    let start = self.queue.remove(0);
                    (self.track, self.position, self.playing, self.last_update) = (Some(start.clone()), 0, true, now);
                    p = w::Action { action: "change_track".into(), track_id: start.id.clone(), track_info: Some(start), ..Default::default() };
                }
            }
            "queue_remove" => {
                if p.track_id.is_empty() {
                    return self.err("missing_track_id", "Track ID is required for queue remove");
                }
                self.queue.retain(|t| t.id != p.track_id);
            }
            "queue_clear" => self.queue.clear(),
            "sync_queue" => {
                let queue = sanitize_queue(&p.queue);
                if queue_bytes(&queue) > MAX_QUEUE_BYTES {
                    return self.err("queue_too_large", "Queue is too large");
                }
                (self.queue, self.queue_title) = (queue, p.queue_title.clone());
            }
            "update_track" => {
                // Metadata correction (a duration learned after loading) that keeps position and play state.
                let Some(ti) = p.track_info.as_mut().and_then(|t| track_ok(t).then(|| t.clone())) else { return self.err("invalid_track_info", "Track info is required") };
                if self.track.as_ref().is_none_or(|c| c.id != ti.id) {
                    return self.err("stale_track", "Track update targets a stale track");
                }
                p.track_id = ti.id.clone();
                p.position = self.position_at(now);
                self.track = Some(ti);
            }
            "set_modes" => self.modes = p.modes,
            "set_volume" => {
                if !(0.0..=1.0).contains(&p.volume) {
                    return self.err("invalid_volume", "Volume must be between 0 and 1");
                }
                self.volume = p.volume;
            }
            other => return self.err("unknown_action", &format!("Unknown action: {other}")),
        }
        if matches!(p.action.as_str(), "change_track" | "queue_add" | "queue_remove" | "queue_clear" | "sync_queue") {
            p.queue = self.queue.clone();
        }
        self.revision += 1;
        p.revision = self.revision;
        if p.action == "change_track" {
            self.track_rev = p.revision;
        }
        // Clients take a new song as starting at `server_time`, which for one under way is in the past.
        p.server_time = if flows { self.last_update } else { now };
        let (mut holding, mut released) = (None, false);
        match p.action.as_str() {
            "change_track" => {
                for m in &mut self.members {
                    if m.connected {
                        m.status = 1;
                        m.status_reason.clear();
                    }
                }
                let waited = self.waiting.take().is_some();
                // An older client is already playing its own change, so there is nothing to hold for. Nor when the song before
                // it ran out: whoever still has to load this one joins where it is by then.
                if flows {
                    released = waited;
                } else if self.has(&me, "start_gate") {
                    let held: BTreeSet<String> = self.members.iter().filter(|m| m.connected && (self.has(&m.id, "start_gate") || m.id != self.host)).map(|m| m.id.clone()).collect();
                    self.waiting = Some(held);
                    // A clock that starts in the future stays at zero until then.
                    self.last_update = now + START_WAIT_MS;
                    self.wait_until = now + START_WAIT_MS;
                    holding = Some(self.still_loading());
                }
            }
            "play" | "pause" | "seek" => released = self.waiting.take().is_some(),
            _ => {}
        }
        // The position is already compensated; forwarding the capture time would invite clients to compensate twice.
        p.captured_at_server_time = 0;
        p.host_sequence = 0;
        p.origin_user_id = me;
        p.queue_title = self.queue_title.clone();
        let only = match p.action.as_str() {
            "update_track" => Some("update_track"),
            "set_modes" => Some("modes"),
            _ => None,
        };
        let bytes = env("sync_playback", p.encode_to_vec(), 0);
        match only {
            None => self.out.push((To::All, bytes)),
            Some(f) => {
                let to: Vec<String> = self.connected().into_iter().filter(|id| self.has(id, f)).collect();
                self.out.extend(to.into_iter().map(|id| (To::One(id), bytes.clone())));
            }
        }
        if let Some(waiting_for) = holding {
            self.all("buffer_wait", &pb::BufferWait { track_id: p.track_id.clone(), waiting_for });
        }
        if released {
            self.all("buffer_complete", &pb::Id { id: p.track_id, reason: String::new() });
        }
    }

    /// Ends the hold and starts the song for everyone.
    fn start_song(&mut self) {
        self.waiting = None;
        let Some(id) = self.track.as_ref().map(|t| t.id.clone()) else { return };
        self.last_update = self.now;
        for action in ["seek", "play"] {
            let a = w::Action { action: action.into(), track_id: id.clone(), server_time: self.now, revision: self.revision, ..Default::default() };
            self.put(To::All, "sync_playback", &a);
        }
        self.all("buffer_complete", &pb::Id { id, reason: String::new() });
    }

    /// Ends the hold paused without starting playback (e.g. every member is sitting out).
    fn pause_waiting(&mut self) {
        self.waiting = None;
        self.playing = false;
        self.position = 0;
        self.last_update = self.now;
        let Some(id) = self.track.as_ref().map(|t| t.id.clone()) else { return };
        let a = w::Action { action: "pause".into(), track_id: id.clone(), server_time: self.now, revision: self.revision, ..Default::default() };
        self.put(To::All, "sync_playback", &a);
        self.all("buffer_complete", &pb::Id { id, reason: String::new() });
    }

    fn buffer_ready(&mut self, p: &[u8]) {
        let Ok(b) = w::BufferReady::decode(p) else { return self.err("invalid_payload", "Invalid buffer ready payload") };
        if b.track_id.is_empty() {
            return self.err("missing_track_id", "Track ID is required");
        }
        let me = self.cur.clone();
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        let Some(cur) = self.track.as_ref().map(|t| t.id.clone()).filter(|c| *c == b.track_id && (b.track_revision == 0 || b.track_revision == self.track_rev)) else {
            return self.err("stale_track", "Buffer readiness targets a stale track");
        };
        let status_changed = {
            let m = self.mem_mut(&me).unwrap();
            let ch = m.status != 0 || !m.status_reason.is_empty();
            m.status = 0;
            m.status_reason.clear();
            ch
        };
        if status_changed {
            self.broadcast_member_status(&me, &cur, 0, String::new());
        }
        if let Some(wait) = &mut self.waiting {
            wait.remove(&me);
            let left = self.still_loading();
            if left.is_empty() {
                return self.start_song();
            }
            return self.all("buffer_wait", &pb::BufferWait { track_id: cur, waiting_for: left });
        }
        let (pos, rev) = (self.position_at(self.now), self.revision);
        let act = |action: &str| w::Action { action: action.into(), track_id: cur.clone(), position: pos, server_time: self.now, revision: rev, ..Default::default() };
        let (seek, state) = (act("seek"), act(if self.playing { "play" } else { "pause" }));
        self.one(&me, "sync_playback", &seek);
        self.one(&me, "sync_playback", &state);
        self.reply("buffer_complete", &pb::Id { id: cur, reason: String::new() });
    }

    fn track_status(&mut self, p: &[u8]) {
        let Ok(ts) = w::TrackStatus::decode(p) else { return self.err("invalid_payload", "Invalid track status payload") };
        let me = self.cur.clone();
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        if ts.track_id.is_empty() {
            return self.err("missing_track_id", "Track ID is required");
        }
        if ts.status > 3 {
            return self.err("invalid_status", "Invalid track status");
        }
        let Some(cur) = self.track.as_ref().map(|t| t.id.clone()).filter(|c| *c == ts.track_id && (ts.track_revision == 0 || ts.track_revision == self.track_rev)) else {
            return self.err("stale_track", "Track status targets a stale track");
        };
        let reason = clean(&ts.reason, 200);
        {
            let m = self.mem_mut(&me).unwrap();
            m.status = ts.status;
            m.status_reason = reason.clone();
            if ts.status == 3 {
                m.off_sync = false;
            }
        }
        self.broadcast_member_status(&me, &cur, ts.status, reason);
        match ts.status {
            2 if self.waiting.is_some() => {
                self.wait_until = self.wait_until.max(self.changed_at + MATCH_WAIT_MS);
                self.last_update = self.last_update.max(self.wait_until);
            }
            3 => self.advance_start_gate(Some(&me)),
            _ => {}
        }
    }

    fn react(&mut self, p: &[u8]) {
        let Ok(r) = w::Reaction::decode(p) else { return self.err("invalid_payload", "Invalid reaction payload") };
        let me = self.cur.clone();
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        if !REACTIONS.contains(&r.emoji.as_str()) {
            return self.err("invalid_reaction", "Unsupported reaction");
        }
        let now = self.now;
        {
            let m = self.mem_mut(&me).unwrap();
            if now - m.last_react < REACT_COOLDOWN_MS {
                if self.has(&me, "request_id") && self.req != 0 {
                    self.err("rate_limited", "Slow down");
                }
                return;
            }
            m.last_react = now;
        }
        let msg = w::Reaction { user_id: me, emoji: r.emoji };
        let to: Vec<String> = self.connected().into_iter().filter(|id| self.has(id, "reactions")).collect();
        for id in to {
            self.one(&id, "reaction", &msg);
        }
    }

    fn allow_sync(&mut self, id: &str) -> bool {
        let now = self.now;
        let Some(m) = self.mem_mut(id) else { return false };
        if m.last_sync.is_some_and(|t| now - t < SYNC_INTERVAL_MS) {
            return false;
        }
        m.last_sync = Some(now);
        true
    }

    fn request_sync(&mut self) {
        let me = self.cur.clone();
        if !self.live(&me) {
            return self.err("not_in_room", "You are not in a room");
        }
        if !self.allow_sync(&me) {
            if self.has(&me, "request_id") {
                self.err("sync_rate_limited", &format!("Retry after {SYNC_INTERVAL_MS} ms"));
            }
            return;
        }
        let s = self.snapshot(self.now);
        self.reply("sync_state", &s);
    }

    fn ping(&mut self, payload: &[u8]) {
        let Ok(p) = w::Ping::decode(payload) else { return self.err("invalid_payload", "Invalid ping payload") };
        let me = self.cur.clone();
        let now = self.now;
        let mut pong = w::Pong { client_time: p.client_time, server_receive_time: now, server_send_time: now, sequence: p.sequence, ..Default::default() };
        let (mut notify, mut snapshot) = (None, false);
        if self.live(&me) && (p.has_position || p.has_state_hash) {
            let sitting_out = self.mem(&me).is_some_and(|m| m.status == 3);
            if p.has_position && !sitting_out && self.track.as_ref().is_some_and(|t| t.id == p.track_id) {
                let at = if p.position_captured_at_server_time > 0 { p.position_captured_at_server_time } else { now };
                // Samples far from the server clock come from an uncalibrated client; ones from before the last action describe an old timeline.
                let age = now - at;
                if at >= self.last_update && age.abs() <= MAX_DRIFT_SKEW_MS {
                    pong.drift_valid = true;
                    pong.drift_ms = p.position - self.position_at(at);
                    let in_sync = pong.drift_ms.abs() <= MAX_IN_SYNC_MS;
                    let m = self.mem_mut(&me).unwrap();
                    if std::mem::replace(&mut m.off_sync, !in_sync) == in_sync {
                        notify = Some(pb::MemberSync { user_id: me.clone(), in_sync, drift_ms: pong.drift_ms });
                    }
                }
            }
            if p.has_state_hash && p.state_hash != state_hash(&self.track, &self.queue) {
                pong.state_mismatch = true;
                snapshot = self.allow_sync(&me);
            }
        }
        self.reply("pong", &pong);
        if let Some(n) = notify {
            self.all("member_sync", &n);
        }
        if snapshot {
            let s = self.snapshot(now);
            self.one(&me, "sync_state", &s);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn avatars_are_google_pictures_or_shipped_bytes() {
        assert_eq!(super::avatar("bytes://avatar/0123abcd.png"), "bytes://avatar/0123abcd.png");
        for bad in ["bytes://avatar/../x.png", "bytes://avatar/.png", "bytes://avatar/zz.png", "http://yt3.ggpht.com/a", "https://evil.example/a"] {
            assert_eq!(super::avatar(bad), "", "{bad}");
        }
    }

    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    const T0: i64 = 1_000_000;

    fn frame(kind: &str, m: &impl Message) -> Vec<u8> {
        env(kind, m.encode_to_vec(), 0)
    }

    fn track(id: &str) -> pb::TrackInfo {
        pb::TrackInfo { id: id.into(), title: format!("Song {id}"), artist: "Artist".into(), duration: 200_000, ..Default::default() }
    }

    fn act(a: &str) -> w::Action {
        w::Action { action: a.into(), ..Default::default() }
    }

    fn change(id: &str) -> w::Action {
        w::Action { track_info: Some(track(id)), ..act("change_track") }
    }

    /// What `who` receives from `out`, resolved the way a transport would.
    fn inbox(e: &Engine, out: &Out, who: &str) -> Vec<(String, Vec<u8>)> {
        let live = e.connected();
        out.iter()
            .filter(|(to, _)| match to {
                To::One(i) => i == who,
                To::All => live.iter().any(|l| l == who),
                To::AllBut(x) => x != who && live.iter().any(|l| l == who),
            })
            .map(|(_, b)| {
                let env = w::Envelope::decode(b.as_slice()).unwrap();
                (env.r#type, env.payload)
            })
            .collect()
    }

    fn kinds(e: &Engine, out: &Out, who: &str) -> Vec<String> {
        inbox(e, out, who).into_iter().map(|m| m.0).collect()
    }

    fn get<M: Message + Default>(e: &Engine, out: &Out, who: &str, kind: &str) -> M {
        let (_, p) = inbox(e, out, who).into_iter().find(|m| m.0 == kind).unwrap_or_else(|| panic!("{who} got no {kind}: {:?}", kinds(e, out, who)));
        M::decode(p.as_slice()).unwrap()
    }

    fn err_code(e: &Engine, out: &Out, who: &str) -> String {
        get::<pb::Error>(e, out, who, "error").code
    }

    /// A room with host "h" and the given guests already let in.
    fn room(guests: &[&str]) -> Engine {
        let (mut e, out) = Engine::new("h", "Host", "", T0);
        assert_eq!(get::<pb::Session>(&e, &out, "h", "room_created").user_id, "h");
        for g in guests {
            e.handle(g, &frame("join_room", &pb::Join { username: format!("name-{g}"), ..Default::default() }), T0);
            let out = e.handle("h", &frame("approve_join", &pb::Id { id: g.to_string(), ..Default::default() }), T0);
            assert!(kinds(&e, &out, g).contains(&"join_approved".to_string()));
        }
        e
    }

    fn caps(e: &mut Engine, who: &str, features: &[&str]) -> Out {
        let c = pb::Capabilities { supports_protobuf: true, supports_compression: true, client_version: "t".into(), features: features.iter().map(|f| f.to_string()).collect() };
        e.handle(who, &frame("client_capabilities", &c), T0)
    }

    fn do_act(e: &mut Engine, who: &str, a: w::Action, now: i64) -> Out {
        e.handle(who, &frame("playback_action", &a), now)
    }

    #[test]
    fn a_new_profile_reaches_everyone_and_the_roster() {
        let mut e = room(&["g"]);
        let new = pb::User { username: "New".into(), avatar_url: "bytes://avatar/ab12.png".into(), ..Default::default() };
        let out = e.handle("g", &frame("profile", &new), T0);
        for who in ["h", "g"] {
            let u: pb::User = get(&e, &out, who, "profile");
            assert_eq!((u.user_id.as_str(), u.username.as_str(), u.avatar_url.as_str()), ("g", "New", "bytes://avatar/ab12.png"));
        }
        assert!(e.state().users.iter().any(|u| u.user_id == "g" && u.username == "New" && u.avatar_url == new.avatar_url));
        assert!(e.handle("g", &frame("profile", &new), T0).is_empty(), "unchanged");
    }

    #[test]
    fn create_join_approve() {
        let (mut e, _) = Engine::new("h", "Host", "", T0);
        let out = e.handle("g", &frame("join_room", &pb::Join { username: "Guest".into(), avatar_url: "https://evil.example/a".into(), ..Default::default() }), T0);
        let pending: pb::JoinPending = get(&e, &out, "g", "join_pending");
        assert_eq!((pending.host_name.as_str(), pending.position, pending.host_away), ("Host", 1, false));
        let req: pb::User = get(&e, &out, "h", "join_request");
        assert_eq!((req.user_id.as_str(), req.username.as_str(), req.avatar_url.as_str()), ("g", "Guest", ""));
        // Not a member yet.
        let out = e.handle("g", &frame("request_sync", &pb::Id::default()), T0);
        assert_eq!(err_code(&e, &out, "g"), "not_in_room");

        let out = e.handle("h", &frame("approve_join", &pb::Id { id: "g".into(), ..Default::default() }), T0);
        let ok: pb::Session = get(&e, &out, "g", "join_approved");
        assert_eq!(ok.user_id, "g");
        let st = ok.state.unwrap();
        assert_eq!(st.host_id, "h");
        assert_eq!(st.users.iter().map(|u| (u.user_id.as_str(), u.is_host, u.is_connected)).collect::<Vec<_>>(), [("h", true, true), ("g", false, true)]);
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_joined").user_id, "g");
        assert!(!kinds(&e, &out, "g").contains(&"user_joined".to_string()));
    }

    #[test]
    fn guests_cannot_approve_and_unknown_requests_fail() {
        let mut e = room(&["g"]);
        e.handle("x", &frame("join_room", &pb::Join { username: "X".into(), ..Default::default() }), T0);
        let out = e.handle("g", &frame("approve_join", &pb::Id { id: "x".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "g"), "not_host");
        let out = e.handle("h", &frame("approve_join", &pb::Id { id: "nobody".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "join_request_not_found");
        let out = e.handle("h", &frame("kick_user", &pb::Id { id: "h".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "cannot_kick_self");
    }

    #[test]
    fn reject_join() {
        let mut e = room(&[]);
        e.handle("g", &frame("join_room", &pb::Join { username: "Guest".into(), ..Default::default() }), T0);
        let out = e.handle("h", &frame("reject_join", &pb::Id { id: "g".into(), reason: String::new() }), T0);
        assert_eq!(get::<pb::Id>(&e, &out, "g", "join_rejected").id, "Join request rejected by host");
        let out = e.handle("h", &frame("approve_join", &pb::Id { id: "g".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "join_request_not_found");
        // They may ask again.
        let out = e.handle("g", &frame("join_room", &pb::Join { username: "Guest".into(), ..Default::default() }), T0);
        assert!(kinds(&e, &out, "h").contains(&"join_request".to_string()));
    }

    #[test]
    fn cancelled_request_reaches_host() {
        let mut e = room(&[]);
        e.handle("g", &frame("join_room", &pb::Join { username: "Guest".into(), ..Default::default() }), T0);
        let out = e.handle("g", &frame("leave_room", &pb::Id::default()), T0);
        assert_eq!(get::<pb::User>(&e, &out, "h", "join_cancelled").user_id, "g");
        e.handle("g2", &frame("join_room", &pb::Join { username: "G2".into(), ..Default::default() }), T0);
        let out = e.disconnected("g2", T0);
        assert_eq!(get::<pb::User>(&e, &out, "h", "join_cancelled").user_id, "g2");
    }

    #[test]
    fn room_is_capped_at_eight() {
        let ids: Vec<String> = (1..8).map(|i| format!("g{i}")).collect();
        let mut e = room(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        let out = e.handle("late", &frame("join_room", &pb::Join { username: "Late".into(), ..Default::default() }), T0);
        let err: pb::Error = get(&e, &out, "late", "error");
        assert_eq!((err.code.as_str(), err.message.as_str()), ("room_full", "This party is full (8 of 8)"));
    }

    #[test]
    fn kick_removes_and_silences() {
        let mut e = room(&["g", "k"]);
        let out = e.handle("h", &frame("kick_user", &pb::Id { id: "k".into(), reason: "bye".into() }), T0);
        assert_eq!(get::<pb::Id>(&e, &out, "k", "kicked").id, "bye");
        assert_eq!(get::<pb::User>(&e, &out, "g", "user_left").user_id, "k");
        assert_eq!(kinds(&e, &out, "k"), ["kicked"]);
        // Later broadcasts do not reach them, and they cannot act.
        let out = do_act(&mut e, "h", change("a"), T0);
        assert!(kinds(&e, &out, "k").is_empty());
        assert!(kinds(&e, &out, "g").contains(&"sync_playback".to_string()));
        let out = do_act(&mut e, "k", act("pause"), T0);
        assert_eq!(err_code(&e, &out, "k"), "not_in_room");
        // A guest cannot kick.
        let out = e.handle("g", &frame("kick_user", &pb::Id { id: "h".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "g"), "not_host");
    }

    #[test]
    fn playback_fan_out_and_revisions() {
        let mut e = room(&["g"]);
        let out = do_act(&mut e, "h", w::Action { queue: vec![track("b")], ..change("a") }, T0 + 10);
        for who in ["h", "g"] {
            let a: pb::PlaybackAction = get(&e, &out, who, "sync_playback");
            assert_eq!((a.action.as_str(), a.track_id.as_str(), a.revision, a.origin_user_id.as_str(), a.server_time), ("change_track", "a", 1, "h", T0 + 10));
            assert_eq!(a.queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b"]);
        }
        // A guest's pause is fanned out too, with the next revision; the capture time is not forwarded.
        let out = do_act(&mut e, "g", w::Action { position: 5_000, captured_at_server_time: T0 + 50, ..act("pause") }, T0 + 100);
        let a: pb::PlaybackAction = get(&e, &out, "h", "sync_playback");
        assert_eq!((a.action.as_str(), a.position, a.revision, a.origin_user_id.as_str(), a.captured_at_server_time), ("pause", 5_000, 2, "g", 0));
        // play: the position is advanced by the transit time (now - captured).
        let out = do_act(&mut e, "h", w::Action { position: 5_000, captured_at_server_time: T0 + 200, ..act("play") }, T0 + 260);
        assert_eq!(get::<pb::PlaybackAction>(&e, &out, "g", "sync_playback").position, 5_060);
        // The room's state follows.
        let st = e.state();
        assert_eq!((st.is_playing, st.position, st.last_update), (true, 5_060, T0 + 260));
    }

    #[test]
    fn playback_errors() {
        let mut e = room(&["g"]);
        let out = do_act(&mut e, "h", w::Action { position: 5, ..act("play") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "no_track");
        do_act(&mut e, "h", change("a"), T0);
        let out = do_act(&mut e, "h", w::Action { track_id: "zzz".into(), ..act("pause") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "stale_track");
        let out = do_act(&mut e, "h", w::Action { position: -1, ..act("seek") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "invalid_position");
        let out = do_act(&mut e, "h", act("dance"), T0);
        assert_eq!(err_code(&e, &out, "h"), "unknown_action");
        let out = do_act(&mut e, "h", w::Action { volume: 3.0, ..act("set_volume") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "invalid_volume");
        let out = do_act(&mut e, "h", act(""), T0);
        assert_eq!(err_code(&e, &out, "h"), "missing_action");
    }

    #[test]
    fn host_sequence_drops_stale_observations() {
        let mut e = room(&[]);
        do_act(&mut e, "h", change("a"), T0);
        let out = do_act(&mut e, "h", w::Action { host_sequence: 5, ..act("pause") }, T0);
        assert!(kinds(&e, &out, "h").contains(&"sync_playback".to_string()));
        let out = do_act(&mut e, "h", w::Action { host_sequence: 5, ..act("play") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "stale_action");
        let out = do_act(&mut e, "h", w::Action { host_sequence: 6, ..act("play") }, T0);
        assert!(kinds(&e, &out, "h").contains(&"sync_playback".to_string()));
    }

    #[test]
    fn queue_edits_and_skips() {
        let mut e = room(&["g"]);
        // Adding to an empty room starts it as a change_track.
        let out = do_act(&mut e, "g", w::Action { track_info: Some(track("a")), ..act("queue_add") }, T0);
        assert_eq!(get::<pb::PlaybackAction>(&e, &out, "h", "sync_playback").action, "change_track");
        do_act(&mut e, "h", w::Action { track_info: Some(track("b")), ..act("queue_add") }, T0);
        do_act(&mut e, "h", w::Action { track_info: Some(track("c")), insert_next: true, ..act("queue_add") }, T0);
        assert_eq!(e.state().queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["c", "b"]);
        let out = do_act(&mut e, "h", w::Action { track_info: Some(track("b")), ..act("queue_add") }, T0);
        assert_eq!(err_code(&e, &out, "h"), "duplicate_track");
        do_act(&mut e, "h", w::Action { track_id: "b".into(), ..act("queue_remove") }, T0);
        let out = do_act(&mut e, "h", act("skip_next"), T0 + 5);
        let a: pb::PlaybackAction = get(&e, &out, "g", "sync_playback");
        assert_eq!((a.action.as_str(), a.track_id.as_str(), a.queue.len()), ("change_track", "c", 0));
        assert_eq!(e.state().current_track.unwrap().id, "c");
        // skip_prev restarts.
        let out = do_act(&mut e, "h", act("skip_prev"), T0 + 6);
        assert_eq!(get::<pb::PlaybackAction>(&e, &out, "g", "sync_playback").action, "seek");
        // A change_track to the playing song a moment later is a duplicate and ignored.
        do_act(&mut e, "h", change("d"), T0 + 10);
        assert!(do_act(&mut e, "g", change("d"), T0 + 1000).is_empty());
        assert!(!do_act(&mut e, "g", change("d"), T0 + 6000).is_empty());
        do_act(&mut e, "h", w::Action { queue: vec![track("x")], ..act("sync_queue") }, T0);
        do_act(&mut e, "h", act("queue_clear"), T0);
        assert!(e.state().queue.is_empty());
    }

    #[test]
    fn modes_only_to_clients_that_speak_them() {
        let mut e = room(&["g", "old"]);
        caps(&mut e, "h", &["modes"]);
        caps(&mut e, "g", &["modes"]);
        let out = do_act(&mut e, "h", w::Action { modes: 13, ..act("set_modes") }, T0);
        assert_eq!(get::<pb::PlaybackAction>(&e, &out, "g", "sync_playback").modes, 13);
        assert!(kinds(&e, &out, "old").is_empty());
        assert_eq!(e.state().modes, 13);
    }

    #[test]
    fn start_gate_holds_until_everyone_loaded() {
        let mut e = room(&["g"]);
        let out = caps(&mut e, "h", &["start_gate", "modes", "bogus"]);
        let sc: w::ServerCaps = get(&e, &out, "h", "server_capabilities");
        assert_eq!(sc.features, ["start_gate", "modes"]);
        caps(&mut e, "g", &["start_gate"]);
        let out = do_act(&mut e, "h", change("a"), T0);
        let wait: pb::BufferWait = get(&e, &out, "g", "buffer_wait");
        assert_eq!((wait.track_id.as_str(), wait.waiting_for.clone()), ("a", vec!["g".to_string(), "h".to_string()]));
        // The clock is held in the future.
        assert_eq!(e.state().last_update, T0 + 5_000);

        let out = e.handle("h", &frame("buffer_ready", &w::BufferReady { track_id: "a".into(), track_revision: 1 }), T0 + 1000);
        assert_eq!(get::<pb::BufferWait>(&e, &out, "g", "buffer_wait").waiting_for, ["g"]);
        // A stale readiness is refused.
        let out = e.handle("g", &frame("buffer_ready", &w::BufferReady { track_id: "old".into(), track_revision: 0 }), T0 + 1000);
        assert_eq!(err_code(&e, &out, "g"), "stale_track");
        let out = e.handle("g", &frame("buffer_ready", &w::BufferReady { track_id: "a".into(), track_revision: 1 }), T0 + 2000);
        let acts: Vec<pb::PlaybackAction> = inbox(&e, &out, "h").into_iter().filter(|m| m.0 == "sync_playback").map(|m| pb::PlaybackAction::decode(m.1.as_slice()).unwrap()).collect();
        assert_eq!(acts.iter().map(|a| (a.action.as_str(), a.server_time, a.origin_user_id.as_str())).collect::<Vec<_>>(), [("seek", T0 + 2000, ""), ("play", T0 + 2000, "")]);
        assert_eq!(get::<pb::Id>(&e, &out, "g", "buffer_complete").id, "a");
        assert_eq!(e.state().last_update, T0 + 2000);
    }

    #[test]
    fn a_room_goes_on_from_what_another_device_kept() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate"]);
        caps(&mut e, "g", &["start_gate"]);
        e.handle("p", &frame("join_room", &pb::Join { username: "p".into(), ..Default::default() }), T0);
        do_act(&mut e, "h", change("a"), T0);
        let before = e.state();
        // The other device's clock is a minute ahead.
        let mut n = Engine::unpack("h", &e.pack(), 60_000, T0 + 60_100).unwrap();
        assert_eq!((n.connected(), n.revision, n.track_rev), (e.connected(), e.revision, e.track_rev));
        assert_eq!((n.state().current_track, n.state().queue), (before.current_track, before.queue));
        // Still held for the guest, who can answer, and the applicant can still be let in.
        assert_eq!((n.waiting.clone(), n.wait_until), (e.waiting.clone(), e.wait_until + 60_000));
        assert!(n.has("g", "start_gate"));
        let out = n.handle("h", &frame("approve_join", &pb::Id { id: "p".into(), reason: String::new() }), T0 + 60_200);
        assert!(kinds(&n, &out, "p").contains(&"join_approved".to_string()));
        assert!(Engine::unpack("h", b"junk", 0, T0).is_none());
    }

    #[test]
    fn a_song_that_runs_on_is_not_held() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate"]);
        caps(&mut e, "g", &["start_gate"]);
        do_act(&mut e, "h", change("a"), T0);
        // Still held from the last change: that ends too. The host was 300 ms in, 40 ms ago.
        let on = w::Action { insert_next: true, position: 300, captured_at_server_time: T0 + 960, ..change("b") };
        let out = do_act(&mut e, "h", on, T0 + 1000);
        assert_eq!(kinds(&e, &out, "g"), ["sync_playback", "buffer_complete"]);
        let a: pb::PlaybackAction = get(&e, &out, "g", "sync_playback");
        assert_eq!((a.action.as_str(), a.position, a.server_time), ("change_track", 0, T0 + 660));
        assert!(e.tick(T0 + 7_000).is_empty(), "no go-ahead, which would send everyone back to the start");
        // A guest who had to load it is told where the song is by then, and nobody else hears of it.
        let out = e.handle("g", &frame("buffer_ready", &w::BufferReady { track_id: "b".into(), track_revision: 0 }), T0 + 3000);
        let acts: Vec<_> = inbox(&e, &out, "g").into_iter().filter(|m| m.0 == "sync_playback").map(|m| pb::PlaybackAction::decode(m.1.as_slice()).unwrap()).collect();
        assert_eq!(acts.iter().map(|a| (a.action.as_str(), a.position)).collect::<Vec<_>>(), [("seek", 2340), ("play", 2340)]);
        assert!(!kinds(&e, &out, "h").contains(&"sync_playback".to_string()));
        // The same change from a guest's player a moment later is still a duplicate.
        assert!(do_act(&mut e, "g", change("b"), T0 + 3500).is_empty());
    }

    #[test]
    fn start_gate_times_out_and_pause_releases() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate"]);
        caps(&mut e, "g", &["start_gate"]);
        do_act(&mut e, "h", change("a"), T0);
        assert!(e.tick(T0 + 4_999).is_empty());
        let out = e.tick(T0 + 5_000);
        assert_eq!(kinds(&e, &out, "g"), ["sync_playback", "sync_playback", "buffer_complete"]);
        assert!(e.tick(T0 + 6_000).is_empty());
        // Acting on the song overrides the hold.
        do_act(&mut e, "h", change("b"), T0 + 10_000);
        let out = do_act(&mut e, "h", act("pause"), T0 + 10_100);
        assert_eq!(kinds(&e, &out, "g"), ["sync_playback", "buffer_complete"]);
        assert!(e.tick(T0 + 20_000).is_empty());
    }

    #[test]
    fn buffer_ready_without_a_hold_resyncs_that_member() {
        let mut e = room(&["g"]);
        do_act(&mut e, "h", change("a"), T0);
        let out = e.handle("g", &frame("buffer_ready", &w::BufferReady { track_id: "a".into(), track_revision: 0 }), T0 + 3000);
        let acts: Vec<_> = inbox(&e, &out, "g").into_iter().filter(|m| m.0 == "sync_playback").map(|m| pb::PlaybackAction::decode(m.1.as_slice()).unwrap()).collect();
        assert_eq!(acts.iter().map(|a| (a.action.as_str(), a.position)).collect::<Vec<_>>(), [("seek", 3000), ("play", 3000)]);
        assert!(kinds(&e, &out, "h").is_empty());
    }

    #[test]
    fn request_sync_and_rate_limit() {
        let mut e = room(&["g"]);
        do_act(&mut e, "h", change("a"), T0);
        let out = e.handle("g", &frame("request_sync", &pb::Id::default()), T0 + 2000);
        let s: pb::SyncState = get(&e, &out, "g", "sync_state");
        assert_eq!((s.current_track.unwrap().id, s.is_playing, s.position, s.last_update), ("a".to_string(), true, 2000, T0 + 2000));
        assert!(e.handle("g", &frame("request_sync", &pb::Id::default()), T0 + 2500).is_empty());
        assert!(!e.handle("g", &frame("request_sync", &pb::Id::default()), T0 + 3000).is_empty());
    }

    #[test]
    fn ping_pong_time_drift_and_canary() {
        let mut e = room(&["g"]);
        do_act(&mut e, "h", w::Action { queue: vec![track("b")], ..change("a") }, T0);
        let ping = |p: w::Ping| frame("ping", &p);
        let out = e.handle("g", &ping(w::Ping { client_time: 77, sequence: 3, ..Default::default() }), T0 + 40);
        let pong: pb::Pong = get(&e, &out, "g", "pong");
        assert_eq!((pong.client_time, pong.server_receive_time, pong.server_send_time), (77, T0 + 40, T0 + 40));
        // Four seconds behind the room: flagged to everyone once.
        let late = w::Ping { client_time: 1, has_position: true, track_id: "a".into(), position: 2000, position_captured_at_server_time: T0 + 6_000, ..Default::default() };
        let out = e.handle("g", &ping(late.clone()), T0 + 6_000);
        let w_pong: w::Pong = get(&e, &out, "g", "pong");
        assert_eq!((w_pong.drift_valid, w_pong.drift_ms), (true, -4000));
        let ms: pb::MemberSync = get(&e, &out, "h", "member_sync");
        assert_eq!((ms.user_id.as_str(), ms.in_sync, ms.drift_ms), ("g", false, -4000));
        let out = e.handle("g", &ping(late), T0 + 6_000);
        assert!(!kinds(&e, &out, "h").contains(&"member_sync".to_string()));
        // Back in step: told again.
        let ok = w::Ping { has_position: true, track_id: "a".into(), position: 7000, position_captured_at_server_time: T0 + 7_000, ..Default::default() };
        let out = e.handle("g", &ping(ok), T0 + 7_000);
        assert!(get::<pb::MemberSync>(&e, &out, "h", "member_sync").in_sync);
        // A wrong state hash gets a snapshot; the right one does not.
        let bad = w::Ping { has_state_hash: true, state_hash: 1, ..Default::default() };
        let out = e.handle("g", &ping(bad), T0 + 9_000);
        assert!(get::<w::Pong>(&e, &out, "g", "pong").state_mismatch);
        assert_eq!(get::<pb::SyncState>(&e, &out, "g", "sync_state").queue.len(), 1);
        let good = w::Ping { has_state_hash: true, state_hash: state_hash(&e.track, &e.queue), ..Default::default() };
        let out = e.handle("g", &ping(good), T0 + 12_000);
        assert!(!get::<w::Pong>(&e, &out, "g", "pong").state_mismatch);
    }

    #[test]
    fn crc_matches_the_known_check_value() {
        let t = Some(pb::TrackInfo { id: "123456789".into(), ..Default::default() });
        // crc32("123456789\n\n") computed by the reference implementation (zlib).
        let mut z = flate2::Crc::new();
        z.update(b"123456789\n");
        assert_eq!(state_hash(&t, &[]), z.sum());
    }

    #[test]
    fn disconnect_then_reconnect_within_grace() {
        let mut e = room(&["g"]);
        do_act(&mut e, "h", change("a"), T0);
        let out = e.disconnected("g", T0 + 1000);
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_disconnected").user_id, "g");
        assert_eq!(e.connected(), ["h"]);
        assert!(!e.state().users[1].is_connected);
        // Broadcasts skip them while away.
        let out = do_act(&mut e, "h", act("pause"), T0 + 2000);
        assert!(kinds(&e, &out, "g").is_empty());

        let out = e.handle("g", &frame("reconnect", &pb::Id { id: "g".into(), ..Default::default() }), T0 + 60_000);
        let r: pb::Reconnected = get(&e, &out, "g", "reconnected");
        assert_eq!((r.user_id.as_str(), r.is_host), ("g", false));
        let st = r.state.unwrap();
        assert_eq!((st.current_track.unwrap().id, st.is_playing, st.users[1].is_connected), ("a".to_string(), false, true));
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_reconnected").user_id, "g");
        // Back on the list, tick finds nothing to expire.
        assert!(e.tick(T0 + 200_000).is_empty());
        // join_room from a known id takes the same path.
        let out = e.handle("h", &frame("join_room", &pb::Join { username: "x".into(), ..Default::default() }), T0);
        assert!(get::<pb::Reconnected>(&e, &out, "h", "reconnected").is_host);
    }

    #[test]
    fn grace_expiry_and_unknown_sessions() {
        let mut e = room(&["g", "k"]);
        e.disconnected("g", T0);
        assert!(e.tick(T0 + 90_000).is_empty());
        let out = e.tick(T0 + 90_001);
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_left").user_id, "g");
        assert_eq!(e.state().users.len(), 2);
        let out = e.handle("g", &frame("reconnect", &pb::Id { id: "g".into(), ..Default::default() }), T0 + 100_000);
        assert_eq!(err_code(&e, &out, "g"), "session_not_found");
        // Past grace but not yet swept: expired.
        e.disconnected("k", T0 + 100_000);
        let out = e.handle("k", &frame("reconnect", &pb::Id::default()), T0 + 200_000);
        assert_eq!(err_code(&e, &out, "k"), "session_expired");
    }

    #[test]
    fn rejoining_under_a_new_identity_drops_the_stale_one() {
        let mut e = room(&["g"]);
        e.disconnected("g", T0);
        e.handle("g2", &frame("join_room", &pb::Join { username: "name-g".into(), ..Default::default() }), T0 + 1000);
        let out = e.handle("h", &frame("approve_join", &pb::Id { id: "g2".into(), ..Default::default() }), T0 + 1000);
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_left").user_id, "g");
        assert_eq!(e.state().users.iter().map(|u| u.user_id.as_str()).collect::<Vec<_>>(), ["h", "g2"]);
    }

    #[test]
    fn transfer_host() {
        let mut e = room(&["g"]);
        let out = e.handle("g", &frame("transfer_host", &pb::Id { id: "h".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "g"), "not_host");
        let out = e.handle("h", &frame("transfer_host", &pb::Id { id: "h".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "cannot_transfer_to_self");
        let out = e.handle("h", &frame("transfer_host", &pb::Id { id: "zz".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "user_not_found");
        e.handle("p", &frame("join_room", &pb::Join { username: "P".into(), ..Default::default() }), T0);
        let out = e.handle("h", &frame("transfer_host", &pb::Id { id: "g".into(), ..Default::default() }), T0);
        for who in ["h", "g"] {
            let c: pb::User = get(&e, &out, who, "host_changed");
            assert_eq!((c.user_id.as_str(), c.username.as_str()), ("g", "name-g"));
        }
        // The new host is told about the request waiting.
        assert_eq!(get::<pb::User>(&e, &out, "g", "join_request").user_id, "p");
        assert_eq!(e.host_id(), "g");
        assert!(e.state().users.iter().find(|u| u.user_id == "g").unwrap().is_host);
        let out = e.handle("h", &frame("kick_user", &pb::Id { id: "g".into(), ..Default::default() }), T0);
        assert_eq!(err_code(&e, &out, "h"), "not_host");
        // Guest leaving keeps the room; the old host leaving too.
        assert!(!e.ended());
    }

    #[test]
    fn host_leaving_ends_the_room() {
        let mut e = room(&["g"]);
        e.handle("p", &frame("join_room", &pb::Join { username: "P".into(), ..Default::default() }), T0);
        let out = e.handle("h", &frame("leave_room", &pb::Id::default()), T0);
        assert!(e.ended());
        assert_eq!(get::<pb::Id>(&e, &out, "g", "kicked").id, "The host ended the party");
        assert_eq!(kinds(&e, &out, "p"), ["join_rejected"]);
        let out = e.handle("g", &frame("request_sync", &pb::Id::default()), T0);
        assert_eq!(err_code(&e, &out, "g"), "room_not_found");
    }

    #[test]
    fn guest_leaving_tells_the_room() {
        let mut e = room(&["g"]);
        let out = e.handle("g", &frame("leave_room", &pb::Id::default()), T0);
        assert_eq!(get::<pb::User>(&e, &out, "h", "user_left").username, "name-g");
        assert!(!e.ended());
    }

    #[test]
    fn host_failover_and_reclaim() {
        let mut e = room(&["g", "a"]);
        e.disconnected("h", T0);
        // A request while the host is away waits and says so.
        let out = e.handle("p", &frame("join_room", &pb::Join { username: "P".into(), ..Default::default() }), T0 + 1000);
        assert!(get::<pb::JoinPending>(&e, &out, "p", "join_pending").host_away);
        assert!(e.tick(T0 + 29_999).is_empty());
        let out = e.tick(T0 + 30_000);
        assert_eq!(get::<pb::User>(&e, &out, "g", "host_changed").user_id, "a");
        assert_eq!(get::<pb::User>(&e, &out, "a", "join_request").user_id, "p");
        let out = e.handle("h", &frame("reconnect", &pb::Id::default()), T0 + 40_000);
        let r: pb::Reconnected = get(&e, &out, "h", "reconnected");
        assert!(r.is_host);
        assert_eq!(get::<pb::User>(&e, &out, "g", "host_changed").user_id, "h");
        assert_eq!(e.host_id(), "h");
    }

    #[test]
    fn from_state_round_trip() {
        let mut e = room(&["g"]);
        do_act(&mut e, "h", w::Action { queue: vec![track("b")], ..change("a") }, T0);
        do_act(&mut e, "h", w::Action { modes: 5, ..act("set_modes") }, T0);
        let st = e.state();
        let (mut n, out) = Engine::from_state("g", st.clone(), T0 + 10_000);
        assert!(out.is_empty());
        assert_eq!(n.host_id(), "g");
        assert_eq!(n.connected(), ["g"]);
        let back = n.state();
        assert_eq!((back.current_track.clone().unwrap().id, back.queue.len(), back.modes, back.users.len()), ("a".to_string(), 1, 5, 2));
        assert_eq!(back.users.iter().map(|u| (u.user_id.as_str(), u.is_host, u.is_connected)).collect::<Vec<_>>(), [("h", false, false), ("g", true, true)]);
        // The old host comes back as an ordinary member and is handed the room's song.
        let out = n.handle("h", &frame("reconnect", &pb::Id::default()), T0 + 20_000);
        let r: pb::Reconnected = get(&n, &out, "h", "reconnected");
        assert!(!r.is_host);
        let s = r.state.unwrap();
        assert_eq!((s.host_id.as_str(), s.current_track.unwrap().id.as_str(), s.position), ("g", "a", 20_000));
        assert_eq!(get::<pb::User>(&n, &out, "g", "user_reconnected").user_id, "h");
        // The new host drives playback.
        let out = do_act(&mut n, "g", act("pause"), T0 + 21_000);
        assert!(kinds(&n, &out, "h").contains(&"sync_playback".to_string()));
        // Members that never return expire like any other.
        let (mut m, _) = Engine::from_state("g", st, T0);
        let out = m.tick(T0 + 90_001);
        assert_eq!(get::<pb::User>(&m, &out, "g", "user_left").user_id, "h");
    }

    #[test]
    fn compressed_frames_and_garbage() {
        let mut e = room(&["g"]);
        let mut z = GzEncoder::new(vec![], Compression::default());
        z.write_all(&w::Action { volume: 0.5, ..act("set_volume") }.encode_to_vec()).unwrap();
        let f = w::Envelope { r#type: "playback_action".into(), payload: z.finish().unwrap(), compressed: true, request_id: 0 }.encode_to_vec();
        let out = e.handle("h", &f, T0);
        assert_eq!(get::<pb::PlaybackAction>(&e, &out, "g", "sync_playback").action, "set_volume");
        let bad = w::Envelope { r#type: "playback_action".into(), payload: vec![1, 2, 3], compressed: true, request_id: 0 }.encode_to_vec();
        let out = e.handle("h", &bad, T0);
        assert_eq!(err_code(&e, &out, "h"), "message_too_large");
        let out = e.handle("h", &[0xff, 0xff], T0);
        assert_eq!(err_code(&e, &out, "h"), "invalid_message");
        let out = e.handle("h", &frame("suggest_track", &pb::Id::default()), T0);
        assert_eq!(err_code(&e, &out, "h"), "unknown_message_type");
    }

    #[test]
    fn request_ids_are_echoed_and_silent_commands_acked() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["request_id"]);
        let f = |kind: &str, m: &dyn Fn() -> Vec<u8>| w::Envelope { r#type: kind.into(), payload: m(), compressed: false, request_id: 9 }.encode_to_vec();
        let out = e.handle("h", &f("playback_action", &|| w::Action { position: -4, ..act("seek") }.encode_to_vec()), T0);
        assert_eq!(w::Envelope::decode(out[0].1.as_slice()).unwrap().request_id, 9);
        let out = e.handle("h", &f("leave_room_noop", &|| vec![]), T0);
        assert_eq!(w::Envelope::decode(out[0].1.as_slice()).unwrap().request_id, 9);
        // A command that succeeds without a reply is acknowledged: a pending request cancelled.
        e.handle("p", &frame("join_room", &pb::Join { username: "P".into(), ..Default::default() }), T0);
        caps(&mut e, "p", &["request_id"]);
        let out = e.handle("p", &f("leave_room", &|| vec![]), T0);
        assert_eq!(kinds(&e, &out, "p"), ["ack"]);
    }

    #[test]
    fn decoders_in_party_accept_everything_sent() {
        // Every payload a client decodes, from one room's traffic, decodes with party.rs's own types.
        let mut e = room(&["g"]);
        caps(&mut e, "g", &["start_gate", "modes"]);
        let mut seen: Vec<(String, Vec<u8>)> = vec![];
        let out = e.disconnected("g", T0);
        seen.extend(inbox(&e, &out, "h"));
        let out = do_act(&mut e, "h", w::Action { queue: vec![track("b")], ..change("a") }, T0);
        seen.extend(inbox(&e, &out, "h"));
        let out = e.handle("g", &frame("reconnect", &pb::Id::default()), T0);
        seen.extend(inbox(&e, &out, "g"));
        seen.extend(inbox(&e, &out, "h"));
        for (kind, p) in seen {
            match kind.as_str() {
                "sync_playback" => assert_eq!(pb::PlaybackAction::decode(p.as_slice()).unwrap().action, "change_track"),
                "reconnected" => assert_eq!(pb::Reconnected::decode(p.as_slice()).unwrap().state.unwrap().users.len(), 2),
                "user_disconnected" | "user_reconnected" | "host_changed" => assert!(!pb::User::decode(p.as_slice()).unwrap().user_id.is_empty()),
                other => panic!("unexpected {other}"),
            }
        }
    }

    #[test]
    fn reactions_validate_allowlist_and_cooldown() {
        let mut e = room(&["g", "plain"]);
        caps(&mut e, "h", &["reactions"]);
        caps(&mut e, "g", &["reactions"]);
        let out = e.handle("g", &frame("react", &w::Reaction { user_id: "spoof".into(), emoji: "🔥".into() }), T0);
        let r: pb::Reaction = get(&e, &out, "h", "reaction");
        assert_eq!((r.user_id.as_str(), r.emoji.as_str()), ("g", "🔥"));
        assert!(!kinds(&e, &out, "plain").contains(&"reaction".to_string()));
        // Cooldown (800ms) drops rapid follow-up.
        assert!(e.handle("g", &frame("react", &w::Reaction { user_id: String::new(), emoji: "❤️".into() }), T0 + 799).is_empty());
        let out = e.handle("g", &frame("react", &w::Reaction { user_id: String::new(), emoji: "❤️".into() }), T0 + 800);
        assert_eq!(get::<pb::Reaction>(&e, &out, "h", "reaction").emoji, "❤️");
        // Disallowed emoji is rejected.
        let out = e.handle("g", &frame("react", &w::Reaction { user_id: String::new(), emoji: "🥳".into() }), T0 + 2_000);
        assert_eq!(err_code(&e, &out, "g"), "invalid_reaction");
    }

    #[test]
    fn matching_extends_start_gate_to_12s() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate", "member_status"]);
        caps(&mut e, "g", &["start_gate", "member_status"]);
        do_act(&mut e, "h", change("a"), T0);
        let out = e.handle("g", &frame("track_status", &w::TrackStatus { track_id: "a".into(), status: 2, ..Default::default() }), T0 + 1_000);
        assert_eq!(get::<pb::TrackStatus>(&e, &out, "h", "member_status").status, 2);
        // Past 5s (START_WAIT_MS) still held until 12s (MATCH_WAIT_MS).
        assert!(e.tick(T0 + 5_000).is_empty());
        assert!(e.tick(T0 + 11_999).is_empty());
        let out = e.tick(T0 + 12_000);
        assert_eq!(kinds(&e, &out, "g"), ["sync_playback", "sync_playback", "buffer_complete"]);
    }

    #[test]
    fn sitting_out_releases_start_gate_and_skips_drift() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate", "member_status"]);
        caps(&mut e, "g", &["start_gate", "member_status"]);
        do_act(&mut e, "h", change("a"), T0);
        e.handle("h", &frame("buffer_ready", &w::BufferReady { track_id: "a".into(), track_revision: 1 }), T0 + 200);
        let out = e.handle("g", &frame("track_status", &w::TrackStatus { track_id: "a".into(), status: 3, reason: "no stream".into(), ..Default::default() }), T0 + 500);
        assert_eq!(get::<pb::TrackStatus>(&e, &out, "h", "member_status").status, 3);
        assert!(kinds(&e, &out, "h").contains(&"buffer_complete".to_string()));
        assert!(e.state().is_playing);
        // Drift ping while sitting out does not flag off_sync.
        let late = w::Ping { has_position: true, track_id: "a".into(), position: 0, position_captured_at_server_time: T0 + 6_000, ..Default::default() };
        let out = e.handle("g", &frame("ping", &late), T0 + 6_000);
        assert!(!get::<w::Pong>(&e, &out, "g", "pong").drift_valid);
        assert!(!kinds(&e, &out, "h").contains(&"member_sync".to_string()));

        // If everyone sits out on the next track, start gate pauses without starting.
        do_act(&mut e, "h", change("b"), T0 + 10_000);
        e.handle("h", &frame("track_status", &w::TrackStatus { track_id: "b".into(), status: 3, ..Default::default() }), T0 + 10_100);
        let out = e.handle("g", &frame("track_status", &w::TrackStatus { track_id: "b".into(), status: 3, ..Default::default() }), T0 + 10_200);
        assert!(kinds(&e, &out, "h").contains(&"buffer_complete".to_string()));
        assert!(!e.state().is_playing);
    }

    #[test]
    fn disconnect_releases_start_gate_immediately() {
        let mut e = room(&["g"]);
        caps(&mut e, "h", &["start_gate"]);
        caps(&mut e, "g", &["start_gate"]);
        do_act(&mut e, "h", change("a"), T0);
        e.handle("h", &frame("buffer_ready", &w::BufferReady { track_id: "a".into(), track_revision: 1 }), T0 + 200);
        let out = e.disconnected("g", T0 + 300);
        assert!(kinds(&e, &out, "h").contains(&"buffer_complete".to_string()));
        assert!(e.state().is_playing);
    }
}
