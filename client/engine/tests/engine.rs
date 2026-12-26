//! The engine as the app sees it, on a data folder of its own and without a daemon or any network.

use serafin_engine::{Engine, Java};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

type Asked = Arc<Mutex<Vec<String>>>;

fn engine(name: &str, running: bool) -> (Arc<Engine>, Asked) {
    let dir = std::env::temp_dir().join(format!("serafin-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // YouTube off and nothing else on: no test may reach a real service.
    std::fs::write(dir.join("credentials.json"), r#"{"youtubeEnabled":false}"#).unwrap();
    let asked = Asked::default();
    let log = asked.clone();
    let call = move |m: &str, p: &str, _: Option<&Value>| {
        log.lock().unwrap().push(format!("{m} {p}"));
        Ok(json!(["yoru"]))
    };
    (Engine::new(dir, "/nonexistent".into(), Java { call: Box::new(call), running: Box::new(move || running), has_browser: false }), asked)
}

const NOTHING: Value = Value::Null;

#[test]
fn sources_are_added_changed_ordered_and_removed() {
    let (e, _) = engine("sources", false);
    let names = |v: &Value| v.as_array().unwrap().iter().map(|s| s["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&e.call("GET", "/sources", &NOTHING).unwrap()), ["youtube", "soundcloud", "bandcamp", "spotify"]);

    // Nothing listens on port 1, so the server is saved but fails its test.
    let new = e.call("POST", "/sources", &json!({ "type": "navidrome", "name": "Home", "url": "http://127.0.0.1:1/", "username": "u", "secret": "hidden" })).unwrap();
    let id = new["id"].as_str().unwrap().to_string();
    assert_eq!((&new["status"], &new["url"], &new["secretSet"]), (&json!("error"), &json!("http://127.0.0.1:1"), &json!(true)));
    assert!(!new.to_string().contains("hidden"));
    assert!(e.call("POST", "/sources", &json!({ "type": "spotify" })).is_err());

    let changed = e.call("PUT", &format!("/sources/{id}"), &json!({ "name": "Attic", "enabled": false })).unwrap();
    assert_eq!((&changed["name"], &changed["enabled"], &changed["username"], &changed["secretSet"]), (&json!("Attic"), &json!(false), &json!("u"), &json!(true)));
    let order = e.call("PUT", "/sources/order", &json!([id, "spotify", "gone"])).unwrap();
    assert_eq!(names(&order), ["navidrome", "spotify", "youtube", "soundcloud", "bandcamp"]);

    assert!(e.call("DELETE", "/sources/yt", &NOTHING).is_err());
    e.call("DELETE", &format!("/sources/{id}"), &NOTHING).unwrap();
    assert_eq!(e.call("GET", "/sources", &NOTHING).unwrap().as_array().unwrap().len(), 4);
    let gone = e.call("GET", &format!("/music/album/{id}:x"), &NOTHING).unwrap_err();
    assert!(gone.contains("removed"), "{gone}");
}

#[test]
fn a_source_that_is_off_keeps_its_library_greyed_out() {
    let (e, _) = engine("library", false);
    std::fs::create_dir_all(e.store.dir.join("library")).unwrap();
    std::fs::write(e.store.dir.join("library/yt-albums.json"), r#"[{"type":"album","id":"MPRE1","title":"LP","subtitle":null,"source":"yt"}]"#).unwrap();
    let items = e.call("GET", "/mix/library/albums", &NOTHING).unwrap();
    assert_eq!((&items[0]["id"], &items[0]["unavailable"], &items[0]["reason"]), (&json!("MPRE1"), &json!(true), &json!("YouTube Music is turned off")));
}

#[test]
fn settings_are_checked_saved_and_passed_on() {
    let (e, asked) = engine("settings", true);
    let before = e.call("GET", "/settings", &NOTHING).unwrap();
    assert_eq!((&before["audioQuality"], &before["reportHistory"], &before["lyrics"]["order"][0]), (&json!("AUTO"), &json!(true), &json!("Spotify")));
    for bad in [json!({ "audioQuality": "ULTRA" }), json!({ "proxy": { "enabled": true, "url": "nowhere" } }), json!({ "lyrics": { "enabled": { "YouTube": false } } })] {
        assert!(e.call("PUT", "/settings", &bad).is_err());
    }
    assert!(asked.lock().unwrap().is_empty());
    let after = e.call("PUT", "/settings", &json!({ "audioQuality": "HIGH", "reportHistory": false, "lyrics": { "enabled": { "KuGou": false }, "order": ["LrcLib", "YouTube"] } })).unwrap();
    assert_eq!((&after["audioQuality"], &after["reportHistory"], &after["lyrics"]["enabled"]["KuGou"]), (&json!("HIGH"), &json!(false), &json!(false)));
    assert_eq!(after["lyrics"]["order"].as_array().unwrap()[..3], [json!("Spotify"), json!("LrcLib"), json!("YouTube")]);
    assert_eq!(*asked.lock().unwrap(), ["PUT /settings"]);
}

#[test]
fn plays_are_logged_once_and_not_when_paused() {
    let (e, _) = engine("plays", false);
    let song = json!({ "id": "a", "title": "A", "artists": ["B"], "source": "youtube" });
    e.call("POST", "/history/plays", &song).unwrap();
    let plays = e.call("GET", "/history/plays", &NOTHING).unwrap();
    assert_eq!(plays[0]["track"]["source"], "yt");
    let more = json!([plays[0], { "at": 5, "track": song, "dev": "phone" }]);
    assert_eq!(e.call("POST", "/history/import", &more).unwrap()["added"], 1);
    e.call("PUT", "/settings", &json!({ "reportHistory": false })).unwrap();
    e.call("POST", "/history/plays", &song).unwrap();
    assert_eq!(e.call("GET", "/history/plays", &NOTHING).unwrap().as_array().unwrap().len(), 2);
}

#[test]
fn japanese_is_romanized_like_the_daemon_did() {
    let (e, asked) = engine("romaji", false);
    let cases = [
        ("hello", ""),
        ("私は君を待っている", "watashi ha kimi o mat te iru"),
        ("東京へ行こうよ", "toukyou he iko u yo"),
        ("言っちゃった", "ic chat ta"),
        ("コーヒーとタバコの匂い", "kohi to tabako no nioi"),
        ("君のLove Songが聴こえる", "kimi no love   song ga kikoeru"),
        ("夢の中へ！？", "yume no naka he ！ ？"),
        // The daemon got these wrong: a っ inside a word doubled the next word's first letter.
        ("ずっと", "zutto"),
        ("まっすぐ", "massugu"),
        ("いっせーのーせで", "isse  no  se de"),
    ];
    let lines: Vec<_> = cases.iter().map(|c| c.0).collect();
    let got = e.call("POST", "/romanize", &json!(lines)).unwrap();
    assert_eq!(got, json!(cases.iter().map(|c| c.1).collect::<Vec<_>>()));
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn the_local_server_wants_its_token() {
    let (e, _) = engine("server", false);
    let at = e.address().unwrap();
    let ask = |token: &str, line: &str, body: &str| {
        let mut s = std::net::TcpStream::connect(at.url.trim_start_matches("http://")).unwrap();
        write!(s, "{line} HTTP/1.1\r\nx-metrolist-token: {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        reply
    };
    assert!(ask("no", "GET /settings", "").starts_with("HTTP/1.1 401"));
    assert!(ask(&at.token, "GET /settings", "").contains("\"audioQuality\":\"AUTO\""));
    assert!(ask(&at.token, "POST /auth/youtube", "{}").starts_with("HTTP/1.1 400"));
    assert!(ask(&at.token, "GET /hls/none", "").starts_with("HTTP/1.1 404"));
}
