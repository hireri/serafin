//! One Jellyfin server's SyncPlay session: commands out over REST, a WebSocket in, and a short event log that the app
//! long-polls.

use crate::{say, Result};
use serafin_sources::jellyfin::Jellyfin;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{client::IntoClientRequest, stream::MaybeTlsStream, Message, WebSocket};

const RING: usize = 200;
const KEEPALIVE: Duration = Duration::from_secs(30);
const KEEPALIVE_MESSAGE: &str = r#"{"MessageType":"KeepAlive"}"#;
/// Connecting and the handshake; a shutdown waits at most this long for them.
const CONNECT: Duration = Duration::from_secs(3);
/// How often the socket thread looks up from a quiet socket.
const TICK: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Log {
    seq: u64,
    events: VecDeque<Value>,
    group: Option<String>,
    participants: Vec<String>,
    state: String,
    /// Server clock minus ours.
    offset_ms: i64,
    /// Bumped to close the connection: a socket thread stops once it is no longer the current one.
    connection: u64,
    running: bool,
    connected: bool,
}

struct Shared {
    server: Arc<Jellyfin>,
    log: Mutex<Log>,
    changed: Condvar,
}

pub struct SyncPlay {
    shared: Arc<Shared>,
}

/// Dropping it leaves the group and closes the socket.
impl SyncPlay {
    pub fn new(server: Arc<Jellyfin>) -> Self {
        Self { shared: Arc::new(Shared { server, log: Default::default(), changed: Condvar::new() }) }
    }

    /// `[{id, name, state, participants}]`
    pub fn groups(&self) -> Result<Value> {
        let list = self.send("GET", "/SyncPlay/List", None)?;
        let groups = list.as_array().into_iter().flatten().filter_map(|g| {
            Some(json!({
                "id": g["GroupId"].as_str()?,
                "name": g["GroupName"].as_str().unwrap_or_default(),
                "state": g["State"].as_str().unwrap_or("Idle"),
                "participants": strings(&g["Participants"]),
            }))
        });
        Ok(Value::Array(groups.collect()))
    }

    /// Returns the new group's id.
    pub fn create(&self, name: &str) -> Result<String> {
        self.shared.lock().events.clear();
        self.open()?;
        let made = self.send("POST", "/SyncPlay/New", Some(json!({ "GroupName": name })))?;
        if let Some(id) = made["GroupId"].as_str() {
            return Ok(id.into());
        }
        // Older servers answer with nothing and confirm over the socket.
        let log = self.shared.changed.wait_timeout_while(self.shared.lock(), Duration::from_secs(5), |l| l.group.is_none());
        log.unwrap_or_else(|e| e.into_inner()).0.group.clone().ok_or_else(|| "Jellyfin didn't confirm the SyncPlay group".into())
    }

    pub fn join(&self, group: &str) -> Result<()> {
        self.shared.lock().events.clear();
        self.open()?;
        self.send("POST", "/SyncPlay/Join", Some(json!({ "GroupId": group })))?;
        Ok(())
    }

    pub fn leave(&self) -> Result<()> {
        let left = self.send("POST", "/SyncPlay/Leave", None);
        self.shared.close(&mut self.shared.lock());
        left.map(drop)
    }

    /// `{type, positionMs, ids, index, playing, itemId}`
    pub fn command(&self, command: &Value) -> Result<()> {
        let ticks = command["positionMs"].as_i64().unwrap_or(0).saturating_mul(10_000);
        let item = command["itemId"].as_str();
        let item_body = || item.map_or_else(|| json!({}), |i| json!({ "PlaylistItemId": i }));
        let ready = || {
            let when = format_instant(now_ms() + self.shared.lock().offset_ms);
            let mut body = item_body();
            body["When"] = json!(when);
            body["PositionTicks"] = json!(ticks);
            body["IsPlaying"] = json!(command["playing"].as_bool().unwrap_or(true));
            body
        };
        let (path, body) = match command["type"].as_str().unwrap_or_default() {
            "pause" => ("Pause", None),
            "unpause" => ("Unpause", None),
            "seek" => ("Seek", Some(json!({ "PositionTicks": ticks }))),
            "queue" => {
                let prefix = format!("{}:", self.shared.server.config_id());
                let ids: Vec<String> = strings(&command["ids"]).into_iter().map(|i| i.strip_prefix(&prefix).map(str::to_string).unwrap_or(i)).collect();
                ("SetNewQueue", Some(json!({ "PlayingQueue": ids, "PlayingItemPosition": command["index"].as_i64().unwrap_or(0), "StartPositionTicks": ticks })))
            }
            "next" => ("NextItem", Some(item_body())),
            "prev" => ("PreviousItem", Some(item_body())),
            "ready" => ("Ready", Some(ready())),
            "buffering" => ("Buffering", Some(ready())),
            _ => return Err("Unknown SyncPlay command".into()),
        };
        self.send("POST", &format!("/SyncPlay/{path}"), body)?;
        Ok(())
    }

    /// `{seq, events}` after `after`, waiting up to `wait` seconds for one.
    pub fn events(&self, after: u64, wait: u64) -> Value {
        let log = self.shared.lock();
        // A number from the future was handed out before the engine restarted.
        let from = if after > log.seq { 0 } else { after };
        let log = self.shared.changed.wait_timeout_while(log, Duration::from_secs(wait.min(60)), |l| l.seq <= from);
        let log = log.unwrap_or_else(|e| e.into_inner()).0;
        let events: Vec<&Value> = log.events.iter().filter(|e| e["seq"].as_u64() > Some(from)).collect();
        json!({ "seq": log.seq, "events": events })
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        self.shared.server.request(method, path, body).map_err(say)
    }

    /// Starts the socket thread unless one is running, and waits for it to connect.
    fn open(&self) -> Result<()> {
        let mut log = self.shared.lock();
        if !log.running {
            log.connection += 1;
            (log.running, log.connected) = (true, false);
            let (shared, connection) = (self.shared.clone(), log.connection);
            std::thread::spawn(move || shared.run(connection));
        }
        let connection = log.connection;
        let waited = self.shared.changed.wait_timeout_while(log, Duration::from_secs(10), |l| l.connection == connection && !l.connected);
        let mut log = waited.unwrap_or_else(|e| e.into_inner()).0;
        if log.connection == connection && log.connected {
            return Ok(());
        }
        if log.connection == connection {
            self.shared.close(&mut log);
        }
        Err("Couldn't open the SyncPlay connection".into())
    }
}

impl Drop for SyncPlay {
    fn drop(&mut self) {
        let mut log = self.shared.lock();
        if log.group.is_some() {
            let server = self.shared.server.clone();
            std::thread::spawn(move || server.request("POST", "/SyncPlay/Leave", None));
        }
        self.shared.close(&mut log);
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn close(&self, log: &mut Log) {
        log.connection += 1;
        (log.running, log.connected, log.group) = (false, false, None);
        log.participants.clear();
        log.state = "Idle".into();
        self.changed.notify_all();
    }

    fn current(&self, connection: u64) -> bool {
        self.lock().connection == connection
    }

    fn emit(&self, log: &mut Log, kind: &str, mut event: Value) {
        log.seq += 1;
        event["seq"] = json!(log.seq);
        event["type"] = json!(kind);
        log.events.push_back(event);
        if log.events.len() > RING {
            log.events.pop_front();
        }
        self.changed.notify_all();
    }

    /// The socket thread: connects, listens, and reconnects with a growing pause until the connection is closed.
    fn run(&self, connection: u64) {
        let mut backoff = Duration::from_secs(1);
        let mut stale: Option<String> = None;
        while self.current(connection) {
            if let Ok(token) = self.server.token(stale.as_deref()) {
                match self.connect(&token) {
                    Ok(socket) => {
                        stale = None;
                        backoff = Duration::from_secs(1);
                        self.listen(connection, socket);
                    }
                    Err(401) => stale = Some(token),
                    Err(_) => {}
                }
            }
            let mut log = self.lock();
            if log.connection != connection {
                return;
            }
            log.connected = false;
            if log.group.take().is_some() {
                self.emit(&mut log, "left", json!({}));
            }
            drop(self.changed.wait_timeout_while(log, backoff, |l| l.connection == connection));
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    }

    /// Syncs the clock and opens the socket. The error is the HTTP status that refused it, or 0.
    fn connect(&self, token: &str) -> std::result::Result<Socket, u16> {
        self.sync_clock().map_err(|_| 0u16)?;
        let base = self.server.base_url().replacen("http", "ws", 1);
        let url = format!("{base}/socket?api_key={}&deviceId={}", crate::enc(token), crate::enc(&self.server.device_id()));
        let request = url.into_client_request().map_err(|_| 0u16)?;
        let uri = request.uri();
        let host = uri.host().ok_or(0u16)?.trim_matches(['[', ']']);
        let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
        let mut addresses = (host, port).to_socket_addrs().map_err(|_| 0u16)?;
        let stream = addresses.find_map(|a| TcpStream::connect_timeout(&a, CONNECT).ok()).ok_or(0u16)?;
        stream.set_read_timeout(Some(CONNECT)).map_err(|_| 0u16)?;
        stream.set_write_timeout(Some(CONNECT)).map_err(|_| 0u16)?;
        // Kept to shorten the timeout once the handshake is through: the socket hides inside the TLS stream.
        let tcp = stream.try_clone().map_err(|_| 0u16)?;
        match tungstenite::client_tls(request, stream) {
            Ok((socket, _)) => {
                tcp.set_read_timeout(Some(TICK)).map_err(|_| 0u16)?;
                Ok(socket)
            }
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => Err(r.status().as_u16()),
            Err(_) => Err(0),
        }
    }

    fn listen(&self, connection: u64, mut socket: Socket) {
        {
            let mut log = self.lock();
            if log.connection != connection {
                return;
            }
            log.connected = true;
            self.changed.notify_all();
        }
        let (mut next, mut idle) = (Instant::now() + KEEPALIVE, 0);
        while self.current(connection) {
            if Instant::now() >= next {
                if socket.send(Message::text(KEEPALIVE_MESSAGE)).is_err() {
                    return;
                }
                next += KEEPALIVE;
                // ponytail: idle time is counted in keepalives; a group that never forms within ~2 min drops the socket.
                let mut log = self.lock();
                idle = if log.group.is_none() { idle + 1 } else { 0 };
                if idle >= 4 && log.connection == connection {
                    self.close(&mut log);
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
                    if message["MessageType"] == "ForceKeepAlive" {
                        if socket.send(Message::text(KEEPALIVE_MESSAGE)).is_err() {
                            return;
                        }
                    } else {
                        self.receive(connection, &message);
                    }
                }
                Ok(Message::Close(_)) => {
                    let _ = socket.flush();
                    return;
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
        let _ = socket.close(None);
    }

    fn receive(&self, connection: u64, message: &Value) {
        let data = &message["Data"];
        let mut log = self.lock();
        if log.connection != connection || data.is_null() {
            return;
        }
        match message["MessageType"].as_str() {
            Some("SyncPlayCommand") => {
                let at = data["When"].as_str().and_then(parse_instant).unwrap_or_else(|| now_ms() + log.offset_ms);
                let event = json!({
                    "command": data["Command"].as_str().unwrap_or_default().to_lowercase(),
                    "positionMs": data["PositionTicks"].as_i64().unwrap_or(0) / 10_000,
                    "atMs": at - log.offset_ms,
                    "playlistItemId": data["PlaylistItemId"].as_str(),
                });
                self.emit(&mut log, "command", event);
            }
            Some("SyncPlayGroupUpdate") => self.group_update(&mut log, data["Type"].as_str().unwrap_or_default(), &data["Data"]),
            _ => {}
        }
    }

    fn group_update(&self, log: &mut Log, kind: &str, data: &Value) {
        match kind {
            "GroupJoined" if data.is_object() => {
                log.group = data["GroupId"].as_str().map(str::to_string);
                log.participants = strings(&data["Participants"]);
                log.state = data["State"].as_str().unwrap_or("Idle").into();
                self.changed.notify_all();
            }
            "UserJoined" => {
                let Some(user) = data.as_str() else { return };
                if !log.participants.iter().any(|p| p == user) {
                    log.participants.push(user.into());
                }
            }
            "UserLeft" => {
                let Some(user) = data.as_str() else { return };
                log.participants.retain(|p| p != user);
            }
            "StateUpdate" => {
                let Some(state) = data["State"].as_str() else { return };
                log.state = state.into();
            }
            "PlayQueue" if data.is_object() => {
                let src = self.server.config_id();
                let list = || data["Playlist"].as_array().into_iter().flatten();
                let event = json!({
                    "ids": list().filter_map(|i| Some(format!("{src}:{}", i["ItemId"].as_str()?))).collect::<Vec<_>>(),
                    "playlistItemIds": list().filter_map(|i| i["PlaylistItemId"].as_str()).collect::<Vec<_>>(),
                    "index": data["PlayingItemIndex"].as_i64().unwrap_or(0),
                    "positionMs": data["StartPositionTicks"].as_i64().unwrap_or(0) / 10_000,
                    "playing": data["IsPlaying"].as_bool().unwrap_or(false),
                });
                return self.emit(log, "queue", event);
            }
            "GroupLeft" | "NotInGroup" | "GroupDoesNotExist" | "LibraryAccessDenied" => {
                log.group = None;
                return self.emit(log, "left", json!({}));
            }
            _ => return,
        }
        if let Some(group) = log.group.clone() {
            let event = json!({ "groupId": group, "participants": log.participants, "state": log.state });
            self.emit(log, "group", event);
        }
    }

    fn sync_clock(&self) -> Result<()> {
        let t0 = now_ms();
        let times = self.server.request("GET", "/GetUtcTime", None).map_err(say)?;
        let t3 = now_ms();
        let time = |k: &str| times[k].as_str().and_then(parse_instant);
        if let (Some(t1), Some(t2)) = (time("RequestReceptionTime"), time("ResponseTransmissionTime")) {
            // Server clock minus ours, from one NTP-style round trip.
            self.lock().offset_ms = ((t1 - t0) + (t2 - t3)) / 2;
        }
        Ok(())
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Epoch milliseconds of an ISO-8601 time such as `2024-01-01T00:00:10.1234567Z`.
fn parse_instant(s: &str) -> Option<i64> {
    let number = |from: usize, len: usize| s.get(from..from + len).filter(|d| d.bytes().all(|c| c.is_ascii_digit()))?.parse::<i64>().ok();
    let separator = |at: usize, c: u8| (s.as_bytes().get(at) == Some(&c)).then_some(());
    for (at, c) in [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')] {
        separator(at, c)?;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 2)?, number(8, 2)?);
    let (hour, minute, second) = (number(11, 2)?, number(14, 2)?, number(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = s.get(19..)?;
    let mut ms = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let end = fraction.find(|c: char| !c.is_ascii_digit()).unwrap_or(fraction.len());
        ms = format!("{:0<3.3}", &fraction[..end]).parse().ok()?;
        rest = &fraction[end..];
    }
    let zone = match rest.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] if [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit()) => {
            let digit = |c: &u8| (c - b'0') as i64;
            let minutes = (digit(h1) * 10 + digit(h2)) * 60 + digit(m1) * 10 + digit(m2);
            if *sign == b'-' { -minutes } else { minutes }
        }
        _ => return None,
    };
    // Days since 1970 (Howard Hinnant's days_from_civil, with years starting in March).
    let y = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = y.div_euclid(400) * 146_097 + y.rem_euclid(400) * 365 + y.rem_euclid(400) / 4 - y.rem_euclid(400) / 100 + day_of_year - 719_468;
    Some((days * 86_400 + hour * 3600 + (minute - zone) * 60 + second) * 1000 + ms)
}

/// The reverse, in UTC.
fn format_instant(ms: i64) -> String {
    let (days, ms) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let z = days + 719_468;
    let (era, day) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year_of_era = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day_of_year = day - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants() {
        assert_eq!(parse_instant("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_instant("2024-01-01T00:00:10.1234567Z"), Some(1_704_067_210_123));
        assert_eq!(parse_instant("2024-03-01T01:00:00.5+01:00"), Some(1_709_251_200_500));
        assert_eq!(format_instant(1_709_251_199_007), "2024-02-29T23:59:59.007Z");
        for bad in ["", "2024-01-01", "2024-01-01T00:00:00", "2024-01-01T00:00:00.Zé", "20é4-01-01T00:00:00Z"] {
            assert_eq!(parse_instant(bad), None, "{bad}");
        }
    }
}
