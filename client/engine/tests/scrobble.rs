use md5::{Digest, Md5};
use serafin_engine::scrobble::{LastFm, ListenBrainz, Play};
use serafin_engine::store::{self, Pref, Store};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

/// (request line, Authorization, body)
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// Answers each request with what `reply` makes of its request line.
fn server(reply: impl Fn(&str) -> (u16, String) + Send + 'static) -> (Seen, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let (mut first, mut line, mut auth, mut length) = (String::new(), String::new(), String::new(), 0);
            reader.read_line(&mut first).unwrap();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some((k, v)) = line.split_once(':') {
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => length = v.trim().parse().unwrap(),
                        "authorization" => auth = v.trim().into(),
                        _ => {}
                    }
                }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let (status, answer) = reply(first.trim());
            log.lock().unwrap().push((first.trim().into(), auth, String::from_utf8(body).unwrap()));
            let _ = write!(reader.get_mut(), "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    (seen, base)
}

fn open(name: &str) -> Arc<Store> {
    let d = std::env::temp_dir().join(format!("serafin-engine-scrobble-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Arc::new(Store::new(d))
}

fn play() -> Play {
    Play { artist: "A & B".into(), track: "Song é".into(), duration: Some(200), timestamp: Some(1000), ..Default::default() }
}

fn params(body: &str) -> BTreeMap<String, String> {
    let decode = |s: &str| {
        let mut out = vec![];
        let mut rest = s.as_bytes();
        while let Some((&b, tail)) = rest.split_first() {
            rest = tail;
            out.push(match b {
                b'+' => b' ',
                b'%' => {
                    let byte = u8::from_str_radix(std::str::from_utf8(&rest[..2]).unwrap(), 16).unwrap();
                    rest = &rest[2..];
                    byte
                }
                b => b,
            });
        }
        String::from_utf8(out).unwrap()
    };
    body.split('&').map(|p| p.split_once('=').unwrap()).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn last_fm(name: &str) -> (Arc<Store>, LastFm, Seen) {
    let (seen, base) = server(|_| (200, "{}".into()));
    let store = open(name);
    let mut fm = LastFm::new(store.clone(), ureq::agent(), "/nonexistent".into(), None);
    fm.api = base;
    fm.set_key(&json!({ "apiKey": "key", "secret": "shh" })).unwrap();
    store.update(|c| c.lastfm = Some(store::LastFm { session: "sess".into(), username: "me".into(), avatar: None })).unwrap();
    (store, fm, seen)
}

#[test]
fn a_scrobble_is_signed_and_settings_gate_it() {
    let (_, fm, seen) = last_fm("sign");
    assert!(!fm.scrobble(&play()).unwrap());
    fm.update(&json!({ "enabled": true, "nowPlaying": false })).unwrap();
    assert!(!fm.now_playing(&play()).unwrap());
    assert!(!fm.love(&play()).unwrap());
    assert!(seen.lock().unwrap().is_empty());
    assert!(fm.scrobble(&play()).unwrap());
    let mut sent = params(&seen.lock().unwrap()[0].2);
    assert_eq!(sent.remove("format").as_deref(), Some("json"));
    let sig = sent.remove("api_sig").unwrap();
    let plain: String = sent.iter().map(|(k, v)| format!("{k}{v}")).collect();
    assert_eq!(sig, Md5::digest(plain + "shh").iter().map(|b| format!("{b:02x}")).collect::<String>());
    let want = [
        ("api_key", "key"),
        ("artist[0]", "A & B"),
        ("duration[0]", "200"),
        ("method", "track.scrobble"),
        ("sk", "sess"),
        ("timestamp[0]", "1000"),
        ("track[0]", "Song é"),
    ];
    assert_eq!(sent, want.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
}

#[test]
fn changing_the_key_signs_out() {
    let (store, fm, _) = last_fm("key");
    assert_eq!(fm.get().unwrap()["loggedIn"], true);
    assert!(fm.set_key(&json!({ "apiKey": "other", "secret": "" })).is_err());
    let after = fm.set_key(&json!({ "apiKey": "other", "secret": "s" })).unwrap();
    assert_eq!((&after["loggedIn"], &after["customKey"], &after["username"]), (&false.into(), &true.into(), &serde_json::Value::Null));
    assert!(store.creds().unwrap().lastfm.is_none());
}

fn brainz(name: &str, reply: impl Fn(&str) -> (u16, String) + Send + 'static) -> (Arc<Store>, ListenBrainz, Seen) {
    let (seen, base) = server(reply);
    let store = open(name);
    std::fs::write(store.dir.join("listenbrainz.properties"), "LISTENBRAINZ_CLIENT_ID=id\nLISTENBRAINZ_CLIENT_SECRET=s\n").unwrap();
    let mut lb = ListenBrainz::new(store.clone(), ureq::agent());
    (lb.api, lb.oauth) = (base.clone(), base);
    (store, lb, seen)
}

fn signed_in(store: &Store) {
    let login = store::ListenBrainz { access: "old".into(), refresh: "r1".into(), expires_at: store::now_ms() + 10_000, username: "me".into() };
    store.update(|c| c.listenbrainz = Some(login)).unwrap();
    store.update_prefs(|p| p.set("listenbrainzScrobblingEnable", Some(Pref::Bool(true)))).unwrap();
}

#[test]
fn an_expiring_token_is_refreshed_and_the_rotated_one_saved() {
    let (store, lb, seen) = brainz("refresh", |line| {
        let token = r#"{"access_token":"new","refresh_token":"r2","expires_in":3600}"#;
        (200, if line.contains("/token") { token.into() } else { "{}".into() })
    });
    signed_in(&store);
    assert!(lb.scrobble(&play()).unwrap());
    assert!(lb.now_playing(&play()).unwrap());
    let login = store.creds().unwrap().listenbrainz.unwrap();
    assert_eq!((login.access.as_str(), login.refresh.as_str()), ("new", "r2"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "one refresh for two sends");
    assert_eq!(params(&seen[0].2)["refresh_token"], "r1");
    assert_eq!(seen[1].1, "Bearer new");
    let body: serde_json::Value = serde_json::from_str(&seen[1].2).unwrap();
    assert_eq!((&body["listen_type"], &body["payload"][0]["listened_at"]), (&"single".into(), &1000.into()));
    assert!(serde_json::from_str::<serde_json::Value>(&seen[2].2).unwrap()["payload"][0].get("listened_at").is_none());
}

#[test]
fn only_a_refused_refresh_token_signs_out() {
    for (status, kept) in [(503, true), (400, false)] {
        let (store, lb, _) = brainz(&format!("refused-{status}"), move |_| (status, "{}".into()));
        signed_in(&store);
        assert_eq!(lb.scrobble(&play()).is_err(), kept);
        assert_eq!(store.creds().unwrap().listenbrainz.is_some(), kept);
    }
}

#[test]
fn a_reply_with_the_wrong_state_is_refused_and_the_port_freed() {
    let (store, mut lb, seen) = brainz("state", |_| (200, "{}".into()));
    lb.port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let port = lb.port;
    let lb = Arc::new(lb);
    // A second sign-in takes the port over from the first.
    lb.start().unwrap();
    assert!(lb.start().unwrap()["url"].as_str().unwrap().contains("code_challenge_method=S256"));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "GET /callback?state=wrong&code=c HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut page = String::new();
    stream.read_to_string(&mut page).unwrap();
    assert!(page.contains("Sign-in failed"), "{page}");
    assert!(lb.get().unwrap()["error"].as_str().unwrap().contains("didn't match"));
    assert!(seen.lock().unwrap().is_empty());
    assert!(store.creds().unwrap().listenbrainz.is_none());
    lb.start().unwrap();
    lb.logout().unwrap();
    TcpListener::bind(("127.0.0.1", port)).unwrap();
}
