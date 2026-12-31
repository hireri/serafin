//! Fixtures follow the field layout of live pathfinder replies, cut to what is read.

use serafin_sources::{spotify::*, *};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

#[derive(Clone)]
struct Request {
    path: String,
    headers: String,
    body: Vec<u8>,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

type Seen = Arc<Mutex<Vec<Request>>>;
type Reply = (u16, String);

fn server(reply: impl Fn(&Request) -> Reply + Send + 'static) -> (Seen, Options) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Default::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let path = first.split(' ').nth(1).unwrap_or_default().to_string();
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
            let request = Request { path, headers, body };
            let (status, out) = reply(&request);
            log.lock().unwrap().push(request);
            let _ = write!(reader.get_mut(), "HTTP/1.1 {status} X\r\nRetry-After: 7\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let options = Options { pathfinder: format!("{url}/query"), image_upload: url.clone(), spclient: url, ..Default::default() };
    (seen, options)
}

fn data(v: Value) -> Reply {
    (200, json!({ "data": v }).to_string())
}

fn config() -> Config {
    let login = r#"{"deviceId":"d","credentials":{"username":"alice"}}"#;
    Config { id: "spotify".into(), secret: Some(login.into()), ..Default::default() }
}

fn tokens(premium: bool) -> Tokens {
    Tokens { bearer: "bear".into(), client_token: Some("client".into()), expires_in: 3600, premium: Some(premium) }
}

fn open(options: &Options) -> Spotify {
    Spotify::new(config(), ureq::agent(), Box::new(|| Ok(tokens(true))), options.clone())
}

const COVER: &str = "https://i.scdn.co/image/abababababababababababababababababababab";

fn track() -> Value {
    json!({"uri": "spotify:track:t1", "name": "One", "duration": {"totalMilliseconds": 201500}, "contentRating": {"label": "EXPLICIT"},
        "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": "A"}}, {"uri": "spotify:artist:a2", "profile": {"name": "B, C"}}]},
        "albumOfTrack": {"uri": "spotify:album:al1", "name": "Disc", "coverArt": {"sources": [{"url": "small", "width": 64}, {"url": COVER, "width": 640}]}}})
}

fn titles(s: &[Section]) -> Vec<&str> {
    s.iter().map(|s| s.title.as_str()).collect()
}
fn ids(s: &[Item]) -> Vec<&str> {
    s.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn search_parses_tracks_sends_headers_and_skips_unavailable() {
    let (seen, options) = server(|r| {
        let field = match r.json()["variables"]["searchTerm"].as_str().unwrap() {
            "albums" => json!({"albumsV2": {"items": [{"data": {"__typename": "NotFound"}}, {"data": {"uri": "spotify:album:al1", "name": "Disc"}}]}}),
            _ => json!({"tracksV2": {"items": [{"item": {"data": track()}}, {"item": {"data": {"uri": "spotify:episode:e1", "name": "Pod"}}}]}}),
        };
        data(json!({ "searchV2": field }))
    });
    let spotify = open(&options);
    let songs = spotify.search("x", ItemKind::Song, 1).unwrap();
    assert_eq!(songs.len(), 1);
    let s = &songs[0];
    assert_eq!((s.id.as_str(), s.subtitle.as_deref(), s.duration_sec, s.explicit), ("t1", Some("A, B, C"), Some(201), true));
    assert_eq!((s.thumbnail.as_deref(), s.artist_id.as_deref(), s.album_id.as_deref(), s.source.as_deref()), (Some(COVER), Some("a1"), Some("al1"), Some("spotify")));
    let albums = spotify.search("albums", ItemKind::Album, 0).unwrap();
    assert!(albums.len() == 1 && albums[0].savable);
    let request = seen.lock().unwrap()[0].clone();
    assert_eq!(request.json()["variables"]["offset"], 30);
    for header in ["authorization: bearer bear", "client-token: client", "app-platform: webplayer"] {
        assert!(request.headers.contains(header), "{header}");
    }
    assert!(matches!(spotify.stream("t1").unwrap(), Playback::Spotify { track } if track == "t1"));
}

#[test]
fn album_pages_through_tracks_and_fills_them_from_the_page() {
    let (_, options) = server(|r| {
        let n = r.json()["variables"]["offset"].as_u64().unwrap() + 2;
        let row = json!({"track": {"uri": format!("spotify:track:t{n}"), "name": "Two"}});
        data(json!({"albumUnion": {"name": "Disc", "date": {"isoString": "2013-05-17T00:00:00Z"},
            "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": "A"}}]},
            "coverArt": {"sources": [{"url": "cover", "width": 300}]},
            "tracksV2": {"totalCount": 3, "items": if n == 2 { json!([row, {"track": {}}]) } else { json!([row]) }}}}))
    });
    let page = open(&options).page(ItemKind::Album, "al1").unwrap();
    assert_eq!(page.item.subtitle.as_deref(), Some("A · 2013"));
    assert!(page.item.savable);
    assert_eq!(page.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2", "t4"]);
    assert_eq!((page.tracks[0].thumbnail.as_deref(), page.tracks[0].album_id.as_deref()), (Some("cover"), Some("al1")));
}

fn group(id: &str, year: u32, kind: &str) -> Value {
    json!({"releases": {"items": [{"uri": format!("spotify:album:{id}"), "name": id, "type": kind, "date": {"year": year}}]}})
}

#[test]
fn artist_page_has_sections_the_full_discography_and_follow_state() {
    let (seen, options) = server(|r| {
        if r.path == "/collection/v2/contains" {
            return (200, "\u{8}\u{1}".into());
        }
        if r.json()["operationName"] == "queryArtistDiscographyAll" {
            let all = [group("new", 2020, "ALBUM"), group("old", 2001, "ALBUM"), group("ep", 2010, "EP")];
            return data(json!({"artistUnion": {"discography": {"all": {"items": all}}}}));
        }
        data(json!({"artistUnion": {"profile": {"name": "A", "biography": {"text": "<a href=x>A</a> &amp; B"}},
            "stats": {"monthlyListeners": 1234567},
            "discography": {"topTracks": {"items": [{"track": track()}]}, "albums": {"totalCount": 2, "items": [group("old", 2001, "ALBUM")]}}}}))
    });
    let page = open(&options).page(ItemKind::Artist, "a1").unwrap();
    // Top songs must stay a section: with `tracks` set the app draws only a track list.
    assert!(page.tracks.is_empty());
    assert_eq!(titles(&page.sections), ["Top songs", "Albums", "Singles and EPs"]);
    assert_eq!(ids(&page.sections[1].items), ["new", "old"]);
    assert_eq!(ids(&page.sections[2].items), ["ep"]);
    assert!(page.sections[1].items.iter().all(|i| i.savable && i.artist_id.as_deref() == Some("a1")));
    assert_eq!((page.channel_id.as_deref(), page.subscribed), (Some("a1"), true));
    assert_eq!(page.description.as_deref(), Some("A & B"));
    assert_eq!(page.monthly_listeners.as_deref(), Some("1,234,567 monthly listeners"));
    let seen = seen.lock().unwrap();
    let contains = seen.iter().find(|r| r.path.ends_with("contains")).unwrap();
    assert_eq!(contains.body, b"\x0a\x05alice\x12\x06artist\x1a\x11spotify:artist:a1");
}

#[test]
fn artist_discography_pages_past_fifty_and_playlist_fetches_once() {
    let (seen, options) = server(|r| {
        if r.path == "/collection/v2/contains" {
            return (200, "\u{8}\u{0}".into());
        }
        let v = r.json();
        let dated = |id: &str, iso: &str, kind: &str| {
            json!({"releases": {"items": [{"uri": format!("spotify:album:{id}"), "name": id, "type": kind, "date": {"isoString": iso}}]}})
        };
        match v["operationName"].as_str().unwrap() {
            "queryArtistOverview" => data(json!({"artistUnion": {"profile": {"name": "A"},
                "discography": {"albums": {"totalCount": 3, "items": [dated("feb", "2024-02-01T00:00:00Z", "ALBUM")]}}}})),
            "queryArtistDiscographyAll" => match v["variables"]["offset"].as_u64().unwrap() {
                0 => data(json!({"artistUnion": {"discography": {"all": {"totalCount": 3, "items": [
                    dated("nov", "2024-11-01T00:00:00Z", "ALBUM"),
                    dated("feb", "2024-02-01T00:00:00Z", "ALBUM"),
                ]}}}})),
                _ => data(json!({"artistUnion": {"discography": {"all": {"totalCount": 3, "items": [
                    dated("old", "2020-05-01T00:00:00Z", "EP"),
                ]}}}})),
            },
            "fetchPlaylist" => data(json!({"playlistV2": {"name": "Mix",
                "content": {"totalCount": 1, "items": [{"itemV2": {"data": track()}}]}}})),
            _ => (500, String::new()),
        }
    });
    let spotify = open(&options);
    let page = spotify.page(ItemKind::Artist, "a1").unwrap();
    assert_eq!(ids(&page.sections[0].items), ["nov", "feb"]);
    assert_eq!(page.sections[0].items[0].release_kind.as_deref(), Some("Album"));
    assert_eq!(ids(&page.sections[1].items), ["old"]);
    assert_eq!(page.sections[1].items[0].release_kind.as_deref(), Some("EP"));

    seen.lock().unwrap().clear();
    let pl = spotify.page(ItemKind::Playlist, "p1").unwrap();
    assert_eq!((pl.item.title.as_str(), pl.tracks.len()), ("Mix", 1));
    let fetches = seen.lock().unwrap().iter().filter(|r| r.json()["operationName"] == "fetchPlaylist").count();
    assert_eq!(fetches, 1, "playlist header and first track page share one request");
}

#[test]
fn playlists_liked_songs_and_home() {
    let (_, options) = server(|r| {
        let v = r.json();
        match v["operationName"].as_str().unwrap() {
            "libraryV3" => data(json!({"me": {"libraryV3": {"totalCount": 2, "items": [
                {"item": {"_uri": "spotify:playlist:p1", "data": {"name": "Mine", "ownerV2": {"data": {"name": "Al", "username": "Alice"}}}}},
                {"item": {"_uri": "spotify:folder:f", "data": {"name": "Folder"}}}]}}})),
            "fetchPlaylist" => data(json!({"playlistV2": {"name": "Mine", "ownerV2": {"data": {"name": "Al", "avatar": {"sources": [{"url": "me"}]}}},
                "content": {"totalCount": 2, "items": [
                    {"itemV2": {"data": {"uri": "spotify:track:t1", "name": "One", "trackDuration": {"totalMilliseconds": 61000}}}},
                    {"itemV2": {"data": {"uri": "spotify:local:x", "name": "Local"}}}]}}})),
            "fetchLibraryTracks" => data(json!({"me": {"library": {"tracks": {"totalCount": 1, "items": [
                {"track": {"_uri": "spotify:track:t2", "data": {"name": "Two", "duration": {"totalMilliseconds": 62000}}}}]}}}})),
            "homeSection" if v["variables"]["uri"].as_str().unwrap().ends_with("h3S") => {
                let card = |id: &str| json!({"content": {"data": {"uri": format!("spotify:playlist:{id}"), "name": id, "description": "<a href=x>A</a> &amp; B"}}});
                data(json!({"homeSections": {"sections": [{"data": {"title": {"text": "Made For you"}},
                    "sectionItems": {"items": [card("mix"), card("37i9dQZF1EYkqdzj48dyYq"), {"content": null}]}}]}}))
            }
            _ => (500, String::new()),
        }
    });
    let spotify = open(&options);
    let library = spotify.library().unwrap().saved(ItemKind::Playlist).unwrap();
    assert_eq!(ids(&library), ["liked", "p1"]);
    assert!(library[1].mine && library[1].editable && !library[1].savable);

    let page = spotify.page(ItemKind::Playlist, "p1").unwrap();
    assert_eq!((page.item.author.as_deref(), page.item.author_avatar.as_deref()), (Some("Al"), Some("me")));
    assert_eq!(page.tracks.iter().map(|t| (t.id.as_str(), t.duration_sec)).collect::<Vec<_>>(), [("t1", Some(61))]);
    let liked = spotify.library().unwrap().saved(ItemKind::Song).unwrap();
    assert_eq!((liked[0].id.as_str(), liked[0].duration_sec), ("t2", Some(62)));

    // Two shelves fail; the others still show.
    let home = spotify.home().unwrap();
    assert_eq!(titles(&home), ["Jump back in", "Made For you"]);
    assert_eq!(home[1].items.iter().map(|i| (i.id.as_str(), i.subtitle.as_deref())).collect::<Vec<_>>(), [("mix", Some("A & B"))]);
}

#[test]
fn favorites_radio_and_lyrics() {
    let (seen, options) = server(|r| {
        if r.path.starts_with("/color-lyrics") {
            return (200, json!({"lyrics": {"syncType": "LINE_SYNCED", "lines": [{"startTimeMs": "1500", "words": "Hello"}, {"startTimeMs": "62340", "words": "\u{266a}"}]}}).to_string());
        }
        if r.path.contains("seed_to_playlist/spotify:track:none") {
            return (404, String::new());
        }
        if r.path.starts_with("/inspiredby-mix") {
            return (200, json!({"mediaItems": [{"uri": "spotify:playlist:station"}]}).to_string());
        }
        if r.path == "/collection/v2/write" {
            return (200, String::new());
        }
        match r.json()["operationName"].as_str().unwrap() {
            "searchDesktop" => data(json!({"searchV2": {"tracksV2": {"items": [{"item": {"data": track()}}]}}})),
            _ => data(json!({"playlistV2": {"content": {"totalCount": 1, "items": [{"itemV2": {"data": track()}}]}}})),
        }
    });
    let spotify = open(&options);
    let favorites = spotify.favorites().unwrap();
    favorites.set(ItemKind::Song, "t1", false).unwrap();
    assert_eq!(favorites.set(ItemKind::Playlist, "p1", true), Err(Error::Unsupported));
    let write = seen.lock().unwrap()[0].clone();
    assert!(write.headers.contains("content-type: application/vnd.collection-v2.spotify.proto"));
    assert_eq!(write.body, b"\x0a\x05alice\x12\x0acollection\x1a\x14\x0a\x10spotify:track:t1\x18\x01");

    let source: &dyn Source = &spotify;
    let radio = source.radio().unwrap();
    assert_eq!(radio.seeded(ItemKind::Song, "t1").unwrap().unwrap()[0].id, "t1");
    assert!(radio.seeded(ItemKind::Song, "none").unwrap().is_none());
    assert!(radio.seeded(ItemKind::Playlist, "p1").unwrap().is_none());

    spotify.search("x", ItemKind::Song, 0).unwrap();
    assert_eq!(source.lyrics().unwrap().lyrics("t1", None).unwrap(), "[00:01.50]Hello\n[01:02.34]");
    let path = seen.lock().unwrap().last().unwrap().path.clone();
    assert!(path.starts_with(&format!("/color-lyrics/v2/track/t1/image/spotify:image:{}?", "ab".repeat(20))), "{path}");
    // A song from a restored queue has only its thumbnail to go on.
    source.lyrics().unwrap().lyrics("t9", Some("https://i.scdn.co/image/cafe")).unwrap();
    let path = seen.lock().unwrap().last().unwrap().path.clone();
    assert!(path.starts_with("/color-lyrics/v2/track/t9/image/spotify:image:cafe?"), "{path}");
}

#[test]
fn only_a_refused_login_is_forgotten() {
    let (_, mut options) = server(|_| data(json!({"me": {"profile": {"name": "Al"}}})));
    let answer = Arc::new(Mutex::new(Err(MintError::Unavailable)));
    let runs = Arc::new(AtomicUsize::new(0));
    let make = |options: &Options| {
        let (answer, runs) = (answer.clone(), runs.clone());
        let mint: Mint = Box::new(move || {
            runs.fetch_add(1, Ordering::SeqCst);
            answer.lock().unwrap().clone()
        });
        Spotify::new(config(), ureq::agent(), mint, options.clone())
    };
    let offline = make(&options);
    assert_eq!(offline.test(), Err(Error::Unreachable));
    assert_eq!(offline.test(), Err(Error::Unreachable));
    assert_eq!(runs.load(Ordering::SeqCst), 1); // not minted again straight away

    options.retry_after = Duration::ZERO;
    let spotify = make(&options);
    assert_eq!(spotify.test(), Err(Error::Unreachable));
    *answer.lock().unwrap() = Ok(tokens(false));
    assert_eq!(spotify.test().unwrap().detail, "Signed in as Al");
    spotify.test().unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 3); // cached

    options.recheck_after = Duration::ZERO;
    let rechecking = make(&options);
    rechecking.test().unwrap();
    rechecking.test().unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 5); // a login check sees an upgrade

    *answer.lock().unwrap() = Err(MintError::Rejected);
    let refused = make(&options);
    assert_eq!(refused.test(), Err(Error::Auth));
    assert_eq!(refused.test(), Err(Error::Auth));
    assert_eq!(runs.load(Ordering::SeqCst), 6); // a refused login is not retried
    assert!(refused.library().is_none());

    let signed_out = Spotify::new(Config::default(), ureq::agent(), Box::new(|| panic!("nothing to mint")), options.clone());
    assert!(signed_out.home().unwrap().is_empty());
    assert_eq!(signed_out.test(), Err(Error::Auth));
}

fn search(spotify: &Spotify, q: &str) -> Result<Vec<Item>> {
    spotify.search(q, ItemKind::Artist, 0)
}

#[test]
fn a_rate_limit_stops_requests_and_keeps_what_was_read() {
    let (seen, options) = server(|r| match r.json()["variables"]["searchTerm"].as_str().unwrap() {
        "limited" => (429, String::new()),
        _ => data(json!({"searchV2": {"artists": {"items": [{"data": {"uri": "spotify:artist:a1", "profile": {"name": "A"}}}]}}})),
    });
    let spotify = open(&options);
    search(&spotify, "kept").unwrap();
    assert_eq!(search(&spotify, "limited").unwrap_err(), Error::Server("Spotify searchDesktop failed (429)".into()));
    assert_eq!(search(&spotify, "kept").unwrap().len(), 1);
    let Err(Error::Server(message)) = search(&spotify, "new") else { panic!("sent while blocked") };
    assert!(message.contains("slow down. Try again in 7 s"), "{message}");
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn a_saved_page_is_shown_while_it_is_asked_again() {
    let version = Arc::new(AtomicUsize::new(1));
    let v = version.clone();
    let (seen, mut options) = server(move |_| data(json!({"me": {"profile": {"name": v.load(Ordering::SeqCst).to_string()}}})));
    let dir = std::env::temp_dir().join(format!("serafin-spotify-{}", std::process::id()));
    options.snapshot_dir = Some(dir.clone());
    assert_eq!(open(&options).test().unwrap().detail, "Signed in as 1");
    let account = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let file = std::fs::read_dir(account).unwrap().next().unwrap().unwrap().path();
    let old = SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(file).unwrap().set_modified(old).unwrap();

    version.store(2, Ordering::SeqCst);
    let restarted = open(&options);
    assert_eq!(restarted.test().unwrap().detail, "Signed in as 1");
    for _ in 0..100 {
        if restarted.test().unwrap().detail == "Signed in as 2" {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(restarted.test().unwrap().detail, "Signed in as 2");
    assert_eq!(seen.lock().unwrap().len(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The write endpoints; `refused` is a playlist change body that fails.
fn writes(r: &Request, refused: &str) -> Reply {
    if !refused.is_empty() && String::from_utf8_lossy(&r.body).contains(refused) {
        return (500, String::new());
    }
    let reply = match r.path.as_str() {
        "/query" => return data(json!({"me": {"libraryV3": {"totalCount": 0, "items": []}}})),
        "/playlist/v2/playlist" => json!({"uri": "spotify:playlist:new"}),
        "/v4/playlist" => json!({"uploadToken": "tok"}),
        p if p.ends_with("/register-image") => json!({"picture": "pic"}),
        _ => json!({"revision": "r1"}),
    };
    (200, reply.to_string())
}

const ROOTLIST: &str = "/playlist/v2/user/alice/rootlist/changes";
const CHANGES: &str = "/playlist/v2/playlist/new/changes";

fn paths(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().map(|r| r.path.clone()).collect()
}

#[test]
fn creating_a_playlist_saves_it_fills_it_and_reads_the_library_again() {
    let (seen, mut options) = server(|r| writes(r, ""));
    let dir = std::env::temp_dir().join(format!("serafin-spotify-writes-{}", std::process::id()));
    options.snapshot_dir = Some(dir.clone());
    // Left on disk by an earlier run, so not in memory.
    open(&options).library().unwrap().saved(ItemKind::Playlist).unwrap();
    let spotify = open(&options);
    let playlists = (&spotify as &dyn Source).playlists().unwrap();
    let songs: Vec<String> = (0..101).map(|n| format!("t{n}")).collect();
    assert_eq!(playlists.create("Mix", "About", &songs).unwrap(), "new");
    spotify.library().unwrap().saved(ItemKind::Playlist).unwrap();
    assert_eq!(paths(&seen), ["/query", "/playlist/v2/playlist", ROOTLIST, CHANGES, CHANGES, "/query"]);
    let seen = seen.lock().unwrap();
    let values = &seen[1].json()["ops"][0]["updateListAttributes"]["newAttributes"]["values"];
    assert_eq!((values["name"].as_str(), values["description"].as_str()), (Some("Mix"), Some("About")));
    assert_eq!(seen[2].json()["deltas"][0]["ops"][0]["add"]["items"][0]["uri"], "spotify:playlist:new");
    let last = &seen[4].json()["deltas"][0]["ops"][0]["add"];
    assert_eq!((last["items"][0]["uri"].as_str(), last["addLast"].as_bool()), (Some("spotify:track:t100"), Some(true)));
    assert_eq!(playlists.delete("liked"), Err(Error::Unsupported));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn songs_are_moved_in_front_of_others() {
    let (seen, options) = server(|r| writes(r, ""));
    let spotify = open(&options);
    (&spotify as &dyn Source).playlists().unwrap().reorder("new", &[("b".into(), Some("a".into())), ("a".into(), None)]).unwrap();
    let movs: Vec<_> = seen.lock().unwrap().iter().map(|r| r.json()["deltas"][0]["ops"][0]["mov"].clone()).collect();
    assert_eq!(movs, [json!({"items": [{"uri": "spotify:track:b"}], "addBeforeItem": {"uri": "spotify:track:a"}}), json!({"items": [{"uri": "spotify:track:a"}], "addLast": true})]);
}

#[test]
fn a_playlist_that_cant_be_filled_is_removed() {
    let (seen, options) = server(|r| writes(r, "spotify:track:dead"));
    let spotify = open(&options);
    assert!((&spotify as &dyn Source).playlists().unwrap().create("Mix", "", &["dead".into()]).is_err());
    assert_eq!(paths(&seen), ["/playlist/v2/playlist", ROOTLIST, CHANGES, ROOTLIST]);
    assert_eq!(seen.lock().unwrap()[3].json()["deltas"][0]["ops"][0]["rem"]["items"][0]["uri"], "spotify:playlist:new");
}

#[test]
fn a_cover_is_uploaded_registered_and_set() {
    let (seen, options) = server(|r| writes(r, ""));
    let spotify = open(&options);
    let images = (&spotify as &dyn Source).images().unwrap();
    assert_eq!(images.set_image(ItemKind::Playlist, "new", b"png", "image/png"), Err(Error::Unsupported));
    images.set_image(ItemKind::Playlist, "new", b"jpeg", "image/jpeg").unwrap();
    assert_eq!(paths(&seen), ["/v4/playlist", "/playlist/v2/playlist/new/register-image", CHANGES]);
    let seen = seen.lock().unwrap();
    assert!(seen[0].headers.contains("content-type: image/jpeg") && seen[0].body == b"jpeg");
    assert_eq!(seen[1].json()["uploadToken"], "tok");
    assert_eq!(seen[2].json()["deltas"][0]["ops"][0]["updateListAttributes"]["newAttributes"]["values"]["picture"], "pic");
}
