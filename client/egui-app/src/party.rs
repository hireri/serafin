//! Listening parties: end-to-end encrypted rooms that the host's app runs (room_engine.rs) over a dumb relay
//! (party_net.rs). A worker thread owns the connection and the room clock; the UI thread sends messages (protobuf
//! envelopes) and applies what arrives once per frame. Everyone's player goes out as playback actions, a guest's player
//! follows them. Positions and times on the wire are milliseconds.

use crate::app::App;
use crate::data::Track;
use crate::party_bubbles as bubbles;
use crate::gfx::*;
use eframe::egui::{self, pos2, vec2, Align2, Context, Id, Key, Modifiers, Rect};
use prost::Message;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The party server (desktop/party-server): a relay that only forwards sealed frames.
/// SERAFIN_PARTY_SERVER overrides it for a local or test server.
const SERVER: &str = "wss://party.aveline.fish/ws";

pub(crate) fn server() -> String {
    std::env::var("SERAFIN_PARTY_SERVER").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SERVER.into())
}
const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encodes a 16-byte (128-bit) party invite secret as 22 base64url characters (no padding).
pub(crate) fn encode_invite(b: &[u8; 16]) -> String {
    let mut out = String::with_capacity(22);
    for c in b[..15].chunks_exact(3) {
        let v = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(B64URL[((v >> 18) & 63) as usize] as char);
        out.push(B64URL[((v >> 12) & 63) as usize] as char);
        out.push(B64URL[((v >> 6) & 63) as usize] as char);
        out.push(B64URL[(v & 63) as usize] as char);
    }
    out.push(B64URL[(b[15] >> 2) as usize] as char);
    out.push(B64URL[((b[15] & 3) << 4) as usize] as char);
    out
}

/// Decodes a 22-char base64url (16-byte) or legacy 64-char hex (32-byte) party invite secret.
pub(crate) fn decode_invite(s: &str) -> Option<Vec<u8>> {
    if s.len() == 22 {
        let val = |c: u8| match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        };
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(16);
        for c in b[..20].chunks_exact(4) {
            let v = ((val(c[0])? as u32) << 18) | ((val(c[1])? as u32) << 12) | ((val(c[2])? as u32) << 6) | (val(c[3])? as u32);
            out.push((v >> 16) as u8);
            out.push((v >> 8) as u8);
            out.push(v as u8);
        }
        let (a, z) = (val(b[20])?, val(b[21])?);
        if z & 0x0f != 0 {
            return None;
        }
        out.push((a << 2) | (z >> 4));
        return Some(out);
    }
    if s.len() == 64 {
        return crate::sync::unhex(&s.to_ascii_lowercase());
    }
    None
}

/// Pulls a 22-char base64url (or legacy 64-hex) party invite out of a bare code, invite link, or `serafin://join/` URI.
pub(crate) fn parse_invite(s: &str) -> Option<String> {
    let c = s.trim().rsplit(['#', '/']).next()?;
    if c.len() == 22 && decode_invite(c).is_some() {
        Some(c.to_string())
    } else if c.len() == 64 {
        crate::sync::parse_code(c)
    } else {
        None
    }
}

/// The link that opens an invite: the server's page sends it on to the app.
pub(crate) fn invite_url(invite: &str) -> String {
    let s = server().replacen("wss://", "https://", 1).replacen("ws://", "http://", 1);
    format!("{}/join#{invite}", s.strip_suffix("/ws").unwrap_or(&s))
}

/// An invite link opened on this device (Android deep link or desktop URI), until the UI joins it.
static PENDING: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn set_pending_invite(uri: &str) {
    *PENDING.lock().unwrap() = parse_invite(uri);
}

/// In (or joining) a party with the stand-in option on; read by the stream workers.
static FALLBACK: AtomicBool = AtomicBool::new(false);

pub fn fallback() -> bool {
    FALLBACK.load(Ordering::Relaxed)
}
/// How many can be in a party; the host's room enforces the same limit.
pub const MAX: i32 = 8;
/// A playing listener only seeks when this far off; smaller drift is left alone.
const HARD_SYNC_MS: i64 = 2000;
/// A guest this close to the room is left alone, so songs run into each other undisturbed.
const LOOSE_SYNC_MS: i64 = 5000;
/// How often a playing guest checks that it still is that close.
const GUEST_CHECK: Duration = Duration::from_secs(4);
/// How long a guest may be on another song than the room: more than `LOOSE_SYNC_MS`, as songs end that far apart.
const SONG_GRACE: Duration = Duration::from_secs(8);
/// How long a guest's own song end waits for the host's before the guest announces it.
const END_GRACE: Duration = Duration::from_secs(10);
/// How often a playing listener compares itself with the room.
const DRIFT_CHECK: Duration = Duration::from_secs(1);
/// The host is never pulled to the room: past this much drift it moves the room to its own playhead instead.
const HOST_DRIFT_MS: i64 = 500;
/// How long our song or queue may differ from the room's before it counts; our own changes take a round trip to echo.
const OFF_GRACE: Duration = Duration::from_secs(3);
/// Upcoming songs shared with the room.
const QUEUE_MAX: usize = 50;
/// Longest a new song stays held if the room's go-ahead never arrives; the room gives up waiting sooner.
const START_TIMEOUT: Duration = Duration::from_secs(8);
const MATCH_START_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const REACTIONS: [&str; 6] = ["🔥", "❤️", "👀", "👏", "☢️", "❌"];
pub(crate) const REACTION_LIFETIME: f32 = 2.2;
const REACT_COOLDOWN: Duration = Duration::from_millis(800);

/// Wire types (the Listen Together protobuf shapes the room engine speaks); only the fields we read or write.
pub(crate) mod pb {
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    pub struct Envelope {
        #[prost(string, tag = "1")]
        pub r#type: String,
        #[prost(bytes = "vec", tag = "2")]
        pub payload: Vec<u8>,
        #[prost(bool, tag = "3")]
        pub compressed: bool,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Capabilities {
        #[prost(bool, tag = "1")]
        pub supports_protobuf: bool,
        #[prost(bool, tag = "2")]
        pub supports_compression: bool,
        #[prost(string, tag = "3")]
        pub client_version: String,
        #[prost(string, repeated, tag = "4")]
        pub features: Vec<String>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct TrackInfo {
        #[prost(string, tag = "1")]
        pub id: String,
        #[prost(string, tag = "2")]
        pub title: String,
        #[prost(string, tag = "3")]
        pub artist: String,
        #[prost(string, tag = "4")]
        pub album: String,
        #[prost(int64, tag = "5")]
        pub duration: i64,
        #[prost(string, tag = "6")]
        pub thumbnail: String,
        #[prost(string, tag = "7")]
        pub suggested_by: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct UserInfo {
        #[prost(string, tag = "1")]
        pub user_id: String,
        #[prost(string, tag = "2")]
        pub username: String,
        #[prost(bool, tag = "3")]
        pub is_host: bool,
        #[prost(bool, tag = "4")]
        pub is_connected: bool,
        #[prost(string, tag = "5")]
        pub avatar_url: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct RoomState {
        #[prost(string, tag = "1")]
        pub room_code: String,
        #[prost(string, tag = "2")]
        pub host_id: String,
        #[prost(message, repeated, tag = "3")]
        pub users: Vec<UserInfo>,
        #[prost(message, optional, tag = "4")]
        pub current_track: Option<TrackInfo>,
        #[prost(bool, tag = "5")]
        pub is_playing: bool,
        #[prost(int64, tag = "6")]
        pub position: i64,
        #[prost(int64, tag = "7")]
        pub last_update: i64,
        #[prost(message, repeated, tag = "9")]
        pub queue: Vec<TrackInfo>,
        #[prost(uint32, tag = "12")]
        pub modes: u32,
    }

    /// create_room (username), and the shape of join_room.
    #[derive(Clone, PartialEq, Message)]
    pub struct Join {
        #[prost(string, tag = "1")]
        pub room_code: String,
        #[prost(string, tag = "2")]
        pub username: String,
        #[prost(string, tag = "3")]
        pub avatar_url: String,
    }

    /// Any payload that is one id plus an optional reason: approve/reject join, kick, buffer_ready/complete,
    /// approve/reject suggestion, reconnect, join_rejected/kicked (reason in field 1 there).
    #[derive(Clone, PartialEq, Message)]
    pub struct Id {
        #[prost(string, tag = "1")]
        pub id: String,
        #[prost(string, tag = "2")]
        pub reason: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct PlaybackAction {
        #[prost(string, tag = "1")]
        pub action: String,
        #[prost(string, tag = "2")]
        pub track_id: String,
        #[prost(int64, tag = "3")]
        pub position: i64,
        #[prost(message, optional, tag = "4")]
        pub track_info: Option<TrackInfo>,
        #[prost(bool, tag = "5")]
        pub insert_next: bool,
        #[prost(message, repeated, tag = "6")]
        pub queue: Vec<TrackInfo>,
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
        /// change_track: replace the upcoming queue even when it is empty.
        #[prost(bool, tag = "12")]
        pub replace_queue: bool,
        /// Who caused a broadcast; our own come back too and are already applied.
        #[prost(string, tag = "13")]
        pub origin_user_id: String,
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
    }

    /// Sent while the host has yet to answer a join request.
    #[derive(Clone, PartialEq, Message)]
    pub struct JoinPending {
        #[prost(string, tag = "1")]
        pub host_name: String,
        #[prost(uint32, tag = "2")]
        pub position: u32,
        #[prost(bool, tag = "3")]
        pub host_away: bool,
        #[prost(string, tag = "4")]
        pub host_avatar_url: String,
    }

    /// A listener fell out of step with the room, or got back in.
    #[derive(Clone, PartialEq, Message)]
    pub struct MemberSync {
        #[prost(string, tag = "1")]
        pub user_id: String,
        #[prost(bool, tag = "2")]
        pub in_sync: bool,
        #[prost(int64, tag = "3")]
        pub drift_ms: i64,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Pong {
        #[prost(int64, tag = "1")]
        pub client_time: i64,
        #[prost(int64, tag = "2")]
        pub server_receive_time: i64,
        #[prost(int64, tag = "3")]
        pub server_send_time: i64,
    }

    /// room_created, join_approved, reconnected (the last puts `state` at 3 and `is_host` at 4).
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

    /// join_request, user_joined/left/reconnected/disconnected, host_changed: (user id, name); the first two add a picture.
    #[derive(Clone, PartialEq, Message)]
    pub struct User {
        #[prost(string, tag = "1")]
        pub user_id: String,
        #[prost(string, tag = "2")]
        pub username: String,
        #[prost(string, tag = "3")]
        pub avatar_url: String,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct BufferWait {
        #[prost(string, tag = "1")]
        pub track_id: String,
        #[prost(string, repeated, tag = "2")]
        pub waiting_for: Vec<String>,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct SyncState {
        #[prost(message, optional, tag = "1")]
        pub current_track: Option<TrackInfo>,
        #[prost(bool, tag = "2")]
        pub is_playing: bool,
        #[prost(int64, tag = "3")]
        pub position: i64,
        #[prost(int64, tag = "4")]
        pub last_update: i64,
        #[prost(message, repeated, tag = "5")]
        pub queue: Vec<TrackInfo>,
        #[prost(uint32, tag = "9")]
        pub modes: u32,
    }

    #[derive(Clone, PartialEq, Message)]
    pub struct Error {
        #[prost(string, tag = "1")]
        pub code: String,
        #[prost(string, tag = "2")]
        pub message: String,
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

    pub fn track(t: &crate::data::Track, vid: &str) -> TrackInfo {
        let thumb = match t.thumbnail.as_deref() {
            Some(u) if u.starts_with("file://") => crate::downloads::remote_cover(t).unwrap_or_default(),
            Some(u) => u.to_string(),
            None => String::new(),
        };
        TrackInfo {
            id: vid.into(),
            title: t.title.clone(),
            artist: t.artists.join(", "),
            album: t.album.clone().unwrap_or_default(),
            // Upstream sends 3 minutes when the length is unknown.
            duration: t.duration_sec.filter(|d| *d > 0).map_or(180_000, |d| d as i64 * 1000),
            thumbnail: crate::room_engine::thumbnail(&thumb),
            suggested_by: t.added_by.clone(),
        }
    }

    pub fn to_track(t: &TrackInfo) -> crate::data::Track {
        let id = if crate::room_engine::valid_track_id(&t.id) { t.id.clone() } else { String::new() };
        let thumb = crate::room_engine::thumbnail(&t.thumbnail);
        crate::data::Track {
            id,
            title: t.title.clone(),
            artists: t.artist.split(", ").filter(|a| !a.is_empty()).map(String::from).collect(),
            album: Some(t.album.clone()).filter(|a| !a.is_empty()),
            duration_sec: Some((t.duration / 1000) as u32).filter(|d| *d > 0),
            thumbnail: Some(thumb).filter(|u| !u.is_empty()),
            source: "youtube".into(),
            added_by: t.suggested_by.clone(),
            ..Default::default()
        }
    }
}

/// Milliseconds on a monotonic clock; pings carry it and pongs echo it back.
pub(crate) fn mono_ms() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64 + 1
}

/// Our playhead as the UI last saw it, sent with each ping.
#[derive(Clone, Default)]
pub(crate) struct Report {
    pub(crate) track: String,
    pub(crate) pos_ms: i64,
}

/// Offset from our monotonic clock to the room's (the host's), smoothed over pongs.
#[derive(Default)]
pub(crate) struct Clock {
    offset: Option<f64>,
    best_rtt: i64,
}

impl Clock {
    pub(crate) fn pong(&mut self, p: &pb::Pong) {
        let got = mono_ms();
        if p.client_time <= 0 || p.client_time > got || got - p.client_time > 60_000 || p.server_receive_time <= 0 || p.server_send_time < p.server_receive_time {
            return;
        }
        let rtt = (got - p.client_time - (p.server_send_time - p.server_receive_time)).max(0);
        let sample = p.server_send_time as f64 + rtt as f64 / 2. - got as f64;
        if self.offset.is_none() || rtt < self.best_rtt {
            self.best_rtt = rtt;
        }
        // Samples near the best round trip are trusted more; a slow one barely moves the estimate.
        let w = if rtt <= self.best_rtt + 50 { 0.25 } else { 0.05 };
        self.offset = Some(self.offset.map_or(sample, |o| o + w * (sample - o)));
    }

    pub(crate) fn now(&self) -> Option<i64> {
        self.offset.map(|o| (mono_ms() as f64 + o) as i64)
    }

    /// Where a room position taken at server time `at` has got to by now.
    /// None while that can't be told: it is moving and the room's clock is not known (yet).
    fn position_at(&self, pos: i64, at: i64, playing: bool) -> Option<i64> {
        if playing && at > 0 {
            self.now().map(|now| pos + (now - at).max(0))
        } else {
            Some(pos)
        }
    }
}

fn encode(kind: &str, payload: Option<&dyn MessageBytes>) -> Vec<u8> {
    pb::Envelope { r#type: kind.into(), payload: payload.map(|p| p.bytes()).unwrap_or_default(), compressed: false }.encode_to_vec()
}

/// Object-safe `encode_to_vec`, so `send` can take any payload.
trait MessageBytes {
    fn bytes(&self) -> Vec<u8>;
}

impl<M: Message> MessageBytes for M {
    fn bytes(&self) -> Vec<u8> {
        self.encode_to_vec()
    }
}

pub(crate) enum In {
    Msg(String, Vec<u8>),
    /// The connection dropped; the worker is retrying.
    Lost,
    /// Host: the room is on the relay (again). A guest hears `reconnected` from the host instead.
    Back,
    /// The worker gave up.
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberStatus {
    Ready = 0,
    Loading = 1,
    Matching = 2,
    SittingOut = 3,
}

impl MemberStatus {
    pub(crate) fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Loading,
            2 => Self::Matching,
            3 => Self::SittingOut,
            _ => Self::Ready,
        }
    }
}

#[derive(Clone)]
pub struct ActiveReaction {
    pub user_id: String,
    pub emoji: String,
    pub started: Instant,
    pub seed: f32,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub host: bool,
    pub connected: bool,
}

pub struct Room {
    pub code: String,
    pub me: String,
    /// Keeps the room: approves joins and removes listeners. Everyone controls playback, but the host's player is what the
    /// others are kept in step with.
    pub host_id: String,
    pub members: Vec<Member>,
    /// Join requests waiting on the host: (user id, name, picture).
    pub requests: Vec<(String, String, String)>,
    /// Listeners still loading the current song.
    pub waiting: Vec<String>,
    /// Listeners the server says are out of step: (user id, milliseconds ahead, negative when behind).
    pub drifting: Vec<(String, i64)>,
    /// Per-member status for the current track: (status, optional reason).
    pub member_status: HashMap<String, (MemberStatus, String)>,
}

impl Room {
    pub fn is_host(&self) -> bool {
        !self.me.is_empty() && self.me == self.host_id
    }

    fn from_state(code: String, me: String, s: Option<&pb::RoomState>) -> Room {
        let (host_id, members) = s.map_or_else(Default::default, |s| {
            (
                s.host_id.clone(),
                s.users.iter().map(|u| Member { id: u.user_id.clone(), name: u.username.clone(), avatar: crate::room_engine::avatar(&u.avatar_url), host: u.is_host, connected: u.is_connected }).collect(),
            )
        });
        Room { code, me, host_id, members, requests: vec![], waiting: vec![], drifting: vec![], member_status: HashMap::new() }
    }
}

/// Where the room says playback should be, for us to reach once the stream loads.
struct Target {
    id: String,
    playing: bool,
    pos: i64,
    at: i64,
}

/// What the room last heard from us (or what we last took from it): changes to the player beyond this are ours to announce.
#[derive(Clone, Default, PartialEq)]
struct Sent {
    vid: String,
    playing: bool,
    seeks: u32,
    ends: u32,
    queue: Vec<String>,
}

/// What a guest does with a change that came from a song running out. The host leads those, so ours is held back.
#[derive(Debug, PartialEq)]
enum End {
    /// Give the host's change time to arrive.
    Wait,
    /// The queue ran out (or one song repeats): nothing to tell.
    Quiet,
    /// Nobody else announced it, or we have done something since: it is ours to send.
    Announce,
}

/// `held` is the player as it was just after the song ran out, and how long ago that was.
fn natural_end(last: &Sent, now: &Sent, held: Option<(&Sent, Duration)>) -> End {
    match held {
        _ if now.vid == last.vid => End::Quiet,
        None => End::Wait,
        Some((then, ago)) if ago < END_GRACE && (&then.vid, then.playing, then.seeks) == (&now.vid, now.playing, now.seeks) => End::Wait,
        Some(_) => End::Announce,
    }
}

/// How the room takes up a new song of ours.
#[derive(Debug, PartialEq)]
enum Start {
    /// Held until everyone has loaded it.
    Together,
    /// The song before it ran out, so it plays on: most players got there by themselves, and the rest join when loaded.
    Flow,
    /// Under way already: the room seeks to where we are.
    Late,
}

/// `late` is when the song was under way before we could tell the room; `others` is whether anyone else is connected.
fn new_song(last: &Sent, now: &Sent, host: bool, late: bool, buffering: bool, others: bool) -> Start {
    let ran_on = host && now.playing && now.ends != last.ends;
    match () {
        // A song that still has to load here is not playing on.
        _ if now.playing && !late && (buffering || (others && !ran_on)) => Start::Together,
        _ if ran_on => Start::Flow,
        _ => Start::Late,
    }
}

/// Why there is no party: what the panel says after one ends, is refused or cannot start.
#[derive(Clone, PartialEq)]
pub enum Closed {
    /// The host's name.
    Refused(String),
    Full,
    Unreachable,
    Removed,
    Ended,
    Left,
    Other(String),
}

/// The party as our devices share it over Connect. The one that plays holds it; the rest show this copy, and go on from it
/// when the sound moves to them.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Seat {
    /// Grows with every move, so of two devices that both think they hold the party the later one is right.
    pub turn: u64,
    /// When it was sent (the sender's epoch time), and what to add to that device's times to get ours.
    pub at_ms: i64,
    #[serde(skip)]
    pub shift: i64,
    pub invite: String,
    secret: String,
    /// A host's room (`party_net::Kept`), in hex; empty for a guest.
    engine: String,
    peers: Vec<(String, String)>,
    /// What the room last heard from our player: song, playing, queue.
    sent: Option<(String, bool, Vec<String>)>,
    matches: std::collections::BTreeMap<String, Option<Track>>,
    /// Let in, so there is a room to show.
    inside: bool,
    me: String,
    host_id: String,
    members: Vec<Member>,
    requests: Vec<(String, String, String)>,
    waiting: Vec<String>,
    drifting: Vec<(String, i64)>,
    status: std::collections::BTreeMap<String, (u32, String)>,
    pending: Option<(String, u32, String)>,
    busy: Option<bool>,
    reconnecting: bool,
}

impl Seat {
    fn room(&self) -> Option<Room> {
        self.inside.then(|| Room {
            code: self.invite.clone(),
            me: self.me.clone(),
            host_id: self.host_id.clone(),
            members: self.members.clone(),
            requests: self.requests.clone(),
            waiting: self.waiting.clone(),
            drifting: self.drifting.clone(),
            member_status: self.status.iter().map(|(id, (s, why))| (id.clone(), (MemberStatus::from_u32(*s), why.clone()))).collect(),
        })
    }

    pub fn same_party(&self, other: &Seat) -> bool {
        (&self.invite, &self.secret) == (&other.invite, &other.secret)
    }

    pub fn pictures(&self) -> impl Iterator<Item = &String> {
        self.members.iter().map(|m| &m.avatar).chain(self.requests.iter().map(|r| &r.2)).filter(|u| !u.is_empty())
    }
}

#[derive(Default)]
pub struct Party {
    /// The device of ours that holds this party, when it isn't this one: what is here is its copy.
    pub via: Option<String>,
    pub copy: Option<Seat>,
    /// The device whose playback this one mirrors: a party started or joined here is started or joined there.
    pub speaker: Option<String>,
    /// Envelopes for that device, taken by `remote_tick`.
    pub asks: Arc<Mutex<Vec<Vec<u8>>>>,
    pub turn: u64,
    /// Something in `Seat` may have changed since it was last shared.
    pub dirty: bool,
    keep: Arc<Mutex<crate::party_net::Kept>>,
    /// After a move: what the room last heard, so that what changed on the way is announced rather than undone.
    carry: Option<Sent>,
    /// The party of the last run, taken up again unless another device turns out to hold it.
    later: Option<(Instant, (String, String))>,
    /// The name and picture the room last got from us.
    profile: Option<(String, String)>,
    out: Option<Sender<Vec<u8>>>,
    inbox: Option<Receiver<In>>,
    clock: Arc<Mutex<Clock>>,
    /// The invite (64 hex) and our key in this party; empty when there is none.
    invite: String,
    secret: [u8; 32],
    report: Arc<Mutex<Report>>,
    pub room: Option<Room>,
    pub closed: Option<Closed>,
    /// Asked to join and waiting on the host: (their name, our place in line, their picture).
    pub pending: Option<(String, u32, String)>,
    /// The room's song and queue as the server last told everyone, our own changes included.
    heard: Option<(String, Vec<String>)>,
    /// Since when our player has differed from `heard`, and whether we have already acted on it.
    off_since: Option<Instant>,
    off_handled: bool,
    /// Let in but not announced as joined yet: (request, when). Their bubble stays through the round trip.
    letting_in: Vec<((String, String, String), Instant)>,
    /// Setting up, until the room or the host's answer arrives: true when joining, false when starting.
    busy: Option<bool>,
    pub reconnecting: bool,
    /// The invite of the party we were in when the app last closed, until we are back in it. Failing to get back says nothing.
    rejoining: Option<String>,
    /// Host: asking whether to end the party for everyone.
    pub confirm_end: bool,
    sent: Option<Sent>,
    /// Shuffle, repeat and endless as the room has them (see `Player::modes`); None until the room has told us.
    modes: Option<u32>,
    /// Guest: our song ran out and we are waiting for the host to say what is next.
    held: Option<(Sent, Instant)>,
    /// The room's playback, applied once the song is loaded and re-checked while playing.
    target: Option<Target>,
    fresh: bool,
    /// Seek to the room's position even when close: set by the Sync button.
    exact: bool,
    checked: Option<Instant>,
    ready_sent: String,
    /// A new song held paused until the room says everyone has loaded it: (id, since).
    starting: Option<(String, Instant)>,
    /// When this connection was started, for the timing lines in the terminal.
    t0: Option<Instant>,
    /// Listeners shown as bubbles on the titlebar button, including ones still shrinking away.
    pub(crate) faces: Vec<bubbles::Face>,
    /// Counts arrivals on the button.
    serial: u32,
    /// Songs from other sources by their id: the YouTube Music song the room gets instead, or None when nothing is close enough.
    matches: HashMap<String, Option<Track>>,
    matching: Option<(String, Receiver<Option<Track>>)>,
    /// The unmatched song we last warned about.
    warned: String,
    /// Track we failed to load locally and are sitting out: (shared track id, reason).
    pub sitting_out: Option<(String, String)>,
    /// Floating reactions over the party pill.
    pub reactions: Vec<ActiveReaction>,
    sent_status: Option<(String, MemberStatus)>,
    last_react: Option<Instant>,
    react_seq: u32,
}

/// After a start, how long to wait for another device of ours to say that it holds the party.
const OTHERS_FIRST: Duration = Duration::from_secs(3);
/// How far ahead other sources' songs are matched; the shared queue stops at the first one still unmatched.
const MATCH_AHEAD: usize = 10;
/// A match further off than this is another edit, which would put guests out of step.
const MATCH_DRIFT_S: u32 = 5;

/// Whether the room needs a stand-in for a song: it only speaks YouTube ids.
fn needs_stand_in(source: &str) -> bool {
    !matches!(source, "youtube" | "yt")
}

fn same_edit(local: Option<u32>, found: Option<u32>) -> bool {
    local.zip(found).is_none_or(|(a, b)| a.abs_diff(b) <= MATCH_DRIFT_S)
}

impl Party {
    /// Not in a party, nor on the way into one.
    pub fn idle(&self) -> bool {
        self.room.is_none() && self.pending.is_none() && self.busy.is_none()
    }

    pub fn in_room(&self) -> bool {
        self.room.is_some()
    }

    /// The connection to the party is this device's.
    pub fn holds(&self) -> bool {
        self.out.is_some()
    }

    /// The invite of the party we are in or on the way into, on whichever device; empty for none.
    pub fn known(&self) -> &str {
        if self.idle() { "" } else { &self.invite }
    }

    /// Shows the party as `dev` has it.
    pub fn show(&mut self, dev: &str, s: Seat) {
        // Dropping these ends a worker of our own without leaving the party.
        self.keep.lock().unwrap().gone = true;
        (self.out, self.inbox, self.rejoining, self.later, self.closed) = (None, None, None, None, None);
        (self.room, self.pending, self.busy, self.reconnecting) = (s.room(), s.pending.clone(), s.busy, s.reconnecting);
        (self.invite, self.turn, self.via) = (s.invite.clone(), s.turn, Some(dev.into()));
        self.copy = Some(s);
    }

    /// Forgets the party without leaving it: another device of ours has it, or it is over.
    pub fn forget(&mut self) {
        self.keep.lock().unwrap().gone = true;
        (self.via, self.room, self.out) = (None, None, None);
        self.leave();
    }

    /// Goes on with the party here, as the same member (or host), where another device of ours was.
    fn resume(&mut self, ctx: &Context, s: Seat, name: &str, avatar: &str) {
        self.forget();
        let secret = crate::sync::unhex(&s.secret).and_then(|b| b.try_into().ok());
        let engine = crate::sync::unhex(&s.engine).unwrap_or_default();
        let host = !engine.is_empty();
        self.enter_with(ctx, s.invite.clone(), secret, host, name, avatar, host.then(|| crate::party_net::Kept { engine, peers: s.peers.clone(), shift: s.shift, gone: false }));
        (self.room, self.pending, self.busy) = (s.room(), s.pending.clone(), None);
        self.carry = s.sent.map(|(vid, playing, queue)| Sent { vid, playing, queue, ..Default::default() });
        self.matches = s.matches.into_iter().collect();
        (self.turn, self.dirty) = (s.turn + 1, true);
    }

    /// What another device of ours asks of the party this one holds.
    pub fn asked(&mut self, frame: &[u8]) {
        let Ok(e) = pb::Envelope::decode(frame) else { return };
        let id = || pb::Id::decode(&e.payload[..]).unwrap_or_default().id;
        match e.r#type.as_str() {
            "approve_join" => self.answer_join(&id(), true),
            "reject_join" => self.answer_join(&id(), false),
            "request_sync" => self.resync(),
            "leave_room" => self.leave(),
            "react" | "kick_user" => {
                if let Some(out) = &self.out {
                    let _ = out.send(frame.into());
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    pub fn react(&mut self, emoji: &str) {
        if self.room.is_none() || !REACTIONS.contains(&emoji) {
            return;
        }
        if self.last_react.is_some_and(|t| t.elapsed() < REACT_COOLDOWN) {
            return;
        }
        self.last_react = Some(Instant::now());
        self.send("react", Some(&pb::Reaction { user_id: String::new(), emoji: emoji.into() }));
    }

    /// What the room is told for a queued song: itself, its stand-in, or nothing.
    fn stand_in(&self, t: &Track) -> Option<Track> {
        if needs_stand_in(&t.source) {
            self.matches.get(&t.id).cloned().flatten().map(|s| Track { added_by: t.added_by.clone(), ..s })
        } else {
            Some(t.clone())
        }
    }

    /// What to keep between runs: the party's invite and our key in it, so a restart is the same member.
    pub fn saved(&self) -> Option<(String, String)> {
        if let Some((_, saved)) = &self.later {
            return Some(saved.clone());
        }
        if self.via.is_some() {
            return None;
        }
        let invite = self.room.as_ref().map(|_| self.invite.clone()).or_else(|| self.rejoining.clone()).filter(|i| !i.is_empty())?;
        Some((invite, crate::sync::hex(&self.secret)))
    }

    /// Back into the party saved by the last run: the same member, or a new request if the host has forgotten us.
    pub fn rejoin(&mut self, ctx: &Context, (invite, secret): (String, String), name: &str, avatar: &str) {
        let secret = crate::sync::unhex(&secret).and_then(|s| s.try_into().ok());
        self.enter(ctx, invite.clone(), secret, false, name, avatar);
        self.rejoining = Some(invite);
    }

    fn enter(&mut self, ctx: &Context, invite: String, secret: Option<[u8; 32]>, host: bool, name: &str, avatar: &str) {
        self.enter_with(ctx, invite, secret, host, name, avatar, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn enter_with(&mut self, ctx: &Context, invite: String, secret: Option<[u8; 32]>, host: bool, name: &str, avatar: &str, kept: Option<crate::party_net::Kept>) {
        self.leave();
        let (out_tx, out_rx) = channel();
        let (in_tx, in_rx) = channel();
        if !host {
            let join = pb::Join { room_code: String::new(), username: name.into(), avatar_url: avatar.into() };
            let _ = out_tx.send(encode("join_room", Some(&join)));
        }
        (self.clock, self.report) = Default::default();
        (self.invite, self.secret) = (invite.clone(), secret.unwrap_or_else(crate::sync::random::<32>));
        let cfg = crate::party_net::Cfg { server: server(), invite, secret: self.secret, name: name.into(), avatar: avatar.into(), png: crate::profile::load().avatar, host, times: Default::default(), kept, keep: self.keep.clone() };
        let (ctx, clock, report) = (ctx.clone(), self.clock.clone(), self.report.clone());
        std::thread::spawn(move || crate::party_net::run(ctx, cfg, out_rx, in_tx, clock, report));
        (self.out, self.inbox, self.busy) = (Some(out_tx), Some(in_rx), Some(!host));
        (self.t0, self.dirty) = (Some(Instant::now()), true);
    }

    /// Has the device that plays do it, if that is another one.
    fn elsewhere(&mut self, kind: &str, id: &str) -> bool {
        if self.speaker.is_some() {
            self.closed = None;
            self.asks.lock().unwrap().push(encode(kind, Some(&pb::Id { id: id.into(), reason: String::new() })));
        }
        self.speaker.is_some()
    }

    fn lap(&self, what: &str) {
        if let Some(t0) = self.t0 {
            eprintln!("party: {what} after {} ms", t0.elapsed().as_millis());
        }
    }

    pub fn create(&mut self, ctx: &Context, name: &str, avatar: &str) {
        if self.elsewhere("create_room", "") {
            return;
        }
        self.enter(ctx, encode_invite(&crate::sync::random::<16>()), None, true, name, avatar);
    }

    /// Takes a bare invite, a pasted invite link or a `serafin://join/` uri.
    pub fn join(&mut self, ctx: &Context, code: &str, name: &str, avatar: &str) {
        match parse_invite(code) {
            Some(invite) if self.elsewhere("join_room", &invite) => {}
            Some(invite) => self.enter(ctx, invite, None, false, name, avatar),
            None => crate::toast::error("That is not a party invite"),
        }
    }

    /// Setting up a party: Some(true) while joining, Some(false) while starting one.
    pub fn busy(&self) -> Option<bool> {
        self.busy
    }

    pub fn leave(&mut self) {
        if self.room.is_some() || self.via.is_some() {
            self.send("leave_room", None);
        }
        // Dropping the sender ends the worker once it has flushed what is queued.
        // The titlebar's bubbles are kept, so they can shrink away.
        let (faces, serial) = (std::mem::take(&mut self.faces), self.serial);
        *self = Party { faces, serial, speaker: self.speaker.take(), asks: self.asks.clone(), ..Default::default() };
    }

    /// Leaves, and the panel says why there is no party.
    pub fn close(&mut self, why: Closed) {
        self.leave();
        self.closed = Some(why);
    }

    fn send(&self, kind: &str, payload: Option<&dyn MessageBytes>) {
        if self.via.is_some() {
            return self.asks.lock().unwrap().push(encode(kind, payload));
        }
        if let Some(out) = &self.out {
            let _ = out.send(encode(kind, payload));
        }
    }

    fn id(&self, kind: &str, id: &str) {
        self.send(kind, Some(&pb::Id { id: id.into(), reason: String::new() }));
    }

    pub fn answer_join(&mut self, user: &str, yes: bool) {
        self.id(if yes { "approve_join" } else { "reject_join" }, user);
        self.dirty = true;
        if let Some(r) = &mut self.room {
            if let Some(i) = r.requests.iter().position(|q| q.0 == user) {
                let q = r.requests.remove(i);
                if yes {
                    self.letting_in.push((q, Instant::now()));
                }
            }
        }
    }

    fn hear(&mut self, track: Option<&pb::TrackInfo>, queue: &[pb::TrackInfo]) {
        self.heard = track.filter(|t| !t.id.is_empty()).map(|t| (t.id.clone(), queue.iter().map(|t| t.id.clone()).collect()));
    }

    /// Our song or queue has differed from the room's for longer than a change takes to arrive.
    pub(crate) fn stray(&self) -> bool {
        let grace = if self.room.as_ref().is_some_and(Room::is_host) { OFF_GRACE } else { SONG_GRACE };
        self.off_since.is_some_and(|t| t.elapsed() >= grace)
    }

    /// Asks the room for where it is now and goes there, for when we have drifted.
    pub fn resync(&mut self) {
        self.send("request_sync", None);
        self.exact = true;
        if let Some(r) = &mut self.room {
            let me = r.me.clone();
            r.drifting.retain(|d| d.0 != me);
        }
    }

    pub fn kick(&self, user: &str) {
        self.id("kick_user", user);
    }

    /// "correct" is a seek that only moves the room's clock to where the host really is (after a stall), not one anybody
    /// asked for. It goes out as a seek with `insert_next` set: the server passes that through, and only queue adds read it.
    /// "advance" is likewise a change_track to a song the player ran on into, which the room does not hold for anyone.
    fn action(&self, action: &str, vid: &str, pos_s: f32, info: Option<pb::TrackInfo>, queue: Vec<pb::TrackInfo>) {
        let (action, mark) = match action {
            "correct" => ("seek", true),
            "advance" => ("change_track", true),
            _ => (action, false),
        };
        let pos = (pos_s.max(0.) * 1000.) as i64;
        let captured = if mark || matches!(action, "play" | "pause" | "seek") { self.clock.lock().unwrap().now().unwrap_or(0) } else { 0 };
        let replace_queue = action == "change_track";
        self.send("playback_action", Some(&pb::PlaybackAction { action: action.into(), track_id: vid.into(), position: pos, track_info: info, queue, volume: 1., captured_at_server_time: captured, replace_queue, insert_next: mark, ..Default::default() }));
    }
}

impl App {
    /// Drains the room's messages and keeps the player and the room in step; called every frame.
    pub fn party_tick(&mut self, ctx: &Context) {
        FALLBACK.store(self.opts.party_fallback && self.party.inbox.is_some(), Ordering::Relaxed);
        self.pl.in_party = self.party.in_room();
        // Endless is shared, but only the host fetches the radio: its songs reach the others through the queue.
        self.pl.radio_off = self.party.room.as_ref().is_some_and(|r| !r.is_host());
        self.pl.party = self.party.room.as_ref().map(|r| {
            let me = r.members.iter().find(|m| m.id == r.me).map_or_else(|| self.party_name(), |m| m.name.clone());
            let host = r.members.iter().find(|m| m.id == r.host_id).filter(|_| !r.is_host());
            (me, host.map_or_else(|| "your party".to_string(), |h| format!("{}'s party", h.name)))
        });
        // A guest hears the host's queue, not the page they had started before.
        if self.party.room.as_ref().is_some_and(|r| !r.is_host()) {
            self.pl.from = None;
        }
        if self.party.later.as_ref().is_some_and(|l| l.0.elapsed() >= OTHERS_FIRST) {
            let (_, (invite, secret)) = self.party.later.take().unwrap();
            let (name, avatar) = (self.party_name(), self.party_avatar());
            self.party.rejoin(ctx, (invite, secret), &name, &avatar);
        }
        let link = PENDING.lock().unwrap().take();
        if let Some(code) = self.discord.take_join().or(link).filter(|_| self.party.idle()) {
            let (name, avatar) = (self.party_name(), self.party_avatar());
            self.party.join(ctx, &code, &name, &avatar);
            self.party_open = Some(ctx.input(|i| i.time));
            #[cfg(any(target_os = "android", target_os = "ios"))]
            crate::phone::party_ui::open_room_sheet(self);
        }
        if self.party.via.is_some() {
            self.party.reactions.retain(|r| r.started.elapsed().as_secs_f32() < REACTION_LIFETIME);
            return;
        }
        if self.party.room.is_some() {
            #[cfg(target_os = "ios")]
            crate::ios::ask_to_notify();
            let now = Some((self.party_name(), self.party_avatar()));
            if now != self.party.profile {
                if let Some((username, avatar_url)) = now.clone() {
                    self.party.send("profile", Some(&pb::User { user_id: String::new(), username, avatar_url }));
                }
                self.party.profile = now;
            }
        }
        let Some(inbox) = &self.party.inbox else { return };
        let mut msgs = vec![];
        loop {
            match inbox.try_recv() {
                Ok(m) => msgs.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    msgs.push(In::Failed("Disconnected from the party".into()));
                    break;
                }
            }
        }
        self.party.dirty |= !msgs.is_empty();
        for m in msgs {
            match m {
                In::Msg(kind, payload) => {
                    if kind == "reaction" {
                        // For our other devices, which show the party too.
                        let frame = pb::Envelope { r#type: kind.clone(), payload: payload.clone(), compressed: false }.encode_to_vec();
                        self.party.asks.lock().unwrap().push(frame);
                    }
                    self.party_msg(ctx, &kind, &payload)
                }
                // What we sent last may not have made it out, so the profile goes again.
                In::Lost if self.party.room.is_some() => (self.party.reconnecting, self.party.profile) = (true, None),
                In::Lost => {}
                In::Back => self.party.reconnecting = false,
                In::Failed(_) if self.party.rejoining.is_some() => self.party.leave(),
                In::Failed(e) => {
                    if self.party.room.is_some() {
                        self.party_alert(ctx, self.opts.notify_ended, "Listening party", &e);
                    }
                    crate::toast::error(e.clone());
                    self.party.close(if e.contains("can't reach") { Closed::Unreachable } else { Closed::Other(e) });
                }
            }
        }
        self.pl.in_party = self.party.in_room();
        if self.party.room.is_none() {
            (self.pl.party_failed, self.pl.party_matching) = (None, None);
            return;
        }
        self.party.reactions.retain(|r| r.started.elapsed().as_secs_f32() < REACTION_LIFETIME);
        if self.opts.party_auto_accept && self.party.room.as_ref().is_some_and(|r| r.is_host() && !r.requests.is_empty()) {
            let waiting: Vec<String> = self.party.room.as_ref().map_or(vec![], |r| r.requests.iter().map(|q| q.0.clone()).collect());
            for id in waiting {
                self.party.answer_join(&id, true);
            }
        }
        let modes = self.pl.modes();
        if self.party.modes.is_some_and(|m| m != modes) {
            self.party.send("playback_action", Some(&pb::PlaybackAction { action: "set_modes".into(), modes, ..Default::default() }));
            self.party.modes = Some(modes);
        }
        self.party_match(ctx);
        self.party_status_tick();
        // Announce first: a local change must replace the room's old position before drift is checked against it.
        self.party_announce(ctx);
        self.party_follow_tick(ctx);
        self.party_check(ctx);
        let (track, pos_ms) = match self.current_shared() {
            Some(t) if self.pl.loaded() => (t.id, (self.pl.pos * 1000.) as i64),
            _ => Default::default(),
        };
        *self.party.report.lock().unwrap() = Report { track, pos_ms };
    }

    /// Who we are in a party: the profile name, else the signed-in account's name (the last known one while it loads), else the stored "Guest 1234".
    pub(crate) fn party_name(&self) -> String {
        self.profile_name().or_else(|| (!self.me.0.is_empty()).then(|| self.me.0.clone())).unwrap_or_else(|| self.guest.clone())
    }

    /// Back into the party the app was in when it last closed.
    /// Another device of ours may have taken it over meanwhile, so that is waited for.
    pub(crate) fn party_rejoin_later(&mut self, ctx: &Context, saved: (String, String)) {
        if crate::sync::linked() && crate::sync::playback_on() {
            self.party.later = Some((Instant::now(), saved));
            ctx.request_repaint_after(OTHERS_FIRST);
        } else {
            self.party_rejoin(ctx, saved);
        }
    }

    /// The party as our other devices are told of it; None while this one doesn't hold it.
    pub(crate) fn party_seat(&self) -> Option<Seat> {
        let p = &self.party;
        if !p.holds() || (p.idle() && p.rejoining.is_none()) {
            return None;
        }
        let soon: Vec<String> = (0..=MATCH_AHEAD).map_while(|i| self.pl.upcoming(i)).map(|t| t.id).collect();
        let keep = p.keep.lock().unwrap();
        let mut s = Seat {
            turn: p.turn,
            invite: p.invite.clone(),
            secret: crate::sync::hex(&p.secret),
            engine: crate::sync::hex(&keep.engine),
            peers: keep.peers.clone(),
            sent: p.sent.as_ref().map(|s| (s.vid.clone(), s.playing, s.queue.clone())),
            matches: p.matches.iter().filter(|(id, _)| soon.contains(id)).map(|(id, t)| (id.clone(), t.clone())).collect(),
            pending: p.pending.clone(),
            busy: p.busy,
            reconnecting: p.reconnecting,
            ..Default::default()
        };
        if let Some(r) = &p.room {
            (s.inside, s.me, s.host_id, s.members) = (true, r.me.clone(), r.host_id.clone(), r.members.clone());
            (s.requests, s.waiting, s.drifting) = (r.requests.clone(), r.waiting.clone(), r.drifting.clone());
            s.status = r.member_status.iter().map(|(id, (st, why))| (id.clone(), (*st as u32, why.clone()))).collect();
        }
        Some(s)
    }

    /// Gives the party up to `dev`, which plays now: returns what it needs to go on.
    pub(crate) fn party_hand_over(&mut self, dev: &str) -> Option<Seat> {
        // Nothing may change the room between this copy and the end of our worker.
        let keep = self.party.keep.clone();
        keep.lock().unwrap().gone = true;
        let s = self.party_seat()?;
        self.party.show(dev, s.clone());
        Some(s)
    }

    pub(crate) fn party_resume(&mut self, ctx: &Context, s: Seat) {
        let (name, avatar) = (self.party_name(), self.party_avatar());
        self.party.resume(ctx, s, &name, &avatar);
    }

    /// Something another device of ours wants of the party, or tells about it.
    pub(crate) fn party_asked(&mut self, ctx: &Context, frame: &[u8]) {
        let Ok(e) = pb::Envelope::decode(frame) else { return };
        let (name, avatar) = (self.party_name(), self.party_avatar());
        match e.r#type.as_str() {
            "reaction" if self.party.via.is_some() => self.party_msg(ctx, "reaction", &e.payload),
            // Only where the music is; `speaker` is set where it isn't.
            "create_room" if self.party.speaker.is_none() => self.party.create(ctx, &name, &avatar),
            "join_room" if self.party.speaker.is_none() => self.party.join(ctx, &pb::Id::decode(&e.payload[..]).unwrap_or_default().id, &name, &avatar),
            _ if self.party.holds() => self.party.asked(frame),
            _ => {}
        }
    }

    pub(crate) fn party_rejoin(&mut self, ctx: &Context, saved: (String, String)) {
        let (name, avatar) = (self.party_name(), self.party_avatar());
        self.party.rejoin(ctx, saved, &name, &avatar);
    }

    /// Catches our player being on another song or queue than the room, which the server's drift check cannot see: the host
    /// tells the room again, a guest takes the room's (or is offered the Sync button).
    fn party_check(&mut self, ctx: &Context) {
        let Some(cur) = self.current_shared().map(|t| t.id) else { return self.party.off_since = None };
        let queue: Vec<String> = self.shared_upcoming().into_iter().map(|t| t.id).collect();
        let party = &mut self.party;
        // Ahead of a paused room by one song: going back would replay its end.
        let ahead = party.target.as_ref().is_some_and(|t| !t.playing) && party.heard.as_ref().is_some_and(|h| h.1.first() == Some(&cur));
        if party.held.is_some() || ahead || party.sitting_out.as_ref().is_some_and(|(id, _)| id == &cur) {
            return party.off_since = None;
        }
        let Some((track, room_queue)) = &party.heard else { return };
        let wrong_song = cur != *track;
        if party.reconnecting || (!wrong_song && queue[..] == room_queue[..room_queue.len().min(QUEUE_MAX)]) {
            (party.off_since, party.off_handled) = (None, false);
            return;
        }
        if !party.stray() {
            let since = party.off_since.get_or_insert_with(Instant::now);
            let grace = if party.room.as_ref().is_some_and(Room::is_host) { OFF_GRACE } else { SONG_GRACE };
            ctx.request_repaint_after(grace.saturating_sub(since.elapsed()));
            return;
        }
        // Once per mismatch, so one that cannot be fixed does not repeat.
        if party.off_handled {
            return;
        }
        if party.room.as_ref().is_some_and(Room::is_host) {
            let room_queue = room_queue.clone();
            if let Some(s) = &mut party.sent {
                if wrong_song {
                    s.vid.clear();
                } else {
                    s.queue = room_queue;
                }
            }
            ctx.request_repaint();
        } else if self.opts.party_auto_sync {
            party.send("request_sync", None);
        } else {
            return;
        }
        party.off_handled = true;
    }

    /// A system notification, if that kind is on and (by default) the window is not in front.
    fn party_alert(&self, ctx: &Context, on: bool, title: &str, body: &str) {
        if on && !(self.opts.notify_background && ctx.input(|i| i.viewport().focused.unwrap_or(true))) {
            crate::notify::send(title, body);
        }
    }

    /// The picture other members get: only our own profile picture, shipped as bytes, so nobody's app fetches it from Google.
    pub(crate) fn party_avatar(&self) -> String {
        crate::profile::picture_uri().unwrap_or_default()
    }

    pub(crate) fn my_avatar(&self) -> String {
        crate::profile::picture_uri().unwrap_or_default()
    }

    /// The player as the room would see it.
    fn local_sent(&self) -> Sent {
        Sent {
            vid: self.current_shared().map(|t| t.id).unwrap_or_default(),
            playing: self.pl.playing,
            seeks: self.pl.seeks,
            ends: self.pl.ends,
            queue: self.shared_upcoming().iter().map(|t| t.id.clone()).collect(),
        }
    }

    /// The current song as the room knows it, under its YouTube id.
    fn current_shared(&self) -> Option<Track> {
        self.party.stand_in(&self.pl.song()?.track()).filter(|t| !t.id.is_empty())
    }

    /// The current song is ours alone: another source's, with no stand-in (yet).
    pub(crate) fn off_air(&self) -> bool {
        self.pl.song().is_some_and(|s| needs_stand_in(s.source())) && self.current_shared().is_none()
    }

    /// The songs after the current one that can be shared. It stops at a song with no stand-in, so guests do not
    /// skip past it and pull everyone on.
    fn shared_upcoming(&self) -> Vec<Track> {
        (1..=QUEUE_MAX).map_while(|i| self.pl.upcoming(i)).map_while(|t| self.party.stand_in(&t)).collect()
    }

    /// Looks up YouTube Music stand-ins for other sources' songs playing and coming up, one at a time.
    fn party_match(&mut self, ctx: &Context) {
        if let Some((id, rx)) = &self.party.matching {
            let found = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                r => r.ok().flatten(),
            };
            let id = id.clone();
            self.party.matches.insert(id, found);
            self.party.matching = None;
        }
        if let Some(t) = self.pl.song().map(|s| s.track()) {
            if self.party.matches.get(&t.id).is_some_and(Option::is_none) && self.party.warned != t.id {
                crate::toast::info("Guests can't hear this song: no match on YouTube Music");
                self.party.warned = t.id;
            }
        }
        let next = (0..=MATCH_AHEAD)
            .map_while(|i| self.pl.upcoming(i))
            .find(|t| needs_stand_in(&t.source) && !self.party.matches.contains_key(&t.id));
        let Some(mut t) = next else { return };
        let (tx, rx) = channel();
        self.party.matching = Some((t.id.clone(), rx));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Spotify's own matcher needs its id and its answer is what plays here. Other ids stay on this machine:
            // the daemon would key its cache on one as a Spotify id.
            let spotify = t.source == "spotify";
            if !spotify {
                t.id.clear();
            }
            // ponytail: a failed lookup counts as no match until the next party.
            let found = crate::backend::get::<crate::data::Match>(&crate::data::match_path(&t)).ok().and_then(|m| m.track).filter(|f| spotify || same_edit(t.duration_sec, f.duration_sec));
            let _ = tx.send(found);
            ctx.request_repaint();
        });
    }

    fn party_msg(&mut self, ctx: &Context, kind: &str, b: &[u8]) {
        let user = || pb::User::decode(b).unwrap_or_default();
        match kind {
            "room_created" => {
                let s = pb::Session::decode(b).unwrap_or_default();
                let name = self.party_name();
                let mut room = Room::from_state(self.party.invite.clone(), s.user_id.clone(), None);
                room.host_id = s.user_id.clone();
                room.members.push(Member { id: s.user_id, name, avatar: self.my_avatar(), host: true, connected: true });
                // An empty baseline, so whatever is playing is announced to the room.
                (self.party.room, self.party.busy, self.party.sent) = (Some(room), None, Some(Sent::default()));
                // Matches no player, so ours are announced.
                self.party.modes = Some(u32::MAX);
            }
            "join_approved" => {
                let s = pb::Session::decode(b).unwrap_or_default();
                self.party.room = Some(Room::from_state(self.party.invite.clone(), s.user_id, s.state.as_ref()));
                (self.party.busy, self.party.pending, self.party.rejoining) = (None, None, None);
                self.party.lap("approved");
                self.party_alert(ctx, self.opts.notify_requests, "You're in the party", "The host let you in");
                self.party_join_state(ctx, s.state);
            }
            "reconnected" => {
                let s = pb::Reconnected::decode(b).unwrap_or_default();
                let me = s.user_id.clone();
                let keep = self.party.room.take();
                let mut room = Room::from_state(self.party.invite.clone(), me, s.state.as_ref());
                if let Some(old) = keep {
                    room.requests = old.requests;
                }
                if s.is_host {
                    room.host_id = room.me.clone();
                }
                (self.party.room, self.party.reconnecting) = (Some(room), false);
                // The room may still have what we first joined with.
                self.party.profile = None;
                (self.party.busy, self.party.rejoining) = (None, None);
                self.party_join_state(ctx, s.state);
            }
            "join_request" => {
                let u = user();
                let Some(room) = &mut self.party.room else { return };
                crate::toast::info(format!("{} wants to join the party", u.username));
                let name = u.username.clone();
                room.requests.push((u.user_id, u.username, crate::room_engine::avatar(&u.avatar_url)));
                self.party_alert(ctx, self.opts.notify_requests && !self.opts.party_auto_accept, "Join request", &format!("{name} wants to join your party"));
            }
            // Someone who was waiting gave up or dropped: take their request off the host's list.
            "join_cancelled" => {
                let u = user();
                self.party.letting_in.retain(|q| q.0 .0 != u.user_id);
                if let Some(room) = &mut self.party.room {
                    room.requests.retain(|q| q.0 != u.user_id);
                }
            }
            "join_rejected" | "kicked" => {
                // The panel says it (and a system notification if you are elsewhere), so no toast on top.
                let what = if kind == "kicked" { "You were removed from the party" } else { "The host turned down your request" };
                let on = if kind == "kicked" { self.opts.notify_ended } else { self.opts.notify_requests };
                self.party_alert(ctx, on, "Listening party", what);
                let host = self.party.pending.take().map(|p| p.0).unwrap_or_default();
                // The host leaving closes the room for everyone, which the room says as a kick.
                let ended = pb::Id::decode(b).unwrap_or_default().id.contains("ended the party");
                self.party.close(match (kind == "kicked", ended) {
                    (true, true) => Closed::Ended,
                    (true, false) => Closed::Removed,
                    _ => Closed::Refused(host),
                });
            }
            "user_joined" | "user_reconnected" => {
                let u = user();
                let Some(room) = &mut self.party.room else { return };
                room.requests.retain(|q| q.0 != u.user_id);
                self.party.letting_in.retain(|q| q.0 .0 != u.user_id);
                let name = u.username.clone();
                match room.members.iter_mut().find(|m| m.id == u.user_id) {
                    Some(m) => m.connected = true,
                    None => room.members.push(Member { id: u.user_id, name: u.username, avatar: crate::room_engine::avatar(&u.avatar_url), host: false, connected: true }),
                }
                if kind == "user_joined" {
                    self.party_alert(ctx, self.opts.notify_people, "Listening party", &format!("{name} joined"));
                }
            }
            "profile" => {
                let u = user();
                if let Some(m) = self.party.room.as_mut().and_then(|r| r.members.iter_mut().find(|m| m.id == u.user_id)) {
                    (m.name, m.avatar) = (u.username, crate::room_engine::avatar(&u.avatar_url));
                }
            }
            "user_left" | "user_disconnected" => {
                let u = user();
                let Some(room) = &mut self.party.room else { return };
                if kind == "user_left" {
                    room.members.retain(|m| m.id != u.user_id);
                    room.waiting.retain(|w| *w != u.user_id);
                    room.drifting.retain(|d| d.0 != u.user_id);
                    room.member_status.remove(&u.user_id);
                    self.party_alert(ctx, self.opts.notify_people, "Listening party", &format!("{} left", u.username));
                } else if let Some(m) = room.members.iter_mut().find(|m| m.id == u.user_id) {
                    m.connected = false;
                    room.member_status.remove(&u.user_id);
                }
            }
            "host_changed" => {
                let u = user();
                let Some(room) = &mut self.party.room else { return };
                room.host_id = u.user_id.clone();
                for m in &mut room.members {
                    m.host = m.id == u.user_id;
                }
                let host = room.is_host();
                // Timed by the old host's clock; the new host tells us afresh.
                self.party.target = None;
                if host {
                    // Take the room's playback first, so a drifted new host does not drag everyone to where it is.
                    self.party.resync();
                    crate::toast::info("You are now the party host");
                }
            }
            "join_pending" => {
                let p = pb::JoinPending::decode(b).unwrap_or_default();
                // After a move the host may have forgotten us.
                self.party.room = None;
                let host = if p.host_name.is_empty() { "the host".to_string() } else { p.host_name };
                (self.party.pending, self.party.busy) = (Some((host, p.position, crate::room_engine::avatar(&p.host_avatar_url))), None);
            }
            "buffer_wait" => {
                if let Some(room) = &mut self.party.room {
                    room.waiting = pb::BufferWait::decode(b).unwrap_or_default().waiting_for;
                }
            }
            "buffer_complete" => {
                if let Some(room) = &mut self.party.room {
                    room.waiting.clear();
                }
            }
            "member_sync" => {
                let m = pb::MemberSync::decode(b).unwrap_or_default();
                if let Some(room) = &mut self.party.room {
                    room.drifting.retain(|d| d.0 != m.user_id);
                    // Only shown: the server's limit is tighter than ours, and `party_apply` does the correcting.
                    if !m.in_sync {
                        room.drifting.push((m.user_id, m.drift_ms));
                    }
                }
            }
            "member_status" => {
                let ts = pb::TrackStatus::decode(b).unwrap_or_default();
                if let Some(room) = &mut self.party.room {
                    room.member_status.insert(ts.user_id, (MemberStatus::from_u32(ts.status), ts.reason));
                }
            }
            "reaction" => {
                let r = pb::Reaction::decode(b).unwrap_or_default();
                if REACTIONS.contains(&r.emoji.as_str()) {
                    self.party.react_seq = self.party.react_seq.wrapping_add(1);
                    let seed = ((self.party.react_seq % 7) as f32 / 3. - 1.) * 0.85;
                    self.party.reactions.push(ActiveReaction {
                        user_id: r.user_id,
                        emoji: r.emoji,
                        started: Instant::now(),
                        seed,
                    });
                    if self.party.reactions.len() > 24 {
                        let drop_n = self.party.reactions.len() - 24;
                        self.party.reactions.drain(..drop_n);
                    }
                    ctx.request_repaint();
                }
            }
            "sync_state" => {
                let s = pb::SyncState::decode(b).unwrap_or_default();
                self.party.hear(s.current_track.as_ref(), &s.queue);
                self.party_modes(s.modes);
                self.party_follow(ctx, s.current_track, s.queue, s.is_playing, s.position, s.last_update);
            }
            "sync_playback" => {
                let a = pb::PlaybackAction::decode(b).unwrap_or_default();
                self.party_action(ctx, a);
            }
            "error" => {
                let e = pb::Error::decode(b).unwrap_or_default();
                let expired = matches!(e.code.as_str(), "session_not_found" | "session_expired");
                if let Some(code) = self.party.rejoining.take().filter(|_| self.party.room.is_none()) {
                    if expired {
                        // Too long away for the old seat; attempt anonymous rejoin at most once.
                        self.party_rejoin(ctx, (code, String::new()));
                        self.party.rejoining = None;
                        return;
                    }
                    if e.code == "room_not_found" {
                        return self.party.leave();
                    }
                }
                if expired || (e.code == "not_in_room" && self.party.room.is_some()) {
                    self.party.close(Closed::Ended);
                    self.party_alert(ctx, self.opts.notify_ended, "Listening party", "The party has ended");
                } else if matches!(e.code.as_str(), "stale_track" | "stale_action" | "already_pending" | "rate_limited" | "unknown_message_type") {
                    // Someone changed the song a moment before us, a reaction was throttled, or the host runs an older build.
                } else {
                    let msg = if e.message.is_empty() { e.code.clone() } else { e.message };
                    if self.party.room.is_none() {
                        self.party.close(if e.code == "room_full" { Closed::Full } else { Closed::Other(msg.clone()) });
                    }
                    crate::toast::error(msg);
                }
            }
            _ => {}
        }
    }

    /// Joining or resuming: take the room's song if it has one, else keep what is playing without announcing it.
    fn party_join_state(&mut self, ctx: &Context, st: Option<pb::RoomState>) {
        if let Some(st) = &st {
            self.party.hear(st.current_track.as_ref(), &st.queue);
            self.party_modes(st.modes);
        }
        // The sound came here from another device of ours, and something was changed on the way: that goes to the room.
        if let Some(was) = self.party.carry.take() {
            let now = self.local_sent();
            if !now.vid.is_empty() && !was.vid.is_empty() && (&now.vid, now.playing, &now.queue) != (&was.vid, was.playing, &was.queue) {
                return self.party.sent = Some(Sent { seeks: now.seeks, ends: now.ends, ..was });
            }
        }
        match st.filter(|s| s.current_track.is_some()) {
            Some(st) => self.party_follow(ctx, st.current_track, st.queue, st.is_playing, st.position, st.last_update),
            None => self.party.sent = Some(self.local_sent()),
        }
    }

    /// A playback action from another listener (ours come back too, and are already in the player).
    fn party_action(&mut self, ctx: &Context, a: pb::PlaybackAction) {
        match a.action.as_str() {
            "change_track" => {
                self.party.hear(a.track_info.as_ref(), &a.queue);
                self.party.sitting_out = None;
                self.party.reactions.clear();
                self.party.sent_status = None;
                if let Some(room) = &mut self.party.room {
                    room.member_status.clear();
                }
            }
            "queue_add" | "queue_remove" | "queue_clear" | "sync_queue" => {
                if let Some(h) = &mut self.party.heard {
                    h.1 = a.queue.iter().map(|t| t.id.clone()).collect();
                }
            }
            _ => {}
        }
        if a.action == "set_modes" {
            return self.party_modes(a.modes);
        }
        let host = self.party.room.as_ref().is_some_and(Room::is_host);
        if self.party.room.as_ref().is_some_and(|r| r.me == a.origin_user_id) {
            return;
        }
        // The server's own nudges (after a song loads) are for guests; the host is what they are measured against.
        // While holding a new song, that nudge is the go-ahead for everyone.
        if host && self.party.starting.is_none() && a.origin_user_id.is_empty() && matches!(a.action.as_str(), "play" | "pause" | "seek") {
            return;
        }
        let at = if a.server_time > 0 { a.server_time } else { a.captured_at_server_time };
        match a.action.as_str() {
            "queue_add" | "queue_remove" | "queue_clear" | "sync_queue" => {
                // Already on the room's next song: don't queue it a second time.
                let ahead = self.party.held.is_some() && a.queue.first().zip(self.current_shared().as_ref()).is_some_and(|(q, c)| q.id == c.id);
                self.party_set_queue(&a.queue[usize::from(ahead)..]);
            }
            // Everyone's player moves on at the end of a song: if we got there ourselves, leave it playing.
            "change_track" if a.track_info.as_ref().map(|t| &t.id) == self.current_shared().map(|t| t.id).as_ref() => {
                self.party.held = None;
                self.party.starting = None;
                self.party.sitting_out = None;
                self.party.ready_sent.clear();
                self.party_set_queue(&a.queue);
                self.party.sent = Some(self.local_sent());
                self.party_note(a.track_id, true, 0, at);
            }
            // About to get there ourselves: let the song finish instead of cutting its end off.
            "change_track" if !host && a.track_info.as_ref().is_some_and(|t| self.about_to_reach(&t.id)) => {
                let next: Vec<pb::TrackInfo> = a.track_info.iter().chain(&a.queue).cloned().collect();
                self.party_set_queue(&next);
                self.party_note(a.track_id, true, 0, at);
            }
            "change_track" => {
                self.party_follow(ctx, a.track_info, a.queue, true, 0, at);
                if a.insert_next {
                    // Nobody is held for this one, so no go-ahead comes: join in as soon as it is loaded.
                    self.party.starting = None;
                }
            }
            // They are acting on a song we have moved on from, to one they cannot hear.
            "play" | "pause" | "seek" if self.off_air() => {}
            "play" | "pause" | "seek" => {
                let cur = self.current_shared().map(|t| t.id).unwrap_or_default();
                let playing = match a.action.as_str() {
                    "play" => true,
                    "pause" => false,
                    _ => self.party.target.as_ref().map_or(self.pl.playing, |t| t.playing),
                };
                let id = if a.track_id.is_empty() { cur.clone() } else { a.track_id.clone() };
                if id != cur {
                    // One song apart around a boundary: pausing, resuming or a correction needn't move us to the other one.
                    let beside = self.about_to_reach(&id) || self.party.heard.as_ref().is_some_and(|h| h.0 == id && h.1.first() == Some(&cur));
                    if !host && beside && (a.action != "seek" || a.insert_next) {
                        if playing != self.pl.playing {
                            self.pl.toggle(ctx);
                        }
                        self.party.sent = Some(self.local_sent());
                        self.party_note(id, playing, a.position, at);
                        return;
                    }
                    // An action for a song we don't have (we joined mid-change, or missed it): ask for the full state.
                    self.party.send("request_sync", None);
                    return;
                }
                if self.party.held.take().is_some() {
                    self.party.sent = Some(self.local_sent());
                }
                // The server's own follow-ups to a song we are already playing are not anyone's doing.
                if !host && a.origin_user_id.is_empty() && self.party.starting.is_none() && self.pl.playing && playing {
                    return self.party_note(id, playing, a.position, at);
                }
                // A seek someone made is followed exactly; the host's corrections and tiny moves get the usual slack.
                if a.action == "seek" && !a.insert_next {
                    let clock = self.party.clock.lock().unwrap();
                    let was = self.party.target.as_ref().filter(|t| t.id == id).and_then(|t| clock.position_at(t.pos, t.at, t.playing));
                    let jumped = was.zip(clock.position_at(a.position, at, playing)).is_none_or(|(was, is)| (is - was).abs() >= HARD_SYNC_MS);
                    drop(clock);
                    self.party.exact |= jumped;
                }
                self.party.starting = None;
                (self.party.target, self.party.fresh) = (Some(Target { id, playing, pos: a.position, at }), true);
            }
            _ => {}
        }
    }

    fn party_modes(&mut self, modes: u32) {
        self.pl.set_modes(modes);
        self.party.modes = Some(modes);
    }

    /// Records where the room is without touching our player; the next periodic check compares against it.
    fn party_note(&mut self, id: String, playing: bool, pos: i64, at: i64) {
        self.party.target = Some(Target { id, playing, pos, at });
        (self.party.fresh, self.party.exact, self.party.checked) = (false, false, Some(Instant::now()));
    }

    /// `id` is our next song and the current one ends within `LOOSE_SYNC_MS`.
    fn about_to_reach(&self, id: &str) -> bool {
        let left = self.pl.song().map(|s| s.track()).and_then(|t| t.duration_sec).filter(|d| *d > 0).map(|d| d as f32 - self.pl.pos);
        self.pl.playing && left.is_some_and(|l| l * 1000. <= LOOSE_SYNC_MS as f32) && self.shared_upcoming().first().is_some_and(|t| t.id == id)
    }

    /// Replaces the songs after the current one with the room's.
    fn party_set_queue(&mut self, queue: &[pb::TrackInfo]) {
        if self.pl.song().is_none() {
            return;
        }
        let ids: Vec<String> = queue.iter().map(|t| t.id.clone()).collect();
        if self.shared_upcoming().iter().map(|t| &t.id).ne(ids.iter()) {
            // Our own copies stay in place of the room's, and what the room never saw stays after them.
            let local: Vec<Track> = (1..).map_while(|i| self.pl.upcoming(i)).collect();
            let cut = local.iter().position(|t| needs_stand_in(&t.source) && self.party.stand_in(t).is_none()).unwrap_or(local.len());
            let mut tracks: Vec<Track> = queue
                .iter()
                .map(|q| {
                    let own = local[..cut].iter().find(|t| t.id == q.id || self.party.stand_in(t).is_some_and(|s| s.id == q.id)).cloned();
                    // The room knows who queued it.
                    own.map_or_else(|| pb::to_track(q), |t| Track { added_by: q.suggested_by.clone(), ..t })
                })
                .collect();
            tracks.extend_from_slice(&local[cut..]);
            self.pl.set_upcoming(&tracks);
        }
        if let Some(s) = &mut self.party.sent {
            s.queue = ids;
        }
    }

    /// Reports local `Matching` / `SittingOut` transitions to the room for the current shared track.
    fn party_status_tick(&mut self) {
        let Some(vid) = self.current_shared().map(|t| t.id) else { return };
        if let Some((failed_id, reason)) = self.pl.party_failed.clone() {
            let matches_cur = failed_id == vid || self.pl.song().is_some_and(|s| s.id() == failed_id || s.vid() == failed_id);
            if matches_cur && self.party.sitting_out.as_ref().is_none_or(|(id, _)| id != &vid) {
                self.party.sitting_out = Some((vid.clone(), reason.clone()));
                self.party.starting = None;
                crate::toast::info("Couldn't load track — sitting this one out");
                self.party.send(
                    "track_status",
                    Some(&pb::TrackStatus {
                        user_id: String::new(),
                        track_id: vid.clone(),
                        track_revision: 0,
                        status: MemberStatus::SittingOut as u32,
                        reason,
                    }),
                );
                self.party.sent_status = Some((vid, MemberStatus::SittingOut));
            }
            return;
        }
        if self.party.sitting_out.is_some() {
            return;
        }
        let is_matching = self.pl.party_matching.is_some()
            || self.party.matching.as_ref().is_some_and(|(id, _)| self.pl.song().is_some_and(|s| s.id() == *id));
        if is_matching {
            if self.party.sent_status.as_ref() != Some(&(vid.clone(), MemberStatus::Matching)) {
                self.party.send(
                    "track_status",
                    Some(&pb::TrackStatus {
                        user_id: String::new(),
                        track_id: vid.clone(),
                        track_revision: 0,
                        status: MemberStatus::Matching as u32,
                        reason: String::new(),
                    }),
                );
                self.party.sent_status = Some((vid, MemberStatus::Matching));
            }
        } else if self.party.sent_status.as_ref() == Some(&(vid.clone(), MemberStatus::Matching)) && self.party.ready_sent != vid {
            self.party.send(
                "track_status",
                Some(&pb::TrackStatus {
                    user_id: String::new(),
                    track_id: vid.clone(),
                    track_revision: 0,
                    status: MemberStatus::Loading as u32,
                    reason: String::new(),
                }),
            );
            self.party.sent_status = Some((vid, MemberStatus::Loading));
        }
    }

    pub(crate) fn party_retry(&mut self, ctx: &Context) {
        self.party.sitting_out = None;
        self.party.ready_sent.clear();
        self.party.sent_status = None;
        self.party.exact = true;
        self.party.fresh = true;
        if let Some(vid) = self.current_shared().map(|t| t.id) {
            self.party.send(
                "track_status",
                Some(&pb::TrackStatus {
                    user_id: String::new(),
                    track_id: vid.clone(),
                    track_revision: 0,
                    status: MemberStatus::Loading as u32,
                    reason: String::new(),
                }),
            );
            self.party.sent_status = Some((vid, MemberStatus::Loading));
        }
        self.pl.retry_current(ctx);
    }

    /// Loads the room's song (paused, at its position) unless it is already the current one, then aims for the room's playback.
    fn party_follow(&mut self, ctx: &Context, track: Option<pb::TrackInfo>, queue: Vec<pb::TrackInfo>, playing: bool, pos: i64, at: i64) {
        let Some(t) = track.filter(|t| !t.id.is_empty()) else { return };
        if self.party.sitting_out.as_ref().is_some_and(|(id, _)| id == &t.id) {
            self.party_set_queue(&queue);
            (self.party.target, self.party.fresh) = (Some(Target { id: t.id, playing, pos, at }), true);
            return;
        }
        self.party.sitting_out = None;
        self.party.sent_status = None;
        // A queue restored from the last run has the song but no stream, so it is loaded too.
        if self.current_shared().is_none_or(|c| c.id != t.id) || !self.pl.loaded() {
            let existing = self.pl.snapshot().0;
            let keep = |q: &pb::TrackInfo| existing.iter().find(|e| e.id == q.id || self.party.stand_in(e).is_some_and(|s| s.id == q.id)).cloned().unwrap_or_else(|| pb::to_track(q));
            let list: Vec<Track> = std::iter::once(&t).chain(&queue).map(keep).collect();
            self.pl.play_tracks(ctx, &list, 0, false, None);
            self.pl.playing = false;
            self.party.ready_sent.clear();
            self.party.exact = true;
            self.party.starting = playing.then(|| (t.id.clone(), Instant::now()));
        } else {
            self.party.starting = None;
        }
        self.party.sent = Some(Sent { vid: t.id.clone(), playing: self.pl.playing, seeks: self.pl.seeks, ends: self.pl.ends, queue: vec![] });
        self.party.held = None;
        self.party_set_queue(&queue);
        (self.party.target, self.party.fresh) = (Some(Target { id: t.id, playing, pos, at }), true);
    }

    fn party_follow_tick(&mut self, ctx: &Context) {
        let Some(vid) = self.current_shared().map(|t| t.id) else { return };
        if self.party.sitting_out.as_ref().is_some_and(|(id, _)| id == &vid) {
            return;
        }
        self.party_apply(ctx, vid)
    }

    /// Brings the player to where the room is: exactly on a jump or a freshly loaded song, otherwise only past `LOOSE_SYNC_MS`.
    fn party_apply(&mut self, ctx: &Context, vid: String) {
        if !self.pl.loaded() {
            return;
        }
        if self.party.ready_sent != vid {
            if !self.pl.primed() {
                return ctx.request_repaint_after(Duration::from_millis(50));
            }
            self.party.lap("song loaded");
            self.party.id("buffer_ready", &vid);
            self.party.ready_sent = vid.clone();
        }
        let any_matching = self.party.room.as_ref().is_some_and(|r| r.member_status.values().any(|(s, _)| *s == MemberStatus::Matching));
        let start_timeout = if any_matching { MATCH_START_TIMEOUT } else { START_TIMEOUT };
        if let Some((_, since)) = self.party.starting.as_ref().filter(|s| s.0 == vid) {
            if since.elapsed() < start_timeout {
                return ctx.request_repaint_after(Duration::from_millis(250));
            }
            // The go-ahead got lost: start from where the song was held.
            self.party.starting = None;
            let at = self.party.clock.lock().unwrap().now().unwrap_or(0);
            if let Some(t) = &mut self.party.target {
                t.at = at;
                self.party.fresh = true;
            }
        }
        // A stalled stream falls behind on its own; seeking would only make it load again.
        let host = self.party.room.as_ref().is_some_and(Room::is_host);
        let check = (host || self.opts.party_auto_sync) && !self.pl.buffering() && !self.party.reconnecting;
        let party = &mut self.party;
        let Some(t) = party.target.as_ref().filter(|t| t.id == vid) else { return };
        let steady = t.playing && self.pl.playing;
        if !(party.fresh || (check && steady && party.checked.is_none_or(|c| c.elapsed() >= if host { DRIFT_CHECK } else { GUEST_CHECK }))) {
            return;
        }
        // Without the room's clock the position would be a stale one; the first pong brings it.
        let Some(want) = party.clock.lock().unwrap().position_at(t.pos, t.at, t.playing) else {
            return ctx.request_repaint_after(Duration::from_millis(50));
        };
        let fresh = party.fresh;
        let exact = std::mem::take(&mut party.exact);
        (party.fresh, party.checked) = (false, Some(Instant::now()));
        // What is audible: while scrubbing, `pos` follows the pointer.
        let have = (self.pl.heard() * 1000.) as i64;
        if host && !fresh {
            if (want - have).abs() > HOST_DRIFT_MS {
                let at = party.clock.lock().unwrap().now();
                party.action("correct", &vid, have as f32 / 1000., None, vec![]);
                party.target = at.map(|at| Target { id: vid, playing: true, pos: have, at });
            }
            return;
        }
        let playing = t.playing;
        if exact || (want - have).abs() > LOOSE_SYNC_MS {
            self.pl.seek(want as f32 / 1000.);
        }
        if playing != self.pl.playing {
            self.pl.toggle(ctx);
        }
        // What the room told us is not ours to announce back.
        if let Some(s) = &mut party.sent {
            (s.playing, s.seeks) = (self.pl.playing, self.pl.seeks);
        }
    }

    /// Tells the room what changed in our player: a new song (with the queue), play or pause, a seek, or the queue.
    fn party_announce(&mut self, ctx: &Context) {
        if self.off_air() {
            // Forget what was sent, so coming back to a shared song announces it again.
            (self.party.target, self.party.held, self.party.starting) = (None, None, None);
            if let Some(s) = &mut self.party.sent {
                s.vid.clear();
                // A song end out here is not what brings us back.
                s.ends = self.pl.ends;
            }
            return;
        }
        let Some(song) = self.current_shared() else { return };
        let now = self.local_sent();
        let Some(last) = self.party.sent.clone() else { return self.party.sent = Some(now) };
        if now == last {
            self.party.held = None;
            return;
        }
        if self.party.sitting_out.as_ref().is_some_and(|(id, _)| id == &now.vid) {
            if now.vid == last.vid && now.queue != last.queue {
                let queue = self.shared_upcoming().iter().map(|t| pb::track(t, &t.id)).collect();
                self.party.action("sync_queue", "", 0., None, queue);
            }
            self.party.sent = Some(now);
            return;
        }
        let guest = self.party.room.as_ref().is_some_and(|r| !r.is_host());
        if guest && now.ends != last.ends && now.vid != last.vid && self.party.heard.as_ref().is_some_and(|h| h.0 == now.vid) {
            return (self.party.sent, self.party.held) = (Some(now), None);
        }
        if guest && now.ends != last.ends {
            match natural_end(&last, &now, self.party.held.as_ref().map(|(s, at)| (s, at.elapsed()))) {
                End::Wait => {
                    self.party.held.get_or_insert_with(|| (now, Instant::now()));
                    return;
                }
                End::Quiet => return (self.party.sent, self.party.held) = (Some(now), None),
                End::Announce => {}
            }
        }
        // The song can be well under way by the time we tell the room: after a hold, or a stand-in that arrived late.
        let late = self.party.held.take().is_some() || (self.pl.song().is_some_and(|s| needs_stand_in(s.source())) && self.pl.pos > 1.);
        let connected_n = self.party.room.as_ref().map_or(0, |r| r.members.iter().filter(|m| m.connected).count());
        let start = new_song(&last, &now, !guest, late, self.pl.buffering(), connected_n >= 2);
        let waits = now.vid != last.vid && start == Start::Together;
        let (vid, pos) = (now.vid.clone(), self.pl.pos);
        if now.vid != last.vid {
            self.party.sitting_out = None;
            self.party.reactions.clear();
            self.party.sent_status = None;
            if let Some(room) = &mut self.party.room {
                room.member_status.clear();
            }
        }
        let party = &self.party;
        if now.vid != last.vid {
            let info = pb::track(&song, &vid);
            let queue = self.shared_upcoming().iter().map(|t| pb::track(t, &t.id)).collect();
            party.action(if start == Start::Flow { "advance" } else { "change_track" }, &vid, if start == Start::Flow { pos } else { 0. }, Some(info), queue);
            // The server starts a new song playing.
            if !now.playing {
                party.action("pause", &vid, pos, None, vec![]);
            } else if start == Start::Late {
                party.action("seek", &vid, pos, None, vec![]);
            }
        } else {
            if now.playing != last.playing {
                party.action(if now.playing { "play" } else { "pause" }, &vid, pos, None, vec![]);
            }
            if now.seeks != last.seeks {
                party.action("seek", &vid, pos, None, vec![]);
            }
            if now.queue != last.queue {
                let queue = self.shared_upcoming().iter().map(|t| pb::track(t, &t.id)).collect();
                party.action("sync_queue", "", 0., None, queue);
            }
        }
        if now.vid != last.vid || now.playing != last.playing || now.seeks != last.seeks {
            // Our own broadcast is ignored, so record here where the room now is.
            let pos = if waits { 0 } else { (pos * 1000.) as i64 };
            let at = self.party.clock.lock().unwrap().now();
            self.party.target = at.map(|at| Target { id: vid.clone(), playing: now.playing, pos, at });
            self.party.fresh = false;
            self.party.starting = None;
        }
        let mut now = now;
        if waits {
            self.pl.toggle(ctx);
            now.playing = false;
            self.party.starting = Some((vid, Instant::now()));
            self.party.ready_sent.clear();
        }
        (self.party.sent, self.party.dirty) = (Some(now), true);
    }
}

const POP_W: f32 = 320.;

/// A ring with a plus: room for someone. The plus is two polygons: a "+" glyph does not sit centred, and egui snaps
/// lines and rects to the pixel grid, which pushes something this small off centre.
pub(crate) fn empty_seat(p: &egui::Painter, c: egui::Pos2, r: f32, ring: egui::Color32, plus: egui::Color32) {
    p.circle_stroke(c, r, egui::Stroke::new(1.5, ring));
    let (arm, half) = (r * 0.42, 0.75);
    for v in [vec2(arm, half), vec2(half, arm)] {
        let corners = vec![c - v, c + vec2(v.x, -v.y), c + v, c + vec2(-v.x, v.y)];
        p.add(egui::Shape::convex_polygon(corners, plus, egui::Stroke::NONE));
    }
}

/// Small caps label over a section, as in the mockup.
pub(crate) fn label(p: &egui::Painter, t: &crate::theme::Theme, at: egui::Pos2, w: f32, text: &str) {
    trunc(p, at, w, &text.to_uppercase(), font_w(10.5, Weight::Semi), t.tf);
}

pub(crate) fn paint_bubble_ring(
    ctx: &Context,
    p: &egui::Painter,
    c: egui::Pos2,
    r: f32,
    alpha: f32,
    color: egui::Color32,
) {
    let pulse = if reduced_motion() {
        0.7
    } else {
        ctx.request_repaint_after(Duration::from_millis(40));
        0.5 + 0.5 * (ctx.input(|i| i.time) * std::f64::consts::TAU / 1.4).sin() as f32
    };
    p.circle_stroke(
        c,
        r + 1.5 + pulse * 1.5,
        egui::Stroke::new(1.5, color.gamma_multiply(alpha * (0.35 + 0.45 * pulse))),
    );
}

/// Floating reaction emojis rendered outside the pill's clip rect.
pub(crate) fn paint_reactions(
    ui: &egui::Ui,
    pill: Rect,
    reactions: &[ActiveReaction],
    positions: &[(String, egui::Pos2)],
    color: egui::Color32,
) {
    if reactions.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    let scr = ctx.content_rect();
    let rp = ui.painter().clone().with_clip_rect(scr);
    let still = reduced_motion();
    let dir = if pill.min.y - scr.min.y < 52. { 1. } else { -1. };
    for rx in reactions {
        let elapsed = rx.started.elapsed().as_secs_f32();
        if elapsed >= REACTION_LIFETIME {
            continue;
        }
        let t = (elapsed / REACTION_LIFETIME).clamp(0., 1.);
        let base = positions.iter().find(|(id, _)| *id == rx.user_id).map_or_else(|| pill.center(), |(_, pt)| *pt);
        let alpha = if t > 0.72 { ((1. - t) / 0.28).clamp(0., 1.) } else if t < 0.1 { (t / 0.1).clamp(0., 1.) } else { 1. };
        let (dx, dy, scale) = if still {
            (rx.seed * 8., dir * (pill.height() * 0.5 + 14.), 1.)
        } else {
            ctx.request_repaint();
            let ease = ease_out(t);
            let sway = (t * std::f32::consts::TAU * 1.2 + rx.seed * 2.).sin() * 6. + rx.seed * 10.;
            let travel = dir * (10. + ease * 36.);
            let sc = if t < 0.12 { 0.6 + 0.4 * ease_out(t / 0.12) } else { 1. };
            (sway, travel, sc)
        };
        let pos = pos2(base.x + dx, base.y + dy);
        rp.text(pos, Align2::CENTER_CENTER, &rx.emoji, font(16. * scale), color.gamma_multiply(alpha));
    }
}

/// Rounded button; `strong` is the filled primary style.
pub(crate) fn btn(ui: &egui::Ui, t: &crate::theme::Theme, key: &str, r: Rect, text: &str, strong: bool) -> bool {
    if crate::glass::liquid_on() {
        if crate::liquid::is_on_glass() {
            let fill = if strong { t.tx } else { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) };
            let fg = if strong { t.s0 } else { t.tx };
            let (resp, gel) = crate::liquid::plain_press_button(ui, t, ("party", key), r, r.height() * 0.5, fill, true);
            ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, text, font_w(13. * gel.scale, Weight::Semi), fg);
            return resp.clicked();
        }
        return crate::liquid::desktop_pill_button(ui, t, ("party", key), r, text, strong.then_some(t.tx), if strong { t.s0 } else { t.tx }, 13.).clicked();
    }
    let hit = press(ui, ("party", key), r);
    let (bg, fg) = if strong { (t.tx, t.s0) } else { (if hit.hovered() { t.s1 } else { t.s3 }, t.tx) };
    ui.painter().rect_filled(r, rad(10.), bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font_w(13., Weight::Semi), fg);
    hit.clicked()
}


impl App {
    /// Titlebar button beside the account pill: the party icon, or while a party is live the listeners as bubbles in a pill
    /// (they grow in as people join, shift to make room and shrink out as they leave). `right` is its right edge; returns
    /// its width.
    /// `glass`: the pill sits on artwork rather than the titlebar, so its round ends are not painted back over.
    pub fn party_button(&mut self, ui: &mut egui::Ui, right: f32, cy: f32, glass: bool) -> f32 {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let open = self.party_open.is_some();
        let me_pic = self.my_avatar();
        let secs = |s: f32| if reduced_motion() { 0. } else { s };
        let spring = |x| bezier(0.3, 1.25, 0.5, 1., x);
        // An approval the server never answered with a join is given up on.
        self.party.letting_in.retain(|q| q.1.elapsed() < Duration::from_secs(10));
        match &self.party.room {
            Some(r) => {
                // Those waiting to be let in take a seat too, after everyone who is in.
                let asking = self.party.letting_in.iter().map(|q| &q.0).chain(&r.requests).filter(|q| !r.members.iter().any(|m| m.connected && m.id == q.0)).cloned();
                let live: Vec<(String, String, String)> = r.members.iter().filter(|m| m.connected)
                    .map(|m| (m.id.clone(), m.name.clone(), if m.avatar.is_empty() && m.id == r.me { me_pic.clone() } else { m.avatar.clone() }))
                    .chain(asking)
                    .take(MAX as usize)
                    .collect();
                bubbles::sync(&mut self.party.faces, &mut self.party.serial, &live, &r.host_id);
            }
            None => bubbles::sync(&mut self.party.faces, &mut self.party.serial, &[], ""),
        }
        // How far in each face is; those who left stay until they have shrunk away.
        let mut ks = vec![];
        self.party.faces.retain_mut(|f| {
            let to = (!f.gone && !f.fresh) as u8 as f32;
            if std::mem::take(&mut f.fresh) {
                ctx.request_repaint();
            }
            let k = tween(&ctx, Id::unique(("party-face", f.serial)), to, secs(0.28), ease_out);
            let keep = !f.gone || k > 0.001;
            if keep {
                ks.push(k);
            }
            keep
        });
        // Alone in the party, an empty circle sits beside your picture; it tucks away when someone else arrives.
        let inside = self.party.room.is_some();
        let alone = inside && self.party.faces.iter().filter(|f| !f.gone).count() <= 1;
        // Out of a party this is the plain round button, so the pill grows out of it and closes back into it.
        let (x0, w) = if inside {
            let here = self.party.faces.iter().filter(|f| !f.gone).map(|f| f.at);
            bubbles::capsule(here.chain(alone.then_some(bubbles::SPACE)))
        } else {
            (-bubbles::R, 2. * bubbles::R)
        };
        let (x0, w) = (tween(&ctx, Id::unique("party-pill-x"), x0, secs(0.42), spring), tween(&ctx, Id::unique("party-pill-w"), w, secs(0.42), spring));
        let rect = Rect::from_min_size(pos2(right - w, cy - bubbles::R), vec2(w, 2. * bubbles::R));
        self.party_btn = rect;
        let resp = press(ui, "party-btn", rect);
        let bg = if open { t.s3 } else if resp.hovered() { t.s2 } else { t.s0 };
        let liquid_pill = crate::glass::liquid_on() && !glass;
        let mut btn_bd = None;
        if glass {
            // On the fullscreen player: the same translucent disc as the buttons beside it.
            ui.painter().rect_filled(rect, rad(bubbles::R), egui::Color32::WHITE.gamma_multiply(if open { 0.3 } else if resp.hovered() { 0.24 } else { 0.14 }));
        } else if liquid_pill {
            let pe = crate::liquid::PressEffect::update(ui, &resp, 1.0);
            let body = pe.rect;
            let tint = open.then(|| (crate::liquid::SurfaceColors::glass_strong_fill(t.dark as u8 as f32), 0.0));
            let bd = crate::liquid::surface_adaptive(
                ui.painter(),
                &t,
                resp.id,
                body,
                crate::glass::capsule((body.width(), body.height())),
                bubbles::R,
                crate::liquid::MaterialKind::Regular,
                1.0,
                Some(&pe),
                tint,
                true,
            );
            if pe.hover > 0.005 && !open {
                ui.painter().rect_filled(
                    body,
                    rad(bubbles::R),
                    crate::liquid::SurfaceColors::glass_fill(bd.darkness).gamma_multiply(pe.hover * 0.7),
                );
            }
            btn_bd = Some(bd);
        } else if open || resp.hovered() {
            ui.painter().rect_filled(rect, rad(bubbles::R), bg);
        }
        // The party icon shrinks away as the bubbles arrive, and comes back as they leave.
        let out = tween(&ctx, Id::unique("party-out"), !inside as u8 as f32, secs(0.28), ease_out);
        if out > 0.001 {
            let on = self.sp.group.is_some();
            let mut ink = if open || on { t.tx } else { t.tm };
            if let Some(bd) = btn_bd {
                if !open {
                    ink = bd.adapt_ink(&t, ink);
                }
            }
            icon_scaled(ui, if on { icon!("partyf") } else { icon!("party") }, rect.center(), 16., 0.5 + 0.5 * out, ink.gamma_multiply(out));
        }
        // Everything in the pill is clipped to it, so faces on the move never show outside.
        let mut face_centers: Vec<(String, egui::Pos2)> = Vec::with_capacity(self.party.faces.len());
        ui.scope(|ui| {
            ui.shrink_clip_rect(rect);
            let host_x = rect.min.x - x0;
            // The same empty circle as the panel's "Waiting for friends" row.
            let ik = tween(&ctx, Id::unique("party-alone"), alone as u8 as f32, secs(0.28), ease_out);
            if ik > 0.001 {
                let c = pos2(host_x + bubbles::SPACE[0], cy);
                let r = bubbles::SPACE[2] / 2. * (0.3 + 0.7 * ik);
                // On glass the theme's surfaces show as a tinted ring against the translucent white pill, so it is white too.
                let white = |a: f32| egui::Color32::WHITE.gamma_multiply(a);
                let (ring, plus) = if glass { (white(0.2), white(0.65)) } else { (if open { t.tf } else { t.s3 }, t.tf) };
                empty_seat(ui.painter(), c, r - 0.75, ring.gamma_multiply(ik), plus.gamma_multiply(ik));
            }
            // Outer bubbles first, so the host ends up on top.
            let mut order: Vec<usize> = (0..self.party.faces.len()).collect();
            order.sort_by(|&a, &b| self.party.faces[b].at[0].abs().total_cmp(&self.party.faces[a].at[0].abs()));
            for i in order {
                let (f, k) = (&self.party.faces[i], ks[i]);
                let [x, y, d] = std::array::from_fn(|j| tween(&ctx, Id::unique(("party-seat", f.serial, j)), f.at[j], secs(0.42), spring));
                let c = pos2(host_x + x, cy + y);
                let r = d / 2. * (0.3 + 0.7 * k);
                if !f.gone {
                    face_centers.push((f.id.clone(), c));
                }
                // Still asking to join: see-through, slowly blinking.
                let asking = self.party.room.as_ref().is_some_and(|r| r.requests.iter().any(|q| q.0 == f.id) && !r.members.iter().any(|m| m.connected && m.id == f.id));
                let st = self.party.room.as_ref().and_then(|rm| rm.member_status.get(&f.id).map(|(s, _)| *s));
                let sitting = !asking && st == Some(MemberStatus::SittingOut);
                let loading_or_matching = !asking
                    && !sitting
                    && (matches!(st, Some(MemberStatus::Matching | MemberStatus::Loading))
                        || self.party.room.as_ref().is_some_and(|rm| rm.waiting.contains(&f.id)));
                // Eased, so an approved bubble fades up to solid.
                let see_through = tween(&ctx, Id::unique(("party-asking", f.serial)), asking as u8 as f32, secs(0.28), ease_out);
                let blink = if !asking || reduced_motion() {
                    0.5
                } else {
                    ctx.request_repaint_after(Duration::from_millis(40));
                    0.5 + 0.2 * (ui.input(|i| i.time) * std::f64::consts::TAU / 1.6).sin() as f32
                };
                let dim = if sitting { 0.38 } else { 1. };
                let solid = (1. - see_through * (1. - blink)) * dim;
                ui.scope(|ui| {
                    ui.set_opacity(k.clamp(0., 1.) * solid);
                    // A ring in the pill's colour: overlaps look carved out. A see-through pill would show the ring, so none there.
                    if !glass && !liquid_pill {
                        ui.painter().circle_filled(c, r + 1.5, bg);
                    }
                    self.avatar(ui, Some(f.avatar.as_str()).filter(|u| !u.is_empty()), c, r, Some(&f.name));
                });
                if loading_or_matching {
                    let ring_col = if glass { egui::Color32::WHITE } else { t.ax };
                    paint_bubble_ring(&ctx, ui.painter(), c, r, k.clamp(0., 1.), ring_col);
                }
            }
            // The clip is a rectangle: the round ends are cut by painting the titlebar back over the corners.
            if !glass && !liquid_pill && !self.party.faces.is_empty() {
                round_top_corners(ui.painter(), rect, bubbles::R, t.s0);
                round_bottom_corners(ui.painter(), rect, bubbles::R, t.s0);
            }
        });
        paint_reactions(ui, rect, &self.party.reactions, &face_centers, t.tx);
        let clicked = resp.clicked();
        crate::tip::Tip::tip_unless(resp, open, &t, "Listening party");
        if clicked {
            if open {
                self.party_open = None;
            } else {
                (self.palette, self.ctx_menu, self.lib_menu, self.vol_open, self.me_menu) = (None, None, false, false, None);
                self.party_open = Some(ui.input(|i| i.time));
            }
        }
        w
    }

    /// The party popover under its button: start or join when not in one; invite, listeners, requests and settings when in one.
    pub fn party_popover(&mut self, ctx: &egui::Context) {
        let liquid = crate::glass::liquid_on();
        let mut open = self.party_open.is_some();
        if !liquid && !open {
            return;
        }
        if open && (self.palette_live() || self.me_menu.is_some() || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
            self.party_open = None;
            open = false;
        }
        if !liquid && !open {
            return;
        }
        let (t, now) = (self.t, ctx.input(|i| i.time));
        let k = if let Some(t0) = self.party_open {
            if reduced_motion() { 1. } else { ease_out((((now - t0) / 0.14) as f32).min(1.)) }
        } else {
            0.
        };
        if open && k < 1. {
            ctx.request_repaint();
        }
        let scr = ctx.content_rect();
        let has_btn = self.party_btn.is_positive() && self.party_btn.is_finite();
        let pad = 14.;
        // Laid out top-down; the height is measured on the way and used next frame (the first frame draws transparent).
        let id = Id::unique("party-h");
        let h = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.);
        if !open && h <= 0. {
            return;
        }
        let anchored = crate::liquid::popover_anchor(scr, self.party_btn, vec2(POP_W, h.max(1.)));
        let (x0, full_y) = (anchored.min.x, anchored.min.y);
        let full_rect = Rect::from_min_size(anchored.min, vec2(POP_W, h));
        // Not on the press that opened it from the settings.
        if open && h > 0. && self.party_open != Some(now) && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !full_rect.contains(p) && (!has_btn || !self.party_btn.contains(p)))) {
            self.party_open = None;
            open = false;
        }
        let morph = if liquid {
            let anchor = if has_btn { self.party_btn } else { Rect::from_center_size(pos2(x0 + POP_W * 0.5, full_y), vec2(32., 32.)) };
            let target = anchored;
            let m = crate::liquid::popup_morph(ctx, Id::unique("party-pop"), open, anchor, target, 18.);
            if !open && !m.live {
                return;
            }
            Some(m)
        } else {
            None
        };
        let non_liquid_rect = Rect::from_min_size(pos2(x0, full_y + 6. * (1. - k)), vec2(POP_W, h));
        let name = self.party_name();
        let my_pic = self.my_avatar();
        // What peers get: only a picture held here, never a YouTube URL their apps would then fetch from Google.
        let party_pic = self.party_avatar();
        let mut act: Option<Box<dyn FnOnce(&mut App)>> = None;
        if open {
            crate::modal::popup(ctx, full_rect);
        }
        let area_pos = morph.map_or(non_liquid_rect.min, |m| m.rect.min);
        egui::Area::new(Id::unique("party-pop")).order(egui::Order::Foreground).interactable(open).fixed_pos(area_pos).show(ctx, |ui| {
            if open {
                ui.allocate_rect(morph.map_or(non_liquid_rect, |m| m.rect), egui::Sense::click_and_drag());
            }
            let mut draw_body = |ui: &mut egui::Ui, box_rect: Rect| {
                let p = ui.painter().clone();
                let on_glass = crate::liquid::is_on_glass();
                let chip_bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
                let chip_bg2 = if on_glass { crate::liquid::SurfaceColors::glass_strong_fill(t.dark as u8 as f32) } else { t.s3 };
                let (l, w) = (box_rect.min.x + pad, POP_W - 2. * pad);
                let mut y = box_rect.min.y + pad;
                let live = self.party.room.as_ref().map(|r| r.members.iter().filter(|m| m.connected).count());
                icon(ui, icon!("partyf"), pos2(l + 9., y + 11.), 18., t.tx);
                trunc(&p, pos2(l + 26., y + 11.), w - 26. - 90., if self.sp.group.is_some() { "SyncPlay" } else { "Listening party" }, font_w(15., Weight::Bold), t.tx);
                // Head count at the right of the title.
                if self.party.reconnecting && live.is_some() {
                    p.text(pos2(l + w, y + 11.), Align2::RIGHT_CENTER, "Reconnecting…", font_w(12., Weight::Semi), t.tm);
                } else if let Some(n) = live {
                    let n = format!("{n} of {MAX}");
                    let nx = l + w - text_w(&p, &n, font_w(12., Weight::Semi));
                    p.text(pos2(l + w, y + 11.), Align2::RIGHT_CENTER, &n, font_w(12., Weight::Semi), t.tx);
                    icon(ui, icon!("group"), pos2(nx - 11., y + 11.), 15., t.tm);
                }
                y += 22. + 12.;
                match &self.party.room {
                    Some(room) => {
                        let host = room.is_host();
                        let others = room.members.iter().filter(|m| m.connected && m.id != room.me).count();
                        let left = (MAX as usize).saturating_sub(room.members.len());
                        // The code to share, first: it is what you open this for.
                        let link = invite_url(&room.code);
                        let code_r = Rect::from_min_size(pos2(l, y), vec2(w, 56.));
                        p.rect_filled(code_r, rad(12.), chip_bg);
                        label(&p, &t, pos2(l + 14., y + 17.), w - 28., &if left == 0 { "Invite link · full".to_string() } else { format!("Invite link · {left} left") });
                        trunc(&p, pos2(l + 14., y + 37.), w - 28., link.split_once("://").map_or(link.as_str(), |s| s.1), egui::FontId::monospace(13.), t.tx);
                        y += 56. + 10.;
                        let qr = crate::modal::paint_qr(&p, ctx.pixels_per_point(), &link, pos2(l, y), 96.);
                        let g = p.layout("Scan the code, or send the link, to invite someone.".into(), font(12.), t.tm, w - qr - 12.);
                        p.galley(pos2(l + qr + 12., y + 2.), g, t.tm);
                        let cw = text_w(&p, "Copy invite link", font_w(13., Weight::Semi)) + 24.;
                        if btn(ui, &t, "copy", Rect::from_min_size(pos2(l + qr + 12., y + qr - 32.), vec2(cw, 32.)), "Copy invite link", false) {
                            ctx.copy_text(link);
                            crate::toast::info("Invite link copied");
                        }
                        y += qr + 10.;

                        if self.off_air() && self.pl.song().is_some_and(|s| self.party.matches.contains_key(&s.track().id)) {
                            trunc(&p, pos2(l, y + 8.), w, "Guests can't hear this song", font(12.5), t.tm);
                            y += 24.;
                        }
                        label(&p, &t, pos2(l, y + 6.), w, "Listeners");
                        y += 14.;
                        for m in &room.members {
                            let cy = y + 22.;
                            let you = m.id == room.me;
                            let row = Rect::from_min_size(pos2(l, y), vec2(w, 44.));
                            if !m.connected {
                                // Offline: a flat grey disc instead of the picture.
                                p.circle_filled(pos2(l + 16., cy), 16., chip_bg2);
                                p.text(pos2(l + 16., cy), Align2::CENTER_CENTER, m.name.chars().next().unwrap_or('?').to_uppercase().to_string(), font_w(11., Weight::Semi), t.tf);
                            } else {
                                let pic = Some(if m.avatar.is_empty() && you { my_pic.as_str() } else { m.avatar.as_str() }).filter(|u| !u.is_empty());
                                self.avatar(ui, pic, pos2(l + 16., cy), 16., Some(&m.name));
                            }
                            let status = room.member_status.get(&m.id).map(|(s, _)| *s);
                            let you_sitting = you && (self.party.sitting_out.is_some() || status == Some(MemberStatus::SittingOut));
                            let state = if !m.connected {
                                "Offline".to_string()
                            } else if status == Some(MemberStatus::SittingOut) || you_sitting {
                                "Sitting out".to_string()
                            } else if status == Some(MemberStatus::Matching) {
                                "Matching…".to_string()
                            } else if status == Some(MemberStatus::Loading) || room.waiting.contains(&m.id) {
                                "Loading…".to_string()
                            } else if you && !host && self.party.stray() {
                                "Out of sync".to_string()
                            } else if let Some((_, ms)) = room.drifting.iter().find(|d| d.0 == m.id && m.id != room.host_id) {
                                format!("Out of sync ({:+.1}s)", *ms as f32 / 1000.)
                            } else {
                                "Synced".to_string()
                            };
                            // Every row keeps the trailing slot (the host's crown, or a remove button on hover), so the states line up.
                            let mut right = l + w - 34.;
                            let mut state = state;
                            if you_sitting {
                                let bw = text_w(&p, "Retry", font_w(12.5, Weight::Semi)) + 20.;
                                if btn(ui, &t, "retry-track", Rect::from_min_size(pos2(right - bw, cy - 13.), vec2(bw, 26.)), "Retry", true) {
                                    let c = ctx.clone();
                                    act = Some(Box::new(move |a: &mut App| a.party_retry(&c)));
                                }
                                right -= bw + 8.;
                            }
                            // Out of step with auto sync off: the host's row gets a button that brings you to them.
                            let off = !host && !self.opts.party_auto_sync && (self.party.stray() || room.drifting.iter().any(|d| d.0 == room.me));
                            if off && m.id == room.host_id {
                                let bw = text_w(&p, "Sync", font_w(12.5, Weight::Semi)) + 24.;
                                if btn(ui, &t, "resync", Rect::from_min_size(pos2(right - bw, cy - 13.), vec2(bw, 26.)), "Sync", true) {
                                    act = Some(Box::new(|a: &mut App| a.party.resync()));
                                }
                                right -= bw + 8.;
                                state.clear();
                            }
                            if !you_sitting {
                                if let Some((_, ms)) = room.drifting.iter().find(|d| d.0 == m.id).filter(|_| you && !host && m.connected) {
                                    state = format!("{:.1}s {}", ms.abs() as f32 / 1000., if *ms > 0 { "ahead" } else { "behind" });
                                }
                            }
                            let sw = text_w(&p, &state, font(12.));
                            let nw = right - sw - 10. - (l + 42.);
                            let dim = if m.connected { t.tx } else { t.tm };
                            trunc(&p, pos2(l + 42., cy - 8.), nw, &if you { format!("{} (you)", m.name) } else { m.name.clone() }, font_w(13., Weight::Semi), dim);
                            trunc(&p, pos2(l + 42., cy + 9.), nw, if m.id == room.host_id { "Host" } else { "Guest" }, font(11.5), t.tm);
                            p.text(pos2(right, cy), Align2::RIGHT_CENTER, &state, font(12.), t.tm);
                            if m.id == room.host_id {
                                icon(ui, icon!("crown"), pos2(l + w - 14., cy), 15., t.ax);
                            } else if host && !you && ui.rect_contains_pointer(row) {
                                let kick_hit = if on_glass {
                                    crate::liquid::desktop_icon_button(ui, &t, ("party-kick", &m.id), Rect::from_center_size(pos2(l + w - 14., cy), vec2(28., 28.)), icon!("x"), 14., crate::liquid::MaterialKind::Regular, None, t.tm, false)
                                } else {
                                    icon_button(ui, &t, ("party-kick", &m.id), pos2(l + w - 14., cy), 28., icon!("x"), 14., t.tm)
                                };
                                if kick_hit.clicked() {
                                    let id = m.id.clone();
                                    act = Some(Box::new(move |a: &mut App| a.party.kick(&id)));
                                }
                            }
                            y += 44.;
                        }
                        // People at the door follow the listeners (three at a time), so everyone not yet in is in one place.
                        if host && !room.requests.is_empty() {
                            label(&p, &t, pos2(l, y + 6.), w - 30., "Wants to join");
                            p.text(pos2(l + w, y + 6.), Align2::RIGHT_CENTER, room.requests.len().to_string(), font_w(10.5, Weight::Semi), t.tf);
                            y += 14.;
                            for (i, (id, title, pic)) in room.requests.iter().take(3).enumerate() {
                                let cy = y + 22.;
                                self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), pos2(l + 16., cy), 16., Some(title));
                                let yw = text_w(&p, "Accept", font_w(12.5, Weight::Semi)) + 24.;
                                let yes = Rect::from_min_size(pos2(l + w - yw, cy - 13.), vec2(yw, 26.));
                                let no_c = pos2(yes.min.x - 6. - 13., cy);
                                trunc(&p, pos2(l + 42., cy), no_c.x - 13. - 8. - (l + 42.), title, font_w(13., Weight::Semi), t.tx);
                                let no_hit = press(ui, ("party-no", i), Rect::from_center_size(no_c, vec2(26., 26.)));
                                p.circle_filled(no_c, 13., if no_hit.hovered() { if on_glass { chip_bg2 } else { t.s2 } } else { chip_bg2 });
                                icon(ui, icon!("x"), no_c, 12., t.tm);
                                let yes_hit = press(ui, ("party-yes", i), yes);
                                p.rect_filled(yes, rad(13.), if yes_hit.hovered() { t.tx.gamma_multiply(0.88) } else { t.tx });
                                p.text(yes.center(), Align2::CENTER_CENTER, "Accept", font_w(12.5, Weight::Semi), t.s0);
                                if let Some(ok) = [(yes_hit.clicked(), true), (no_hit.clicked(), false)].into_iter().find(|c| c.0).map(|c| c.1) {
                                    let id = id.clone();
                                    act = Some(Box::new(move |a: &mut App| a.party.answer_join(&id, ok)));
                                }
                                y += 44.;
                            }
                            if room.requests.len() > 3 {
                                p.text(pos2(l + 42., y + 4.), Align2::LEFT_CENTER, format!("+{} more waiting", room.requests.len() - 3), font(12.), t.tm);
                                y += 16.;
                            }
                            y += 4.;
                        }

                        if others == 0 && room.requests.is_empty() {
                            let c = pos2(l + 16., y + 22.);
                            empty_seat(&p, c, 15., chip_bg2, t.tf);
                            trunc(&p, pos2(l + 42., y + 22.), w - 42., "Waiting for friends…", font(13.), t.tm);
                            y += 44.;
                        }

                        y += 4.;
                        label(&p, &t, pos2(l, y + 6.), w, "React");
                        y += 16.;
                        let rgap = 6.;
                        let rbw = (w - rgap * 5.) / 6.;
                        let rbh = 32.;
                        for (idx, emoji) in REACTIONS.iter().enumerate() {
                            let br = Rect::from_min_size(pos2(l + idx as f32 * (rbw + rgap), y), vec2(rbw, rbh));
                            if on_glass {
                                let (hit, gel) = crate::liquid::plain_press_button(ui, &t, ("party-react", idx), br, 8., chip_bg, true);
                                p.text(gel.rect.center(), Align2::CENTER_CENTER, *emoji, font(15. * gel.scale), t.tx);
                                if hit.clicked() {
                                    let em = (*emoji).to_string();
                                    act = Some(Box::new(move |a: &mut App| a.party.react(&em)));
                                }
                            } else {
                                let hit = press(ui, ("party-react", idx), br);
                                p.rect_filled(br, rad(8.), if hit.hovered() { t.s1 } else { t.s3 });
                                p.text(br.center(), Align2::CENTER_CENTER, *emoji, font(15.), t.tx);
                                if hit.clicked() {
                                    let em = (*emoji).to_string();
                                    act = Some(Box::new(move |a: &mut App| a.party.react(&em)));
                                }
                            }
                        }
                        y += rbh + 6.;

                        if host {
                            y += 6.;
                            label(&p, &t, pos2(l, y + 6.), w, "Host options");
                            y += 14.;
                            let cy = y + 20.;
                            trunc(&p, pos2(l, cy), w - 56., "Let people in automatically", font_w(13., Weight::Semi), t.tx);
                            let mut on = self.opts.party_auto_accept;
                            if crate::settings::toggle(ui, &t, "party-auto", l + w, cy, &mut on) {
                                act = Some(Box::new(move |a: &mut App| a.opts.party_auto_accept = on));
                            }
                            y += 40.;
                        }
                        y += 10.;
                        if host && self.party.confirm_end {
                            let g = p.layout(format!("This ends the party for {others} other{}.", if others == 1 { "" } else { "s" }), font(12.5), t.tm, w);
                            let gh = g.size().y;
                            p.galley(pos2(l, y), g, t.tm);
                            y += gh + 6.;
                            let half = (w - 6.) / 2.;
                            if btn(ui, &t, "keep", Rect::from_min_size(pos2(l, y), vec2(half, 36.)), "Keep going", false) {
                                act = Some(Box::new(|a: &mut App| a.party.confirm_end = false));
                            }
                            if btn(ui, &t, "end", Rect::from_min_size(pos2(l + half + 6., y), vec2(half, 36.)), "End party", false) {
                                act = Some(Box::new(|a: &mut App| a.party.leave()));
                            }
                        } else if btn(ui, &t, "end", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), if host { "End party" } else { "Leave party" }, false) {
                            act = Some(if host && others > 0 { Box::new(|a: &mut App| a.party.confirm_end = true) } else if host { Box::new(|a: &mut App| a.party.leave()) } else { Box::new(|a: &mut App| a.party.close(Closed::Left)) });
                        }
                        y += 36.;
                    }
                    None if self.sp.group.is_some() => {
                        let Some(g) = &self.sp.group else { return };
                        let status = if g.state.is_empty() { g.name.clone() } else { format!("{} · {}", g.name, g.state) };
                        trunc(&p, pos2(l, y + 8.), w, &status, font(12.5), t.tm);
                        y += 24.;
                        for name in &g.participants {
                            self.avatar(ui, None, pos2(l + 16., y + 22.), 16., Some(name));
                            trunc(&p, pos2(l + 42., y + 22.), w - 42., name, font_w(13., Weight::Semi), t.tx);
                            y += 44.;
                        }
                        y += 10.;
                        if btn(ui, &t, "sp-leave", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), "Leave group", false) {
                            act = Some(Box::new(|a: &mut App| a.sp.leave()));
                        }
                        y += 36.;
                    }
                    // Asked to join: the host's card, with where we stand.
                    None if self.party.pending.is_some() => {
                        let (host, pos, pic) = self.party.pending.clone().unwrap_or_default();
                        let card = Rect::from_min_size(pos2(l, y), vec2(w, 72.));
                        p.rect_filled(card, rad(12.), chip_bg);
                        self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), pos2(card.min.x + 14. + 26., card.center().y), 26., Some(&host));
                        let tx = card.min.x + 14. + 52. + 12.;
                        trunc(&p, pos2(tx, card.center().y - 9.), card.max.x - 12. - tx, &host, font_w(14., Weight::Bold), t.tx);
                        let sub = if pos > 1 { format!("Host · number {pos} in line") } else { "Host · hasn't answered yet".to_string() };
                        trunc(&p, pos2(tx, card.center().y + 10.), card.max.x - 12. - tx, &sub, font(12.), t.tm);
                        y += 72. + 12.;
                        if btn(ui, &t, "cancel", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), "Cancel request", false) {
                            act = Some(Box::new(|a: &mut App| a.party.leave()));
                        }
                        y += 36.;
                    }
                    // A party that did not happen or has ended: what happened, and what to do next.
                    None if self.party.closed.is_some() => {
                        let (glyph, title, body, retry) = match self.party.closed.clone().unwrap_or(Closed::Left) {
                            Closed::Refused(_) => (icon!("x"), "Request declined".to_string(), String::new(), false),
                            Closed::Full => (icon!("group"), format!("This party is full ({MAX} of {MAX})"), String::new(), false),
                            Closed::Unreachable => (icon!("x"), "Can't reach the party server".into(), String::new(), true),
                            Closed::Removed => (icon!("x"), "You were removed".into(), String::new(), false),
                            Closed::Ended => (icon!("party"), "The party has ended".into(), String::new(), false),
                            Closed::Left => (icon!("check"), "You left the party".into(), String::new(), false),
                            Closed::Other(m) => (icon!("x"), "Something went wrong".into(), m, true),
                        };
                        let c = pos2(l + w / 2., y + 24.);
                        p.circle_filled(c, 22., chip_bg);
                        icon(ui, glyph, c, 22., t.tm);
                        y += 56.;
                        p.text(pos2(l + w / 2., y), Align2::CENTER_TOP, &title, font_w(15., Weight::Bold), t.tx);
                        y += 24.;
                        if body.is_empty() {
                            y += 6.;
                        } else {
                            let g = p.layout(body, font(13.), t.tm, w);
                            let gh = g.size().y;
                            p.galley(pos2(l + (w - g.size().x) / 2., y), g, t.tm);
                            y += gh + 14.;
                        }
                        if btn(ui, &t, "again", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), if retry { "Try again" } else { "Join another party" }, true) {
                            act = Some(Box::new(|a: &mut App| a.party.closed = None));
                        }
                        y += 36.;
                        if !retry {
                            y += 6.;
                            if btn(ui, &t, "again-start", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), "Start your own", false) {
                                let (n, c, av) = (name.clone(), ctx.clone(), party_pic.clone());
                                act = Some(Box::new(move |a: &mut App| a.party.create(&c, &n, &av)));
                            }
                            y += 36.;
                        }
                    }
                    // Not in a party: start one or join with an invite link. While one is being set up, the buttons say so.
                    None => {
                        let busy = self.party.busy;
                        // One session at a time: nothing new starts while a server group is being joined.
                        let blocked = busy.is_some() || self.sp.busy;
                        let start = Rect::from_min_size(pos2(l, y), vec2(w, 36.));
                        if btn(ui, &t, "start", start, if busy == Some(false) { "Starting…" } else { "Start a party" }, !blocked) && !blocked {
                            let (n, c, av) = (name.clone(), ctx.clone(), party_pic.clone());
                            act = Some(Box::new(move |a: &mut App| a.party.create(&c, &n, &av)));
                        }
                        y += 36. + 12.;
                        let join_label = if busy == Some(true) { "Joining…" } else { "Join" };
                        let jw = text_w(&p, "Joining…", font_w(13., Weight::Semi)) + 28.;
                        let field = Rect::from_min_size(pos2(l, y), vec2(w - jw - 6., 36.));
                        let fid = ui.scope_id().with("party-code");
                        p.rect_filled(field, rad(10.), chip_bg);
                        if ui.memory(|m| m.has_focus(fid)) {
                            p.rect_stroke(field, rad(10.), egui::Stroke::new(2., t.ax), egui::StrokeKind::Inside);
                        }
                        let edit = field.shrink2(vec2(12., 0.));
                        let te = ui.put(edit, egui::TextEdit::singleline(&mut self.party_code).id(fid).frame(egui::Frame::NONE).font(font(13.)).align(Align2::LEFT_CENTER)
                            .hint_text(egui::RichText::new("Paste an invite link").color(t.tm)).desired_width(edit.width()));
                        crate::phone::ime::bind(ui.ctx(), &te, &mut self.party_code);
                        let enter = te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if (btn(ui, &t, "join", Rect::from_min_size(pos2(field.max.x + 6., y), vec2(jw, 36.)), join_label, false) || enter) && !self.party_code.trim().is_empty() && !blocked {
                            let (n, code, c, av) = (name.clone(), self.party_code.clone(), ctx.clone(), party_pic.clone());
                            act = Some(Box::new(move |a: &mut App| a.party.join(&c, &code, &n, &av)));
                        }
                        y += 36.;
                        if self.party.idle() && !self.sources.with_cap("syncplay").is_empty() {
                            y += 12.;
                            label(&p, &t, pos2(l, y + 6.), w, "On your Jellyfin server");
                            y += 18.;
                            let note = match &self.sp.groups {
                                None => Some("Looking for groups…".to_string()),
                                Some(Err(e)) => Some(e.clone()),
                                Some(Ok(g)) if g.is_empty() => Some("No groups yet".to_string()),
                                Some(Ok(_)) => None,
                            };
                            if let Some(note) = note {
                                let g = p.layout(note, font(12.5), t.tm, w);
                                let gh = g.size().y;
                                p.galley(pos2(l, y), g, t.tm);
                                y += gh + 8.;
                            }
                            // ponytail: the first five groups; scroll if a server ever has more.
                            for group in self.sp.groups.iter().flatten().flatten().take(5) {
                                let cy = y + 20.;
                                let bw = text_w(&p, "Join", font_w(13., Weight::Semi)) + 28.;
                                trunc(&p, pos2(l, cy - 8.), w - bw - 10., &group.name, font_w(13., Weight::Semi), t.tx);
                                trunc(&p, pos2(l, cy + 9.), w - bw - 10., &group.participants.join(", "), font(11.5), t.tm);
                                if btn(ui, &t, &format!("sp-{}", group.id), Rect::from_min_size(pos2(l + w - bw, cy - 14.), vec2(bw, 28.)), "Join", false) && !blocked {
                                    let (c, group) = (ctx.clone(), group.clone());
                                    act = Some(Box::new(move |a: &mut App| a.sp.join(&c, &group)));
                                }
                                y += 44.;
                            }
                            if btn(ui, &t, "sp-start", Rect::from_min_size(pos2(l, y), vec2(w, 36.)), if self.sp.busy { "Connecting…" } else { "Start a server group" }, false) && !blocked {
                                let (c, group) = (ctx.clone(), format!("{name}'s group"));
                                act = Some(Box::new(move |a: &mut App| a.sp.create(&c, group)));
                            }
                            y += 36.;
                        }
                    }
                }
                let nh = y + pad - box_rect.min.y;
                if (nh - h).abs() > 0.5 {
                    ctx.data_mut(|d| d.insert_temp(id, nh));
                    ctx.request_repaint();
                }
            };
            if let Some(m) = morph {
                if h > 0. {
                    let bg_p = ui.painter().clone().with_clip_rect(scr);
                    crate::liquid::popover_bg(&bg_p, &t, m.rect, m.radius, m.presence);
                }
                if h <= 0. || m.content_alpha > 0.01 {
                    if h > 0. {
                        ui.set_clip_rect(m.rect.shrink(1.0).intersect(scr));
                    }
                    ui.set_opacity(if h > 0. { m.content_alpha } else { 0. });
                    crate::liquid::with_on_glass(true, || draw_body(ui, full_rect.translate(m.content_offset)));
                }
            } else {
                ui.set_opacity(if h > 0. { k } else { 0. });
                let p = ui.painter().clone().with_clip_rect(scr);
                shadow(&p, non_liquid_rect, 16., 16, 40, 102);
                p.rect_filled(non_liquid_rect, rad(16.), t.s2);
                p.rect_stroke(non_liquid_rect, rad(16.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
                ui.set_clip_rect(scr);
                draw_body(ui, non_liquid_rect);
            }
        });
        if open {
            if let Some(f) = act {
                f(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_sources_need_a_stand_in_of_the_same_length() {
        assert!(!needs_stand_in("youtube") && !needs_stand_in("yt"));
        assert!(same_edit(Some(200), Some(205)) && same_edit(None, Some(1)));
        assert!(!same_edit(Some(200), Some(206)));
        for source in ["spotify", "soundcloud", "bandcamp", "navidrome", "jellyfin-2"] {
            let mut p = Party::default();
            let t = Track { id: format!("{source}:1"), source: source.into(), ..Default::default() };
            assert!(p.stand_in(&t).is_none(), "{source}: never sent as it is");
            p.matches.insert(t.id.clone(), Some(Track { id: "abc".into(), source: "youtube".into(), ..Default::default() }));
            assert_eq!(p.stand_in(&t).map(|s| s.id), Some("abc".into()), "{source}");
        }
    }

    #[test]
    fn a_party_being_rejoined_stays_saved() {
        let mut p = Party::default();
        assert!(p.saved().is_none());
        p.rejoining = Some("ab".repeat(32));
        p.secret = [7; 32];
        assert_eq!(p.saved(), Some(("ab".repeat(32), "07".repeat(32))));
        p.leave();
        assert!(p.saved().is_none());
    }

    #[test]
    fn guests_leave_song_ends_to_the_host() {
        let sent = |vid: &str, seeks| Sent { vid: vid.into(), playing: true, seeks, ..Default::default() };
        let (last, next) = (sent("a", 0), sent("b", 0));
        let soon = Duration::from_millis(100);
        assert_eq!(natural_end(&last, &next, None), End::Wait);
        assert_eq!(natural_end(&last, &next, Some((&next, soon))), End::Wait);
        assert_eq!(natural_end(&last, &next, Some((&next, END_GRACE))), End::Announce);
        assert_eq!(natural_end(&last, &sent("b", 1), Some((&next, soon))), End::Announce);
        assert_eq!(natural_end(&last, &last, None), End::Quiet);
    }

    #[test]
    fn a_song_that_runs_on_is_not_held() {
        let sent = |vid: &str, playing, ends| Sent { vid: vid.into(), playing, ends, ..Default::default() };
        let last = sent("a", true, 3);
        let (ran_on, picked) = (sent("b", true, 4), sent("b", true, 3));
        assert_eq!(new_song(&last, &ran_on, true, false, false, true), Start::Flow);
        assert_eq!(new_song(&last, &ran_on, true, true, false, true), Start::Flow, "a stand-in that is already under way");
        assert_eq!(new_song(&last, &picked, true, false, false, true), Start::Together, "picked or skipped to");
        assert_eq!(new_song(&last, &ran_on, true, false, true, true), Start::Together, "not loaded here yet, so nothing plays on");
        assert_eq!(new_song(&last, &ran_on, false, true, false, true), Start::Late, "a guest telling the room in the host's place");
        assert_eq!(new_song(&last, &sent("b", false, 4), true, false, false, true), Start::Late, "paused");
        assert_eq!(new_song(&last, &picked, true, false, false, false), Start::Late, "alone in the room");
    }

    #[test]
    fn clock_extrapolates_only_while_playing() {
        let mut c = Clock::default();
        assert_eq!(c.position_at(1000, 5, true), None, "no offset yet: neither the old position nor a guess");
        assert_eq!(c.position_at(1000, 5, false), Some(1000));
        c.offset = Some(10_000.);
        let at = c.now().unwrap() - 500;
        assert!((1500..1600).contains(&c.position_at(1000, at, true).unwrap()));
        assert_eq!(c.position_at(1000, at, false), Some(1000));
    }
}
