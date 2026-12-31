use serafin_sources::{jellyfin::Jellyfin, *};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    /// "METHOD /path?query body"
    seen: Vec<String>,
    logins: u32,
    reject_next: bool,
    password: String,
    added: String,
}

const SONG2: &str = r#"{"Id":"s2","Name":"Two","Type":"Audio","Artists":["Artist"]}"#;
const SONG: &str = r#"{"Id":"s1","Name":"Hey","Type":"Audio","Artists":["Artist"],"ArtistItems":[{"Id":"ar1","Name":"Artist"}],"Album":"Alb","AlbumId":"a1","RunTimeTicks":2150000000,"ImageTags":{"Primary":"x"},"NormalizationGain":-8.0,"MediaSources":[{"Container":"flac","Bitrate":900000}]}"#;
const ALBUM: &str = r#"{"Id":"a1","Name":"Alb","Type":"MusicAlbum","ProductionYear":2021,"AlbumArtist":"Main","AlbumArtists":[{"Id":"main1","Name":"Main"}],"Artists":["Guest"],"ArtistItems":[{"Id":"g1","Name":"Guest"}]}"#;

fn items(l: &str) -> (u16, String) {
    (200, format!(r#"{{"Items":[{l}]}}"#))
}

fn route(s: &mut State, method: &str, target: &str, token: &str, body: &str) -> (u16, String) {
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    let ok = |b: &str| (200, b.to_string());
    match path {
        "/System/Info/Public" => ok(r#"{"ProductName":"Jellyfin Server","Version":"10.9.11"}"#),
        "/Users/AuthenticateByName" if body.contains(&format!(r#""Pw":"{}""#, s.password)) => {
            s.logins += 1;
            ok(&format!(r#"{{"AccessToken":"tok{}","User":{{"Id":"u1"}}}}"#, s.logins))
        }
        "/Users/AuthenticateByName" => (401, String::new()),
        _ if s.reject_next && token == "tok1" => {
            s.reject_next = false;
            (401, String::new())
        }
        "/Playlists" if method == "POST" => ok(r#"{"Id":"p9"}"#),
        "/Playlists/p1/Items" if method == "GET" => items(r#"{"Id":"s1","PlaylistItemId":"e1"},{"Id":"s3","PlaylistItemId":"e3"},{"Id":"s1","PlaylistItemId":"e4"}"#),
        "/Items/locked" => (403, String::new()),
        "/Items" if q.contains("AlbumArtistIds=ar1") => items(ALBUM),
        "/Items/a1" => ok(ALBUM),
        "/Items/p1" if method == "GET" => ok(r#"{"Id":"p1","Name":"MyMix","Type":"Playlist","UserData":{"IsFavorite":true}}"#),
        "/Items/ar1" => ok(r#"{"Id":"ar1","Name":"Main","Type":"MusicArtist"}"#),
        "/Items/ar2" => ok(r#"{"Id":"ar2","Name":"Fav","Type":"MusicArtist","UserData":{"IsFavorite":true}}"#),
        "/Items" if q.contains("SortBy=DateCreated") => items(&s.added),
        "/Items" if q.contains("Audio") => items(SONG),
        "/Items" if q.contains("Ids=") => items(&format!("{SONG2},{SONG}")),
        "/Items/s1" => ok(SONG),
        "/Items/s1/InstantMix" => items(SONG),
        "/Audio/s1/Lyrics" => ok(r#"{"Lyrics":[{"Start":615000000,"Text":"la"},{"Text":"da"}]}"#),
        _ if method != "GET" => (204, String::new()),
        _ => items(""),
    }
}

fn server() -> (Arc<Mutex<State>>, Config) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(State { password: "pw".into(), ..Default::default() }));
    let shared = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut words = first.split(' ');
            let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
            let (mut length, mut token) = (0, String::new());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() <= 2 {
                    break;
                }
                let line = line.to_lowercase();
                if let Some(n) = line.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if let Some(t) = line.strip_prefix("x-emby-token:") {
                    token = t.trim().into();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8_lossy(&body);
            let (code, out) = {
                let mut s = shared.lock().unwrap();
                s.seen.push(format!("{method} {target} {body}"));
                route(&mut s, method, target, &token, &body)
            };
            let _ = write!(reader.get_mut(), "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let config = Config { id: "jf".into(), name: "J".into(), url: Some(url), username: Some("me".into()), secret: Some("pw".into()) };
    (state, config)
}

fn open(config: &Config) -> Jellyfin {
    Jellyfin::new(config.clone(), ureq::agent())
}

fn saw(state: &Mutex<State>, f: impl Fn(&str) -> bool) -> bool {
    state.lock().unwrap().seen.iter().any(|r| f(r))
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn test_reports_version_and_errors() {
    let (state, config) = server();
    assert_eq!(open(&config).test().unwrap().detail, "Jellyfin 10.9.11 as me");
    assert!(open(&config).ping());
    assert!(!open(&Config { url: Some("http://127.0.0.1:1".into()), ..config.clone() }).ping());
    state.lock().unwrap().password = "other".into();
    assert_eq!(open(&config).test(), Err(Error::Auth));
    assert_eq!(open(&Config { url: Some("http://127.0.0.1:1".into()), ..config.clone() }).test(), Err(Error::Unreachable));
    assert_eq!(open(&Config { url: None, ..config }).test(), Err(Error::BadUrl));
}

#[test]
fn signs_in_again_once_on_401() {
    let (state, config) = server();
    let jf = open(&config);
    jf.search("x", ItemKind::Song, 0).unwrap();
    state.lock().unwrap().reject_next = true;
    jf.search("x", ItemKind::Song, 0).unwrap();
    assert_eq!(state.lock().unwrap().logins, 2);
}

#[test]
fn search_and_stream() {
    let (state, config) = server();
    let jf = open(&config);
    let r = jf.search("hey", ItemKind::Song, 0).unwrap().remove(0);
    assert_eq!((r.kind, r.id.as_str(), r.subtitle.as_deref(), r.duration_sec), (ItemKind::Song, "s1", Some("Artist"), Some(215)));
    assert_eq!((r.album_id.as_deref(), r.artist_id.as_deref()), (Some("a1"), Some("ar1")));
    let thumb = r.thumbnail.unwrap();
    assert!(thumb.contains("/Items/s1/Images/Primary") && !thumb.contains("api_key"));
    assert!(saw(&state, |r| r.contains("searchTerm=hey") && r.contains("IncludeItemTypes=Audio")));
    let Playback::Http(s) = jf.stream("s1").unwrap() else { panic!("not plain http") };
    assert!(s.url.ends_with("/Audio/s1/stream?static=true&api_key=tok1"));
    assert_eq!((s.mime.as_str(), s.duration_sec, s.bitrate, s.loudness_lufs), ("audio/flac", Some(215), Some(900_000), Some(-10.0)));
    assert!(s.headers.is_empty() && s.range_chunk.is_none());
    assert_eq!(Source::lyrics(&jf).unwrap().lyrics("s1", None).unwrap(), "[01:01.50]la\nda");
}

#[test]
fn home_shelves() {
    let (state, config) = server();
    let shelves: Vec<_> = open(&config).home().unwrap().into_iter().filter_map(|s| s.shelf).collect();
    assert_eq!(shelves, ["continue", "played", "mixes"]);
    assert!(saw(&state, |r| r.contains("SortBy=DatePlayed") && r.contains("Filters=IsPlayed")));
    assert!(!saw(&state, |r| r.contains("/UserItems/Resume")));
}

#[test]
fn recently_added_groups_by_album_and_keeps_played_tracks() {
    let (state, config) = server();
    let track = |id: &str, album: &str| {
        format!(r#"{{"Id":"{id}","Name":"{id}","Type":"Audio","AlbumId":"{album}","Album":"LP {album}","AlbumArtist":"Main","AlbumPrimaryImageTag":"g","UserData":{{"Played":true}}}}"#)
    };
    state.lock().unwrap().added = [track("n1", "x"), track("n2", "y"), track("n3", "x")].join(",");
    let recent = open(&config).home().unwrap().into_iter().find(|s| s.shelf.as_deref() == Some("recent")).unwrap().items;
    assert_eq!(recent.iter().map(|i| (i.kind, i.id.as_str(), i.title.as_str())).collect::<Vec<_>>(), [(ItemKind::Album, "x", "LP x"), (ItemKind::Song, "n2", "n2")]);
    assert_eq!(recent[0].subtitle.as_deref(), Some("Main"));
    assert!(recent[0].thumbnail.as_ref().unwrap().contains("/Items/x/Images/Primary"));
    assert!(!saw(&state, |r| r.contains("/Items/Latest")));
}

#[test]
fn artist_page_and_discography() {
    let (state, config) = server();
    let jf = open(&config);
    let page = jf.page(ItemKind::Artist, "ar1").unwrap();
    assert!(page.tracks.is_empty() && !page.subscribed);
    assert_eq!((page.sections[0].title.as_str(), page.channel_id.as_deref()), ("Top songs", Some("ar1")));
    assert!(saw(&state, |r| r.contains("ContributingArtistIds=ar1")));
    assert!(jf.page(ItemKind::Artist, "ar2").unwrap().subscribed);
    let releases = jf.discography("ar1").unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!((releases[0].item.subtitle.as_deref(), releases[0].item.artist_id.as_deref()), (Some("Main · 2021"), Some("main1")));
    assert_eq!(releases[0].tracks[0].id, "s1");
}

#[test]
fn favorites_playlist_random_and_tracks_by_ids() {
    let (state, config) = server();
    let jf = open(&config);
    assert_eq!(jf.library().unwrap().saved(ItemKind::Playlist).unwrap()[0].id, "favorites");
    assert_eq!(jf.page(ItemKind::Playlist, "favorites").unwrap().tracks[0].id, "s1");
    assert!(saw(&state, |r| r.contains("Filters=IsFavorite")));
    assert_eq!(Source::radio(&jf).unwrap().random().unwrap()[0].id, "s1");
    let last = state.lock().unwrap().seen.last().unwrap().clone();
    assert!(last.contains("SortBy=Random") && !last.contains("IsFavorite"));
    let found = jf.tracks_by_ids(&ids(&["s1", "nope", "s2"])).unwrap();
    // The fake answers an audio-less query with both songs, in the other order.
    assert_eq!(found.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["s1", "s2"]);
    assert!(saw(&state, |r| r.contains("Ids=s1%2Cnope%2Cs2")));
}

#[test]
fn saved_state_and_favoriting() {
    let (state, config) = server();
    let jf = open(&config);
    assert!(!jf.library().unwrap().saved(ItemKind::Playlist).unwrap()[0].savable);
    assert!(!jf.page(ItemKind::Playlist, "favorites").unwrap().item.savable);
    let album = jf.page(ItemKind::Album, "a1").unwrap().item;
    assert_eq!((album.savable, album.saved), (true, Some(false)));
    let playlist = jf.page(ItemKind::Playlist, "p1").unwrap().item;
    assert_eq!((playlist.savable, playlist.saved), (true, Some(true)));
    let favorites = jf.favorites().unwrap();
    assert_eq!(favorites.set(ItemKind::Playlist, "favorites", true), Err(Error::Unsupported));
    favorites.set(ItemKind::Album, "a1", true).unwrap();
    favorites.set(ItemKind::Artist, "ar1", false).unwrap();
    assert!(saw(&state, |r| r.starts_with("POST /UserFavoriteItems/a1?")));
    assert!(saw(&state, |r| r.starts_with("DELETE /UserFavoriteItems/ar1?")));
}

#[test]
fn reports_positions_in_ticks() {
    let (state, config) = server();
    let jf = open(&config);
    let report = jf.reporter().unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    for event in [Play::Start { pos: 12.5 }, Play::Progress { pos: 20.0, paused: true }, Play::Finish { at: now, pos: 30.0, len: 60.0 }, Play::Finish { at: 1, pos: 30.0, len: 60.0 }, Play::Stop { pos: 30.0 }] {
        report.report("s1", event).unwrap();
    }
    let sent: Vec<String> = state.lock().unwrap().seen.iter().filter(|r| r.contains("/Sessions/")).cloned().collect();
    assert_eq!(sent.len(), 6);
    assert!(sent[0].starts_with("POST /Sessions/Playing ") && sent[0].contains(r#""PositionTicks":125000000"#) && sent[0].contains(r#""IsPaused":false"#));
    assert!(sent[1].starts_with("POST /Sessions/Playing/Progress ") && sent[1].contains(r#""PositionTicks":200000000"#) && sent[1].contains(r#""IsPaused":true"#));
    // A play that counts is stopped at its full length, then carries on; one sent late does not come back.
    assert!(sent[2].starts_with("POST /Sessions/Playing/Stopped ") && sent[2].contains(r#""PositionTicks":600000000"#));
    assert!(sent[3].starts_with("POST /Sessions/Playing/Progress ") && sent[3].contains(r#""PositionTicks":300000000"#) && sent[3].contains(r#""IsPaused":false"#));
    assert!(sent[4].starts_with("POST /Sessions/Playing/Stopped ") && sent[4].contains(r#""PositionTicks":600000000"#));
    // Leaving a song never counts it.
    assert!(sent[5].starts_with("POST /Sessions/Playing/Stopped ") && sent[5].contains(r#""PositionTicks":0"#));
}

#[test]
fn playlist_writes_image_and_refusal() {
    let (state, config) = server();
    let jf = open(&config);
    let lists = jf.playlists().unwrap();
    assert_eq!(lists.create("Mix", "", &ids(&["s1", "s2"])).unwrap(), "p9");
    assert!(saw(&state, |r| r.starts_with("POST /Playlists ") && r.contains(r#""Name":"Mix""#) && r.contains(r#""s2""#) && r.contains(r#""UserId":"u1""#)));
    lists.rename("p1", "New").unwrap();
    assert!(saw(&state, |r| r.starts_with("POST /Playlists/p1 ") && r.contains(r#""Name":"New""#)));
    lists.add("p1", &ids(&["s1", "s2"]), false).unwrap();
    assert!(saw(&state, |r| r.starts_with("POST /Playlists/p1/Items?") && r.contains("ids=s1%2Cs2")));
    assert!(!saw(&state, |r| r.contains("/Move/")));
    lists.add("p1", &ids(&["s3", "s1"]), true).unwrap();
    assert!(saw(&state, |r| r.starts_with("POST /Playlists/p1/Items/e3/Move/0 ")) && saw(&state, |r| r.starts_with("POST /Playlists/p1/Items/e4/Move/1 ")));
    lists.remove("p1", &ids(&["s1"])).unwrap();
    // Both entries of the song that is in the playlist twice go, and the other song stays.
    assert!(saw(&state, |r| r.starts_with("DELETE /Playlists/p1/Items?") && r.contains("entryIds=e1%2Ce4")));
    // s1 also comes after s3; its first copy goes last.
    lists.reorder("p1", &[("s1".into(), None)]).unwrap();
    assert!(saw(&state, |r| r.starts_with("POST /Playlists/p1/Items/e1/Move/2 ")));
    lists.delete("p1").unwrap();
    assert!(saw(&state, |r| r.starts_with("DELETE /Items/p1 ")));
    for (bytes, encoded) in [(&[1u8, 2, 3][..], "AQID"), (&[1, 2][..], "AQI="), (&[255][..], "/w==")] {
        jf.images().unwrap().set_image(ItemKind::Playlist, "p1", bytes, "image/png").unwrap();
        assert!(saw(&state, |r| r.starts_with("POST /Items/p1/Images/Primary ") && r.ends_with(encoded)));
    }
    assert!(lists.delete("locked").unwrap_err().to_string().contains("isn't allowed"));
}
