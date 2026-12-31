use serafin_sources::{youtube::*, *};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Request {
    target: String,
    headers: String,
    body: Vec<u8>,
}

impl Request {
    fn json(&self) -> Value {
        let mut v: Value = serde_json::from_slice(&self.body).unwrap();
        v.as_object_mut().unwrap().remove("context");
        v
    }
}

type Seen = Arc<Mutex<Vec<Request>>>;

/// A one-thread HTTP server that records each request and answers with `reply(request)`.
fn server(reply: impl Fn(&Request) -> Value + Send + 'static) -> (Seen, YouTube) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}/youtubei/v1", listener.local_addr().unwrap());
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
            let request = Request { target, headers, body };
            log.lock().unwrap().push(request.clone());
            let out = reply(&request).to_string();
            let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nX-Goog-Upload-Id: up 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    (seen, open(api, Some(r#"{"cookie":"SAPISID=fake"}"#)))
}

fn open(api: String, secret: Option<&str>) -> YouTube {
    let config = Config { id: "yt".into(), secret: secret.map(Into::into), ..Default::default() };
    YouTube::new(config, ureq::agent(), Box::new(|_| Err(Error::Unsupported)), Options { api, ..Default::default() })
}

fn ok() -> Value {
    json!({ "status": "STATUS_SUCCEEDED" })
}

fn bodies(seen: &Seen, path: &str) -> Vec<Value> {
    seen.lock().unwrap().iter().filter(|r| r.target.contains(path)).map(Request::json).collect()
}

fn link(id: &str, page: &str) -> Value {
    json!({"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}})
}

fn card(id: &str, page: &str, menu: Value) -> Value {
    json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": id}]}, "navigationEndpoint": link(id, page), "menu": menu}})
}

fn row(video: &str, entry: &str) -> Value {
    json!({"musicResponsiveListItemRenderer": {
        "playlistItemData": {"videoId": video, "playlistSetVideoId": entry},
        "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": video}]}}}],
    }})
}

fn more(token: &str) -> Value {
    json!({"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": token}}}})
}

/// A two page playlist: a, b then c.
fn playlist(r: &Request) -> Value {
    if r.target.contains("edit_playlist") {
        ok()
    } else if r.json()["continuation"] == "p2" {
        json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [row("c", "C")]}}]})
    } else {
        json!({"contents": {"musicPlaylistShelfRenderer": {"contents": [row("a", "A"), row("b", "B"), more("p2")]}}})
    }
}

#[test]
fn account_and_errors() {
    let (seen, yt) = server(|_| {
        json!({"actions": [{"openPopupAction": {"popup": {"multiPageMenuRenderer": {"header": {"activeAccountHeaderRenderer": {
            "accountName": {"runs": [{"text": "Someone"}]},
            "accountPhoto": {"thumbnails": [{"url": "pic", "width": 88}]},
        }}}}}}]})
    });
    let account = yt.test().unwrap();
    assert_eq!((account.detail.as_str(), account.avatar.as_deref()), ("Someone", Some("pic")));
    let request = seen.lock().unwrap()[0].clone();
    assert!(request.target.starts_with("/youtubei/v1/account/account_menu"));
    assert!(request.headers.contains("authorization: sapisidhash "));

    let (_, stale) = server(|_| json!({}));
    assert_eq!(stale.test(), Err(Error::Auth));

    // Signed out, nothing is sent.
    let out = open("http://127.0.0.1:1".into(), None);
    assert_eq!(out.test().unwrap().detail, "Not signed in");
    assert_eq!(out.history().err(), Some(Error::Auth));
    assert!(out.library().is_none());
    assert_eq!(open("http://127.0.0.1:1".into(), Some(r#"{"cookie":"SAPISID=fake"}"#)).test(), Err(Error::Unreachable));
}

#[test]
fn library_follows_pages() {
    let (seen, yt) = server(|r| {
        if r.json()["continuation"] == "n1" {
            return json!({"continuationContents": {"gridContinuation": {"items": [card("VLPL2", "MUSIC_PAGE_TYPE_PLAYLIST", json!({"menuRenderer": {"items": [
                {"toggleMenuServiceItemRenderer": {"defaultIcon": {"iconType": "LIBRARY_SAVED"}}}]}}))]}}});
        }
        match r.json()["browseId"].as_str().unwrap() {
            "FEmusic_library_corpus_artists" => json!({"contents": {"musicShelfRenderer": {"contents": [
                {"musicResponsiveListItemRenderer": {"navigationEndpoint": link("MPLAUC1", "MUSIC_PAGE_TYPE_LIBRARY_ARTIST"),
                    "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Band"}]}}}]}}]}}}),
            _ => json!({"header": {"continuationCommand": {"token": "not this one"}}, "contents": {"gridRenderer": {
                "items": [
                    {"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "New playlist"}]}, "navigationEndpoint": {"createPlaylistEndpoint": {}}}},
                    card("VLPL1", "MUSIC_PAGE_TYPE_PLAYLIST", json!({"menuRenderer": {"items": [{"menuNavigationItemRenderer": {"icon": {"iconType": "EDIT"}}}]}})),
                ],
                "continuations": [{"nextContinuationData": {"continuation": "n1"}}],
            }}}),
        }
    });
    let lists = yt.library().unwrap().saved(ItemKind::Playlist).unwrap();
    let flags: Vec<_> = lists.iter().map(|i| (i.id.as_str(), i.editable, i.mine, i.savable)).collect();
    assert_eq!(flags, [("PL1", true, true, false), ("PL2", false, false, true)]);
    assert_eq!(bodies(&seen, "browse"), [json!({"browseId": "FEmusic_liked_playlists"}), json!({"continuation": "n1"})]);
    assert_eq!(yt.library().unwrap().saved(ItemKind::Artist).unwrap()[0].id, "UC1");
}

#[test]
fn history_groups() {
    let (_, yt) = server(|_| json!({"contents": [{"musicShelfRenderer": {"title": {"runs": [{"text": "Today"}]}, "contents": [row("v", "e")]}}]}));
    let history = yt.history().unwrap();
    assert_eq!((history[0].title.as_str(), history[0].items[0].id.as_str()), ("Today", "v"));
}

#[test]
fn favorites() {
    let (seen, yt) = server(|r| {
        if r.target.contains("browse") {
            json!({"microformat": {"microformatDataRenderer": {"urlCanonical": "https://music.youtube.com/playlist?list=OLAK5uy_x"}}})
        } else {
            json!({})
        }
    });
    let f = yt.favorites().unwrap();
    f.set(ItemKind::Song, "v", true).unwrap();
    f.set(ItemKind::Playlist, "VLPL1", false).unwrap();
    f.set(ItemKind::Album, "MPREb_1", true).unwrap();
    f.set(ItemKind::Artist, "MPLAUC1", true).unwrap();
    f.set(ItemKind::Artist, "UC1", false).unwrap();
    assert_eq!(bodies(&seen, "like/like"), [json!({"target": {"videoId": "v"}}), json!({"target": {"playlistId": "OLAK5uy_x"}})]);
    assert_eq!(bodies(&seen, "like/removelike"), [json!({"target": {"playlistId": "PL1"}})]);
    let channel = json!({"channelIds": ["UC1"], "params": "EgIIAhgA"});
    assert_eq!(bodies(&seen, "subscription/subscribe"), std::slice::from_ref(&channel));
    assert_eq!(bodies(&seen, "subscription/unsubscribe"), [channel]);
}

#[test]
fn create_rename_delete() {
    let (seen, yt) = server(|r| if r.target.contains("create") { json!({"playlistId": "PLnew"}) } else { ok() });
    let p = yt.playlists().unwrap();
    assert_eq!(p.create("Mix", "", &["a".into(), "b".into(), "a".into()]).unwrap(), "PLnew");
    p.rename("VLPL1", "New").unwrap();
    p.delete("VLPL1").unwrap();
    assert_eq!(bodies(&seen, "playlist/create"), [json!({"title": "Mix", "privacyStatus": "PRIVATE", "videoIds": ["a", "b"]})]);
    assert_eq!(bodies(&seen, "edit_playlist"), [json!({"playlistId": "PL1", "actions": [{"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": "New"}]})]);
    assert_eq!(bodies(&seen, "playlist/delete"), [json!({"playlistId": "PL1"})]);

    let (_, refused) = server(|_| json!({"status": "STATUS_FAILED"}));
    assert!(matches!(refused.playlists().unwrap().rename("PL1", "x"), Err(Error::Server(_))));
}

#[test]
fn add_to_top_and_remove() {
    let (seen, yt) = server(playlist);
    let p = yt.playlists().unwrap();
    // The server's playlist after adding b and c: a was there before.
    p.add("PL1", &["b".into(), "c".into()], true).unwrap();
    p.remove("PL1", &["b".into(), "c".into()]).unwrap();
    p.remove("PL1", &["zzz".into()]).unwrap();
    p.reorder("PL1", &[("c".into(), Some("a".into())), ("a".into(), None)]).unwrap();
    assert!(p.reorder("PL1", &[("zzz".into(), None)]).is_err());
    let edits: Vec<_> = bodies(&seen, "edit_playlist").into_iter().map(|b| b["actions"].clone()).collect();
    let moved = |e: &str| json!({"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": e, "movedSetVideoIdSuccessor": "A"});
    let added = |v: &str| json!({"action": "ACTION_ADD_VIDEO", "addedVideoId": v, "dedupeOption": "DEDUPE_OPTION_SKIP"});
    let removed = |e: &str, v: &str| json!({"action": "ACTION_REMOVE_VIDEO", "setVideoId": e, "removedVideoId": v});
    assert_eq!(edits, [
        json!([added("b"), added("c")]),
        json!([moved("B"), moved("C")]),
        json!([removed("B", "b"), removed("C", "c")]),
        json!([moved("C"), {"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": "A"}]),
    ]);
    assert_eq!(bodies(&seen, "browse?")[0], json!({"browseId": "VLPL1"}));

    // Adding to an empty playlist has nothing to move ahead of.
    let (seen, yt) = server(playlist);
    yt.playlists().unwrap().add("PL1", &["a".into(), "b".into(), "c".into()], true).unwrap();
    assert_eq!(bodies(&seen, "edit_playlist").len(), 1);

    let (_, broken) = server(|_| json!({}));
    assert!(broken.playlists().unwrap().remove("PL1", &["a".into()]).is_err());
}

#[test]
fn thumbnail_upload() {
    let (seen, yt) = server(|r| if r.target.contains("upload_id") { json!({"encryptedBlobId": "blob"}) } else { ok() });
    let images = yt.images().unwrap();
    assert_eq!(images.set_image(ItemKind::Album, "x", b"img", "image/png"), Err(Error::Unsupported));
    images.set_image(ItemKind::Playlist, "VLPL1", b"img", "image/png").unwrap();
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests[0].target, "/playlist_image_upload/playlist_custom_thumbnail");
    assert!(requests[0].headers.contains("x-goog-upload-command: start") && requests[0].headers.contains("x-goog-upload-header-content-length: 3"));
    assert!(requests[1].target.ends_with("?upload_id=up+1&upload_protocol=resumable") || requests[1].target.ends_with("?upload_id=up%201&upload_protocol=resumable"));
    assert_eq!(requests[1].body, b"img");
    assert!(requests[1].headers.contains("authorization: sapisidhash "));
    assert_eq!(requests[2].json(), json!({"playlistId": "PL1", "actions": [{"action": "ACTION_SET_CUSTOM_THUMBNAIL", "addedCustomThumbnail": {"playlistScottyEncryptedBlobId": "blob"}}]}));
}

#[test]
fn a_finished_play_enters_the_history() {
    let (seen, yt) = server(|r| match r.target.split('?').next().unwrap() {
        "/iframe_api" => json!(r"var s = 'https:\/\/www.youtube.com\/s\/player\/1a2b3c4d\/x';"),
        "/s/player/1a2b3c4d/player_ias.vflset/en_US/base.js" => json!("a={signatureTimestamp:20100,b:1}"),
        "/youtubei/v1/player" => json!({"playbackTracking": {"videostatsPlaybackUrl": {"baseUrl": format!("http://{}/api/stats/playback?ei=x", r.headers.lines().find_map(|l| l.strip_prefix("host:")).unwrap().trim())}}}),
        _ => json!({}),
    });
    let reporter = yt.reporter().unwrap();
    reporter.report("v1", Play::Stop { pos: 1.0 }).unwrap();
    assert!(seen.lock().unwrap().is_empty());
    reporter.report("v1", Play::Finish { at: 0, pos: 30.0, len: 60.0 }).unwrap();
    reporter.report("v1", Play::Finish { at: 0, pos: 30.0, len: 60.0 }).unwrap();

    let player = &bodies(&seen, "/player?")[0];
    assert_eq!((&player["videoId"], &player["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"]), (&json!("v1"), &json!(20100)));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 6, "the signatureTimestamp is read once");
    let hit = &seen[3];
    assert!(hit.target.starts_with("/api/stats/playback?ei=x&ver=2&c=WEB_REMIX&cpn="), "{}", hit.target);
    assert!(hit.headers.contains("cookie: sapisid=fake") && hit.headers.contains("authorization: sapisidhash"));

    assert!(open("http://127.0.0.1:1".into(), None).reporter().is_none());
}

#[test]
fn a_foreign_tracking_url_gets_nothing() {
    let (seen, yt) = server(|r| match r.target.contains("/player?") {
        true => json!({"playbackTracking": {"videostatsPlaybackUrl": {"baseUrl": "https://example.com/api/stats/playback"}}}),
        false => json!(""),
    });
    assert!(yt.reporter().unwrap().report("v1", Play::Finish { at: 0, pos: 30.0, len: 60.0 }).is_err());
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn writes_are_spaced_and_library_subtitles_are_tidy() {
    let (seen, yt) = server(|r| match r.json()["browseId"].as_str() {
        Some(_) => json!({"gridRenderer": {"items": [
            {"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "LP"}]}, "navigationEndpoint": link("MPREb_1", "MUSIC_PAGE_TYPE_ALBUM"),
                "subtitle": {"runs": [{"text": "Album"}, {"text": " • "}, {"text": "Band", "navigationEndpoint": link("UC1", "MUSIC_PAGE_TYPE_ARTIST")}, {"text": " • "}, {"text": "2020"}]}}},
        ]}}),
        None => ok(),
    });
    let albums = yt.library().unwrap().saved(ItemKind::Album).unwrap();
    assert_eq!(albums[0].subtitle.as_deref(), Some("Band · 2020"));
    let start = std::time::Instant::now();
    for _ in 0..3 {
        yt.playlists().unwrap().rename("PL1", "x").unwrap();
    }
    assert!(start.elapsed() >= std::time::Duration::from_millis(400));
    assert_eq!(seen.lock().unwrap().len(), 4);
}
