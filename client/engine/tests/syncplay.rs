use serafin_engine::syncplay::SyncPlay;
use serafin_sources::{jellyfin::Jellyfin, Config};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::Message;

#[derive(Default)]
struct State {
    /// "METHOD /path body"
    seen: Vec<String>,
    /// What the newest socket is told to send; `None` hangs up.
    socket: Option<Sender<Option<String>>>,
    sockets: u32,
    /// Refuse the first socket with a 401.
    refuse: bool,
    logins: u32,
}

/// Far ahead of this machine's clock, so the offset shows.
const SERVER_TIME: &str = "2090-01-01T00:00:00.0000000Z";

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

fn socket(stream: TcpStream, say: Receiver<Option<String>>) {
    let Ok(mut ws) = tungstenite::accept(stream) else { return };
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    loop {
        match say.try_recv() {
            Ok(Some(text)) => ws.send(Message::text(text)).unwrap(),
            Ok(None) => return,
            Err(_) => {}
        }
        match ws.read() {
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => return,
        }
    }
}

fn request(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let mut first = [0; 11];
    while stream.peek(&mut first).unwrap_or(0) < first.len() {}
    if &first == b"GET /socket" {
        let mut s = state.lock().unwrap();
        if std::mem::take(&mut s.refuse) {
            drop(s);
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(stream, "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let (tx, rx) = channel();
        (s.socket, s.sockets) = (Some(tx), s.sockets + 1);
        drop(s);
        return socket(stream, rx);
    }
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut words = line.split(' ');
    let (method, path) = (words.next().unwrap_or_default().to_string(), words.next().unwrap_or_default().to_string());
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap() <= 2 {
            break;
        }
        if let Some(n) = header.to_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut s = state.lock().unwrap();
    s.seen.push(format!("{method} {path} {}", String::from_utf8_lossy(&body)));
    let reply = match path.as_str() {
        "/Users/AuthenticateByName" => {
            s.logins += 1;
            json!({ "AccessToken": format!("tok{}", s.logins), "User": { "Id": "u1" } }).to_string()
        }
        "/GetUtcTime" => json!({ "RequestReceptionTime": SERVER_TIME, "ResponseTransmissionTime": SERVER_TIME }).to_string(),
        "/SyncPlay/List" => json!([{ "GroupId": "g1", "GroupName": "Den", "Participants": ["ann"] }, { "GroupName": "no id" }]).to_string(),
        "/SyncPlay/New" => json!({ "GroupId": "g1" }).to_string(),
        _ => String::new(),
    };
    drop(s);
    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
}

fn server() -> (Arc<Mutex<State>>, SyncPlay) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state: Arc<Mutex<State>> = Default::default();
    let shared = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = shared.clone();
            std::thread::spawn(move || request(stream, state));
        }
    });
    let config = Config { id: "jf".into(), name: "Jellyfin".into(), url: Some(url), username: Some("u".into()), secret: Some("pw".into()) };
    (state, SyncPlay::new(Arc::new(Jellyfin::new(config, ureq::agent()))))
}

fn until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !what() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn say(state: &Mutex<State>, message: Value) {
    state.lock().unwrap().socket.as_ref().unwrap().send(Some(message.to_string())).unwrap();
}

fn update(state: &Mutex<State>, kind: &str, data: Value) {
    say(state, json!({ "MessageType": "SyncPlayGroupUpdate", "Data": { "Type": kind, "Data": data } }));
}

/// The one event after `seq`.
fn next(sp: &SyncPlay, seq: &mut u64) -> Value {
    let got = sp.events(*seq, 8);
    let event = got["events"][0].clone();
    *seq = event["seq"].as_u64().unwrap_or_else(|| panic!("no event: {got}"));
    event
}

fn saw(state: &Mutex<State>, request: &str) -> bool {
    state.lock().unwrap().seen.iter().any(|s| s.starts_with(request))
}

/// The body of the request to `/SyncPlay/<name>`.
fn sent(state: &Mutex<State>, name: &str) -> Value {
    let prefix = format!("POST /SyncPlay/{name} ");
    serde_json::from_str(state.lock().unwrap().seen.iter().find_map(|s| s.strip_prefix(&prefix)).unwrap()).unwrap()
}

#[test]
fn events_and_commands() {
    let (state, sp) = server();
    assert_eq!(sp.groups().unwrap(), json!([{ "id": "g1", "name": "Den", "state": "Idle", "participants": ["ann"] }]));
    assert_eq!(sp.create("Den").unwrap(), "g1");
    assert!(saw(&state, r#"POST /SyncPlay/New {"GroupName":"Den"}"#));
    let mut seq = 0;

    update(&state, "GroupJoined", json!({ "GroupId": "g1", "Participants": ["ann"], "State": "Waiting" }));
    assert_eq!(next(&sp, &mut seq), json!({ "seq": 1, "type": "group", "groupId": "g1", "participants": ["ann"], "state": "Waiting" }));
    update(&state, "UserJoined", json!("bob"));
    assert_eq!(next(&sp, &mut seq)["participants"], json!(["ann", "bob"]));
    update(&state, "UserLeft", json!("ann"));
    assert_eq!(next(&sp, &mut seq)["participants"], json!(["bob"]));
    update(&state, "StateUpdate", json!({ "State": "Playing" }));
    assert_eq!(next(&sp, &mut seq)["state"], "Playing");

    update(&state, "PlayQueue", json!({ "Playlist": [{ "ItemId": "a", "PlaylistItemId": "p1" }, { "ItemId": "b", "PlaylistItemId": "p2" }], "PlayingItemIndex": 1, "StartPositionTicks": 10000, "IsPlaying": true }));
    let queue = next(&sp, &mut seq);
    assert_eq!(queue, json!({ "seq": 5, "type": "queue", "ids": ["jf:a", "jf:b"], "playlistItemIds": ["p1", "p2"], "index": 1, "positionMs": 1, "playing": true }));

    // The server's clock is years ahead: its "10 s from now" is 10 s from now here.
    let before = now_ms();
    say(&state, json!({ "MessageType": "SyncPlayCommand", "Data": { "Command": "Seek", "When": "2090-01-01T00:00:10.0000000Z", "PositionTicks": 30000000, "PlaylistItemId": "p1" } }));
    let command = next(&sp, &mut seq);
    assert_eq!((&command["type"], &command["command"], &command["positionMs"], &command["playlistItemId"]), (&json!("command"), &json!("seek"), &json!(3000), &json!("p1")));
    let at = command["atMs"].as_i64().unwrap();
    assert!((at - (before + 10_000)).abs() < 3000, "{at} {before}");

    sp.command(&json!({ "type": "queue", "ids": ["jf:a", "jf:b"], "index": 1, "positionMs": 5 })).unwrap();
    assert_eq!(sent(&state, "SetNewQueue"), json!({ "PlayingQueue": ["a", "b"], "PlayingItemPosition": 1, "StartPositionTicks": 50000 }));
    sp.command(&json!({ "type": "ready", "positionMs": 2, "playing": false, "itemId": "p2" })).unwrap();
    let ready = sent(&state, "Ready");
    assert_eq!((&ready["PositionTicks"], &ready["IsPlaying"], &ready["PlaylistItemId"]), (&json!(20000), &json!(false), &json!("p2")));
    // Stamped in the server's time.
    assert!(ready["When"].as_str().unwrap().starts_with("2090-01-01T00:00:"), "{ready}");
    sp.command(&json!({ "type": "pause" })).unwrap();
    assert!(saw(&state, "POST /SyncPlay/Pause"));
    assert_eq!(sp.command(&json!({ "type": "dance" })).unwrap_err(), "Unknown SyncPlay command");

    // A number from before a restart gets everything.
    assert_eq!(sp.events(1000, 0)["events"].as_array().unwrap().len(), 6);
    assert_eq!(sp.events(seq, 0), json!({ "seq": 6, "events": [] }));

    drop(sp);
    until(|| saw(&state, "POST /SyncPlay/Leave"));
    // The socket is closed, so the server's thread gives up its end.
    let socket = state.lock().unwrap().socket.clone().unwrap();
    until(|| socket.send(Some("{}".into())).is_err());
}

#[test]
fn reconnects_after_the_socket_drops_and_signs_in_again_when_refused() {
    let (state, sp) = server();
    state.lock().unwrap().refuse = true;
    sp.join("g1").unwrap();
    assert_eq!(state.lock().unwrap().logins, 2);
    assert!(saw(&state, r#"POST /SyncPlay/Join {"GroupId":"g1"}"#));
    let mut seq = 0;
    update(&state, "GroupJoined", json!({ "GroupId": "g1", "Participants": [], "State": "Idle" }));
    assert_eq!(next(&sp, &mut seq)["type"], "group");

    state.lock().unwrap().socket.as_ref().unwrap().send(None).unwrap();
    assert_eq!(next(&sp, &mut seq)["type"], "left");
    until(|| state.lock().unwrap().sockets == 2);
    update(&state, "PlayQueue", json!({ "Playlist": [] }));
    assert_eq!(next(&sp, &mut seq)["type"], "queue");

    sp.leave().unwrap();
    assert!(saw(&state, "POST /SyncPlay/Leave"));
}
