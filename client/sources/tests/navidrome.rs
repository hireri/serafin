use md5::{Digest, Md5};
use serafin_sources::{navidrome::Navidrome, *};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<String>>>;

/// A one-thread HTTP server that records each request and answers with `reply(path_and_query)`.
fn server(reply: impl Fn(&str) -> String + Send + 'static) -> (Seen, Config) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Default::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let target = first.split(' ').nth(1).unwrap_or_default().to_string();
            let (mut length, mut headers) = (0, String::new());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() <= 2 {
                    break;
                }
                let line = line.to_lowercase();
                if let Some(n) = line.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                headers.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            log.lock().unwrap().push(target.clone());
            if target.ends_with("/image") {
                log.lock().unwrap().push(headers);
            }
            let out = reply(&target);
            let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let config = Config { id: "nd".into(), name: "ND".into(), url: Some(url), username: Some("me".into()), secret: Some("pw".into()) };
    (seen, config)
}

fn ok(body: &str) -> String {
    format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#)
}

fn open(config: &Config) -> Navidrome {
    Navidrome::new(config.clone(), ureq::agent())
}

fn count(seen: &Seen, needle: &str) -> usize {
    seen.lock().unwrap().iter().filter(|r| r.contains(needle)).count()
}

#[test]
fn auth_and_errors() {
    let (seen, config) = server(|t| {
        if t.contains("u=bad") {
            r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"Wrong"}}}"#.into()
        } else {
            ok(r#","type":"navidrome","serverVersion":"0.53.3""#)
        }
    });
    assert_eq!(open(&config).test().unwrap().detail, "Navidrome 0.53.3");
    let request = seen.lock().unwrap()[0].clone();
    let param = |k: &str| request.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap().to_string();
    let token: String = Md5::digest(format!("pw{}", param("s"))).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(param("t"), token);
    assert!(!request.contains("pw"));
    assert_eq!(open(&Config { username: Some("bad".into()), ..config.clone() }).test(), Err(Error::Auth));
    assert_eq!(open(&Config { url: Some("http://127.0.0.1:1".into()), ..config.clone() }).test(), Err(Error::Unreachable));
    assert_eq!(open(&Config { url: Some("nonsense".into()), ..config }).test(), Err(Error::BadUrl));
}

#[test]
fn search_stream_home() {
    let (_, config) = server(|t| {
        if t.contains("search3") {
            ok(r#","searchResult3":{"song":[{"id":"s1","title":"T","artist":"A","albumId":"a1","coverArt":"c1"}]}"#)
        } else if t.contains("getSong") {
            ok(r#","song":{"id":"s1","contentType":"audio/flac","duration":120,"bitRate":900,"replayGain":{"trackGain":-6.5}}"#)
        } else if t.contains("type=newest") {
            ok(r#","albumList2":{"album":[{"id":"a1","name":"Al","artist":"A","year":2020}]}"#)
        } else {
            ok("")
        }
    });
    let nd = open(&config);
    let song = nd.search("x", ItemKind::Song, 0).unwrap().remove(0);
    assert_eq!((song.id.as_str(), song.subtitle.as_deref(), song.album_id.as_deref()), ("s1", Some("A"), Some("a1")));
    assert!(song.thumbnail.unwrap().contains("getCoverArt"));
    let Playback::Http(stream) = nd.stream("s1").unwrap() else { panic!("not plain http") };
    assert_eq!((stream.mime.as_str(), stream.loudness_lufs, stream.bitrate), ("audio/flac", Some(-11.5), Some(900_000)));
    assert!(stream.url.contains("format=raw"));
    let shelves = nd.home().unwrap();
    assert_eq!(shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Recently added"]);
}

#[test]
fn now_playing_then_a_counted_play() {
    let (seen, config) = server(|t| {
        if t.contains("getOpenSubsonicExtensions") {
            r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"x"}}}"#.into()
        } else {
            ok("")
        }
    });
    let nd = open(&config);
    let report = nd.reporter().unwrap();
    for event in [Play::Start { pos: 3.0 }, Play::Progress { pos: 9.0, paused: true }, Play::Stop { pos: 9.0 }, Play::Finish { at: 1_700_000_000_000, pos: 30.0, len: 60.0 }] {
        report.report("s1", event).unwrap();
    }
    assert_eq!(count(&seen, "scrobble"), 2);
    assert_eq!(count(&seen, "submission=false&position=3"), 1);
    assert_eq!(count(&seen, "submission=true&time=1700000000000"), 1);
    assert_eq!(count(&seen, "getOpenSubsonicExtensions"), 1);
}

#[test]
fn playback_report_covers_pause_and_stop() {
    let (seen, config) = server(|t| {
        if t.contains("getOpenSubsonicExtensions") {
            ok(r#","openSubsonicExtensions":[{"name":"playbackReport"}]"#)
        } else {
            ok("")
        }
    });
    let nd = open(&config);
    let report = nd.reporter().unwrap();
    for event in [Play::Start { pos: 3.0 }, Play::Progress { pos: 9.5, paused: true }, Play::Finish { at: 1, pos: 30.0, len: 60.0 }, Play::Stop { pos: 9.5 }] {
        report.report("s1", event).unwrap();
    }
    let states: Vec<String> = seen.lock().unwrap().iter().filter_map(|r| Some(r.split_once("&state=")?.1.split('&').next()?.to_string())).collect();
    assert_eq!(states, ["starting", "playing", "paused", "stopped"]);
    assert_eq!(count(&seen, "positionMs=9500"), 2);
    assert_eq!(count(&seen, "submission=true"), 1);
}

#[test]
fn favorites_and_saved_state() {
    let (seen, config) = server(|t| {
        if t.contains("getAlbum.view") {
            ok(r#","album":{"id":"a1","name":"Al","starred":"2024-01-01T00:00:00Z"}"#)
        } else if t.contains("getArtist.view") {
            ok(r#","artist":{"id":"r2","name":"Art"}"#)
        } else {
            ok("")
        }
    });
    let nd = open(&config);
    let album = nd.page(ItemKind::Album, "a1").unwrap().item;
    assert_eq!((album.savable, album.saved), (true, Some(true)));
    assert!(!nd.page(ItemKind::Artist, "r2").unwrap().subscribed);
    assert!(!nd.library().unwrap().saved(ItemKind::Playlist).unwrap()[0].savable);
    let favorites = nd.favorites().unwrap();
    assert_eq!(favorites.set(ItemKind::Playlist, "p1", true), Err(Error::Unsupported));
    favorites.set(ItemKind::Album, "a1", true).unwrap();
    favorites.set(ItemKind::Artist, "r1", false).unwrap();
    assert_eq!(count(&seen, "/star.view"), 1);
    assert_eq!(count(&seen, "albumId=a1"), 1);
    assert_eq!(count(&seen, "artistId=r1"), 1);
}

#[test]
fn playlist_writes_and_image() {
    let (seen, config) = server(|t| {
        if t == "/auth/login" {
            r#"{"token":"jwt1"}"#.into()
        } else if t.contains("createPlaylist") {
            ok(r#","playlist":{"id":"p7"}"#)
        } else if t.contains("getPlaylist.view") {
            ok(r#","playlist":{"entry":[{"id":"a"},{"id":"b"},{"id":"a"},{"id":"c"}]}"#)
        } else {
            ok("")
        }
    });
    let nd = open(&config);
    let lists = nd.playlists().unwrap();
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(lists.create("My mix", "", &ids(&["a", "b"])).unwrap(), "p7");
    assert_eq!(count(&seen, "name=My%20mix&songId=a&songId=b"), 1);
    lists.add("p1", &ids(&["x"]), true).unwrap();
    assert_eq!(count(&seen, "playlistId=p1&songId=x&songId=a&songId=b&songId=a&songId=c"), 1);
    // Subsonic removes by position: song "a" sits at 0 and 2.
    lists.remove("p1", &ids(&["a"])).unwrap();
    assert_eq!(count(&seen, "songIndexToRemove=0&songIndexToRemove=2"), 1);
    lists.reorder("p1", &[("c".into(), Some("b".into())), ("b".into(), None)]).unwrap();
    assert_eq!(count(&seen, "playlistId=p1&songId=a&songId=c&songId=a&songId=b"), 1);
    lists.describe("p1", "Rainy").unwrap();
    assert_eq!(count(&seen, "playlistId=p1&comment=Rainy"), 1);
    nd.images().unwrap().set_image(ItemKind::Playlist, "p1", &[7; 40], "image/jpeg").unwrap();
    assert_eq!(count(&seen, "/api/playlist/p1/image"), 1);
    assert_eq!(nd.images().unwrap().set_image(ItemKind::Album, "a1", &[7], "image/png"), Err(Error::Unsupported));
    assert_eq!(count(&seen, "x-nd-authorization: bearer jwt1"), 1);
}

#[test]
fn ids() {
    let known = |s: &str| s == "yt" || s == "nd";
    assert_eq!(Id::parse("dQw4w9WgXcQ", known).to_string(), "yt:dQw4w9WgXcQ");
    assert_eq!(Id::parse("yt:abc", known).raw, "abc");
    assert_eq!(Id::parse("nd:a:b", known), Id { source: "nd".into(), raw: "a:b".into() });
}
