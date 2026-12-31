use serafin_sources::{soundcloud::SoundCloud, *};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    valid_id: String,
    web_hits: usize,
    /// "METHOD path?query"
    seen: Vec<String>,
}

fn reply(base: &str, path: &str) -> Option<String> {
    let user = r#""user":{"id":7,"username":"Up","avatar_url":"https://i1.sndcdn.com/u-large.jpg"}"#;
    let track = |id: u32, title: &str| format!(r#"{{"kind":"track","id":{id},"title":"{title}",{user}}}"#);
    let tc = |url: &str, protocol: &str, preset: &str, mime: &str| {
        format!(r#"{{"url":"{base}/api/{url}","preset":"{preset}","format":{{"protocol":"{protocol}","mime_type":"{mime}"}}}}"#)
    };
    let lp = format!(r#"{{"kind":"playlist","id":5,"title":"LP","is_album":true,{user},"tracks":[{{"id":42}}]}}"#);
    let of = |items: &str| format!(r#"{{"collection":[{items}]}}"#);
    Some(match path {
        "/search/tracks" => of(&format!(
            r#"{{"kind":"track","id":42,"title":"Song","duration":123456,"artwork_url":"https://i1.sndcdn.com/a-large.jpg",{user}}},
               {{"kind":"track","id":43,"title":"NoArt","duration":1000,"artwork_url":null,{user}}}"#
        )),
        "/search/albums" | "/users/7/albums" => of(&lp),
        "/search/users" => of(r#"{"kind":"user","id":7,"username":"Up"}"#),
        "/playlists/5" => format!(r#"{{"kind":"playlist","id":5,"title":"LP","is_album":true,{user},"tracks":[{},{{"id":99}}]}}"#, track(42, "Song")),
        "/playlists/6" => format!(r#"{{"kind":"playlist","id":6,"title":"Mix",{user},"tracks":[{}]}}"#, track(42, "Song")),
        "/tracks" => format!("[{}]", track(99, "Stub filled")),
        "/tracks/42" => format!(
            r#"{{"id":42,"duration":5000,"track_authorization":"auth1","media":{{"transcodings":[{},{}]}}}}"#,
            tc("hls", "hls", "", "audio/mpegurl"),
            tc("prog", "progressive", "mp3_1_0", "audio/mpeg")
        ),
        "/tracks/43" => format!(r#"{{"id":43,"media":{{"transcodings":[{}]}}}}"#, tc("hls", "hls", "", "audio/mpegurl")),
        "/tracks/44" => format!(
            r#"{{"id":44,"duration":9000,"track_authorization":"a","media":{{"transcodings":[{},{},{}]}}}}"#,
            tc("h96", "hls", "aac_96k", "audio/mp4"),
            tc("h160", "hls", "aac_160k", "audio/mp4"),
            tc("henc", "ctr-encrypted-hls", "aac_256k", "audio/mp4")
        ),
        "/tracks/45" => r#"{"id":45,"media":{"transcodings":[{"url":"http://elsewhere.invalid/x","format":{"protocol":"progressive"}}]}}"#.into(),
        "/tracks/50" => track(50, "Loose"),
        "/prog" => r#"{"url":"https://cf-media.sndcdn.com/real.mp3"}"#.into(),
        "/h160" => r#"{"url":"https://cf-hls-media.sndcdn.com/pl/160.m3u8"}"#.into(),
        "/users/7" => r#"{"kind":"user","id":7,"username":"Up","description":"bio"}"#.into(),
        "/users/7/toptracks" => of(&track(42, "Song")),
        "/users/7/tracks" => format!(
            r#"{{"collection":[{},{{"kind":"track","id":50,"title":"Loose","created_at":"2020-05-01T00:00:00Z",{user}}}],"next_href":"{base}/api/more?limit=50"}}"#,
            track(42, "Song")
        ),
        "/more" => of(&format!(r#"{{"kind":"track","id":51,"title":"Later","created_at":"2022-01-01T00:00:00Z",{user}}}"#)),
        "/me" => r#"{"id":1,"username":"me"}"#.into(),
        "/system-playlists/soundcloud:system-playlists:track-stations:42" => format!(
            r#"{{"kind":"system-playlist","urn":"soundcloud:system-playlists:track-stations:42","title":"Station","tracks":[{}]}}"#,
            track(42, "Song")
        ),
        "/tracks/42/related" => of(&track(50, "Loose")),
        "/users/7/playlists_without_albums" | "/users/1/track_likes" | "/users/1/playlist_likes" | "/users/1/playlists_without_albums" => of(""),
        "/playlists/9" => r#"{"id":9,"kind":"playlist","title":"Mine","track_count":3,"tracks":[{"id":1},{"id":2},{"id":3}]}"#.into(),
        "/playlists/8" => r#"{"id":8,"kind":"playlist","title":"Mine","track_count":3,"tracks":[{"id":1}]}"#.into(),
        "/playlists" => r#"{"id":77}"#.into(),
        "/me/followings/7" | "/users/1/track_likes/50" | "/users/1/playlist_likes/5" | "/users/1/playlist_likes/6" => "{}".into(),
        _ => return None,
    })
}

/// A one-thread fake of soundcloud.com and its API. API routes answer 401 unless the current client_id is presented.
fn server() -> (Arc<Mutex<State>>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(State { valid_id: "idoneaaaaaaaaaaaaaaa".into(), ..Default::default() }));
    let (shared, url) = (state.clone(), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = String::new();
            let mut length = 0;
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            let mut words = first.split(' ');
            let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
            let (path, query) = target.split_once('?').unwrap_or((target, ""));
            let mut st = shared.lock().unwrap();
            let (status, body) = if path == "/" {
                st.web_hits += 1;
                (200, format!(r#"<script src="{url}/assets/app.js"></script>"#))
            } else if path == "/assets/app.js" {
                (200, format!(r#"var x={{client_id:"{}"}}"#, st.valid_id))
            } else {
                st.seen.push(format!("{method} {target} {}", String::from_utf8_lossy(&sent)));
                if !query.contains(&format!("client_id={}", st.valid_id)) {
                    (401, "{}".into())
                } else {
                    path.strip_prefix("/api").and_then(|p| reply(&url, p)).map_or((404, "{}".into()), |b| (200, b))
                }
            };
            let _ = write!(reader.get_mut(), "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (state, base)
}

fn open(base: &str, secret: Option<&str>) -> SoundCloud {
    let config = Config { id: "sc".into(), name: "SC".into(), secret: secret.map(Into::into), ..Default::default() };
    let mut s = SoundCloud::new(config, ureq::agent());
    (s.api, s.web, s.helper) = (format!("{base}/api"), base.into(), None);
    s
}

fn sent(state: &Mutex<State>, needle: &str) -> bool {
    state.lock().unwrap().seen.iter().any(|r| r.contains(needle))
}

fn titles(pages: &[Page]) -> Vec<&str> {
    pages.iter().map(|p| p.item.title.as_str()).collect()
}

#[test]
fn maps_search_results() {
    let (_, base) = server();
    let s = open(&base, None);
    let songs = s.search("x", ItemKind::Song, 0).unwrap();
    let a = &songs[0];
    assert_eq!((a.kind, a.id.as_str(), a.title.as_str(), a.subtitle.as_deref()), (ItemKind::Song, "42", "Song", Some("Up")));
    assert_eq!((a.duration_sec, a.artist_id.as_deref()), (Some(123), Some("7")));
    assert_eq!(a.thumbnail.as_deref(), Some("https://i1.sndcdn.com/a-t300x300.jpg"));
    assert_eq!(songs[1].thumbnail.as_deref(), Some("https://i1.sndcdn.com/u-t300x300.jpg"));
    assert_eq!(s.search("x", ItemKind::Album, 0).unwrap()[0].kind, ItemKind::Album);
    assert_eq!(s.search("x", ItemKind::Artist, 0).unwrap()[0].kind, ItemKind::Artist);
}

#[test]
fn rediscovers_client_id_once_on_401() {
    let (state, base) = server();
    let s = open(&base, None);
    s.search("x", ItemKind::Song, 0).unwrap();
    state.lock().unwrap().valid_id = "idtwobbbbbbbbbbbbbbb".into();
    assert_eq!(s.search("x", ItemKind::Song, 0).unwrap().len(), 2);
    assert_eq!(state.lock().unwrap().web_hits, 2);
}

#[test]
fn streams() {
    let (state, base) = server();
    let s = open(&base, None);
    let Playback::Http(st) = s.stream("42").unwrap() else { panic!("not progressive") };
    assert_eq!((st.url.as_str(), st.mime.as_str(), st.duration_sec), ("https://cf-media.sndcdn.com/real.mp3", "audio/mpeg", Some(5)));
    assert!(sent(&state, "track_authorization=auth1"));
    let Playback::Hls(st) = s.stream("44").unwrap() else { panic!("not HLS") };
    assert_eq!((st.url.as_str(), st.mime.as_str(), st.bitrate), ("https://cf-hls-media.sndcdn.com/pl/160.m3u8", "audio/mp4", Some(160_000)));
    assert!(s.stream("43").is_err());
    // A transcoding URL off the API is refused, so the token can't leave it; no error quotes an address.
    for id in ["45", "404"] {
        assert!(!s.stream(id).unwrap_err().to_string().contains("http:"));
    }
}

#[test]
fn playlist_fills_stub_tracks() {
    let (_, base) = server();
    let p = open(&base, None).page(ItemKind::Album, "5").unwrap();
    assert_eq!(p.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Song", "Stub filled"]);
    assert_eq!(p.item.kind, ItemKind::Album);
}

#[test]
fn artist_page_is_shelves_not_a_track_list() {
    let (_, base) = server();
    let p = open(&base, None).page(ItemKind::Artist, "7").unwrap();
    assert!(p.tracks.is_empty());
    assert_eq!(p.sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Top songs", "Albums"]);
    assert_eq!(p.description.as_deref(), Some("bio"));
}

#[test]
fn discography_has_albums_and_every_loose_track_across_pages() {
    let (state, base) = server();
    let sc = open(&base, None);
    let rels = sc.releases("7").unwrap();
    assert_eq!(titles(&rels), ["Later", "Loose", "LP"]);
    assert_eq!(rels[0].tracks[0].title, "Later");
    assert!(rels[2].tracks.is_empty(), "albums stay lazy in releases()");
    assert!(!sent(&state, "/api/playlists/5"), "releases() avoids N+1 playlist fetches");

    let d = sc.discography("7").unwrap();
    assert_eq!(titles(&d), ["Later", "Loose", "LP"]);
    assert_eq!(d[0].item.id, "t-51");
    assert_eq!(d[0].item.subtitle.as_deref(), Some("Up · 2022"));
    assert_eq!(d[0].tracks[0].title, "Later");
}

#[test]
fn abilities_depend_on_token() {
    let (_, base) = server();
    let anon = open(&base, None);
    assert!(anon.favorites().is_none());
    assert_eq!(anon.test().unwrap().detail, "Not signed in (search and streaming only)");
    assert!(anon.library().is_none());
    let auth = open(&base, Some("tok"));
    assert!(auth.favorites().is_some());
    assert_eq!(auth.test().unwrap().detail, "Signed in as me");
}

#[test]
fn radio_uses_the_station_and_falls_back_to_related() {
    let (state, base) = server();
    let s = open(&base, None);
    let radio = Source::radio(&s).unwrap();
    assert_eq!(radio.seeded(ItemKind::Song, "42").unwrap().unwrap()[0].title, "Song");
    assert!(!sent(&state, "/related"));
    assert!(radio.seeded(ItemKind::Album, "5").unwrap().is_none());
    // The fake has no station for 43 and no related list either, so the error comes from the fallback.
    assert!(radio.seeded(ItemKind::Song, "43").is_err());
    assert!(sent(&state, "/api/tracks/43/related"));
}

#[test]
fn save_and_subscribe_handle_singles_favorites_system_playlists_and_sets() {
    let (state, base) = server();
    let (auth, anon) = (open(&base, Some("tok")), open(&base, None));
    assert!(!anon.page(ItemKind::Album, "t-50").unwrap().item.savable);
    assert!(auth.page(ItemKind::Album, "t-50").unwrap().item.savable);
    let favorites = auth.favorites().unwrap();
    favorites.set(ItemKind::Album, "t-50", true).unwrap();
    assert!(sent(&state, "PUT /api/users/1/track_likes/50"));
    assert!(!sent(&state, "playlist_likes/50"));

    assert!(!auth.library().unwrap().saved(ItemKind::Playlist).unwrap()[0].savable);
    assert!(!auth.page(ItemKind::Playlist, "favorites").unwrap().item.savable);
    assert_eq!(favorites.set(ItemKind::Playlist, "favorites", true), Err(Error::Unsupported));

    let system = "soundcloud:system-playlists:track-stations:42";
    assert!(!auth.page(ItemKind::Playlist, system).unwrap().item.savable);
    assert_eq!(favorites.set(ItemKind::Playlist, system, true), Err(Error::Unsupported));

    assert!(auth.page(ItemKind::Album, "5").unwrap().item.savable);
    assert!(auth.page(ItemKind::Playlist, "6").unwrap().item.savable);
    favorites.set(ItemKind::Album, "5", true).unwrap();
    favorites.set(ItemKind::Playlist, "6", true).unwrap();
    assert!(sent(&state, "PUT /api/users/1/playlist_likes/5"));
    assert!(sent(&state, "PUT /api/users/1/playlist_likes/6"));

    let artist = auth.page(ItemKind::Artist, "7").unwrap();
    assert_eq!((artist.channel_id.as_deref(), artist.subscribed), (Some("7"), true));
    favorites.set(ItemKind::Artist, "7", false).unwrap();
    assert!(sent(&state, "DELETE /api/me/followings/7"));
}

#[cfg(unix)]
#[test]
fn likes_go_through_the_login_helper_when_there_is_one() {
    let (state, base) = server();
    let mut s = open(&base, Some("tok"));
    s.helper = Some("true".into());
    s.favorites().unwrap().set(ItemKind::Song, "50", true).unwrap();
    assert!(!sent(&state, "PUT "));
    s.helper = Some("false".into());
    assert_eq!(s.favorites().unwrap().set(ItemKind::Song, "50", true), Err(Error::Server("SoundCloud like failed".into())));
}

#[test]
fn edits_playlists() {
    let (state, base) = server();
    assert!(open(&base, None).playlists().is_none());
    let s = open(&base, Some("t"));
    let p = s.playlists().unwrap();
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(p.create("New", "", &ids(&["1", "2"])).unwrap(), "77");
    assert!(sent(&state, "POST /api/playlists?") && sent(&state, r#""tracks":[1,2]"#));
    p.add("9", &ids(&["4", "1"]), true).unwrap();
    assert!(sent(&state, r#"{"playlist":{"tracks":[4,1,2,3]}}"#));
    p.remove("9", &ids(&["2"])).unwrap();
    assert!(sent(&state, r#"{"playlist":{"tracks":[1,3]}}"#));
    p.reorder("9", &[("3".into(), Some("1".into()))]).unwrap();
    assert!(sent(&state, r#"{"playlist":{"tracks":[3,1,2]}}"#));
    p.rename("9", "Other").unwrap();
    assert!(sent(&state, r#"{"playlist":{"title":"Other"}}"#));
    p.delete("9").unwrap();
    assert!(sent(&state, "DELETE /api/playlists/9?"));
    // Two of its songs can't be read: writing the list back would remove them.
    assert!(p.add("8", &ids(&["4"]), false).is_err());
    assert!(!sent(&state, "PUT /api/playlists/8"));
}
