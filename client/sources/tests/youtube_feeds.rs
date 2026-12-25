use serafin_sources::youtube::{Options, YouTube};
use serafin_sources::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<Value>>>;

/// Answers every POST with `reply(endpoint, body)`; `None` is an HTTP 500.
fn fake(reply: impl Fn(&str, &Value) -> Option<Value> + Send + 'static) -> (Seen, YouTube) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Default::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let endpoint = first.split([' ', '?']).nth(1).unwrap_or_default().trim_start_matches('/').to_string();
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() <= 2 {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let (status, out) = match reply(&endpoint, &body) {
                Some(v) => ("200 OK", v.to_string()),
                None => ("500 Oops", String::new()),
            };
            log.lock().unwrap().push(body);
            let _ = write!(reader.get_mut(), "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let config = Config { id: "yt".into(), ..Default::default() };
    let resolve = Box::new(|_: &str| Err(Error::Unsupported));
    (seen, YouTube::new(config, ureq::agent(), resolve, Options { api, ..Default::default() }))
}

fn page_type(id: &str, page: &str) -> Value {
    json!({"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}})
}

fn card(title: &str, endpoint: Value, subtitle: Value) -> Value {
    json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": title}]}, "subtitle": {"runs": subtitle}, "navigationEndpoint": endpoint}})
}

fn carousel(title: &str, more: &str, contents: Value) -> Value {
    json!({"musicCarouselShelfRenderer": {"header": {"musicCarouselShelfBasicHeaderRenderer": {
        "title": {"runs": [{"text": title}]},
        "moreContentButton": {"buttonRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": more}}}},
    }}, "contents": contents}})
}

fn browse(contents: Value, more: Option<&str>) -> Value {
    let mut list = json!({"contents": contents});
    if let Some(token) = more {
        list["continuations"] = json!([{"nextContinuationData": {"continuation": token}}]);
    }
    json!({"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": list}}}]}}})
}

fn song(id: &str) -> Value {
    json!({"playlistPanelVideoRenderer": {
        "videoId": id,
        "title": {"runs": [{"text": format!("Title {id}")}]},
        "longBylineText": {"runs": [{"text": "Band", "navigationEndpoint": page_type("UC1", "MUSIC_PAGE_TYPE_ARTIST")}, {"text": " • "}, {"text": "2024"}]},
        "lengthText": {"runs": [{"text": "3:07"}]},
        "thumbnail": {"thumbnails": [{"url": "https://i.ytimg.com/vi/x/sddefault.jpg?sqp=crop", "width": 400}]},
        "navigationEndpoint": {"watchEndpoint": {"videoId": id}},
    }})
}

fn queue(mut songs: Vec<Value>, automix: Option<&str>) -> Value {
    if let Some(playlist) = automix {
        songs.push(json!({"automixPreviewVideoRenderer": {"content": {"automixPlaylistVideoRenderer": {
            "navigationEndpoint": {"watchPlaylistEndpoint": {"playlistId": playlist, "params": "p"}}}}}}));
    }
    json!({"contents": {"a": {"playlistPanelRenderer": {"contents": songs}}}})
}

fn ids(tracks: &[Track]) -> Vec<&str> {
    tracks.iter().map(|t| t.id.as_str()).collect()
}

#[test]
fn home_shelves_and_continuations() {
    let (seen, yt) = fake(|_, body| match body["continuation"].as_str() {
        None => Some(browse(
            json!([
                carousel("Listen again", "", json!([
                    card("LP", page_type("MPREb_1", "MUSIC_PAGE_TYPE_ALBUM"), json!([{"text": "Album"}, {"text": " • "}, {"text": "Band", "navigationEndpoint": page_type("UC1", "MUSIC_PAGE_TYPE_ARTIST")}])),
                    card("PL", page_type("VLPL1", "MUSIC_PAGE_TYPE_PLAYLIST"), json!([{"text": "Me"}])),
                    card("Band", page_type("UC1", "MUSIC_PAGE_TYPE_ARTIST"), json!([{"text": "1M"}])),
                    card("Show", page_type("MPSP1", "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE"), json!([])),
                ])),
                carousel("Empty", "", json!([])),
            ]),
            Some("c1"),
        )),
        // Every continuation offers another, so the page cap is what stops.
        Some(_) => Some(json!({"continuationContents": {"sectionListContinuation": {
            "contents": [carousel("Trending", "", json!([card("S", json!({"watchEndpoint": {"videoId": "v1"}}), json!([{"text": "Band"}]))]))],
            "continuations": [{"nextContinuationData": {"continuation": "c2"}}],
        }}})),
    });
    let home = yt.home().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 4);
    assert_eq!(seen.lock().unwrap()[0]["browseId"], "FEmusic_home");
    assert_eq!(home.iter().map(|s| (s.title.as_str(), s.shelf.as_deref())).collect::<Vec<_>>(),
        [("Listen again", Some("continue")), ("Trending", Some("discover")), ("Trending", Some("discover")), ("Trending", Some("discover"))]);
    let got: Vec<_> = home[0].items.iter().map(|i| (i.id.as_str(), i.subtitle.as_deref(), i.savable)).collect();
    assert_eq!(got, [("MPREb_1", Some("Band"), true), ("PL1", Some("Me"), false), ("UC1", None, false), ("MPSP1", Some("Podcast"), false)]);
    assert_eq!(home[1].items[0].id, "v1");
}

#[test]
fn explore_survives_half_failing() {
    let (seen, yt) = fake(|_, body| match body["browseId"].as_str()? {
        "FEmusic_explore" => Some(browse(
            json!([carousel("Albums", "FEmusic_new_releases_albums", json!([card("New", page_type("MPREb_2", "MUSIC_PAGE_TYPE_ALBUM"), json!([{"text": "Single"}, {"text": " • "}, {"text": "2026"}]))]))]),
            None,
        )),
        _ => Some(browse(json!([{"gridRenderer": {"header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Top"}]}}},
            "items": [card("S", json!({"watchEndpoint": {"videoId": "v1"}}), json!([]))]}}]), None)),
    });
    let shelves = yt.explore().unwrap();
    assert_eq!(shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["New releases", "Top"]);
    assert_eq!(shelves[0].items[0].subtitle.as_deref(), Some("2026"));
    assert!(seen.lock().unwrap().iter().any(|b| b["browseId"] == "FEmusic_charts" && b["params"] == "ggMGCgQIgAQ%3D"));

    let (_, yt) = fake(|_, body| (body["browseId"] == "FEmusic_charts").then(|| browse(json!([carousel("Top", "", json!([card("S", json!({"watchEndpoint": {"videoId": "v1"}}), json!([]))]))]), None)));
    assert_eq!(yt.explore().unwrap().len(), 1);
    let (_, yt) = fake(|_, _| None);
    assert!(yt.explore().is_err());
}

#[test]
fn radio_seeds() {
    let (seen, yt) = fake(|endpoint, body| {
        if endpoint == "browse" {
            return Some(match body["browseId"].as_str()? {
                "MPREb_1" => json!({"microformat": {"microformatDataRenderer": {"urlCanonical": "https://music.youtube.com/playlist?list=OLAK1"}}}),
                "UC1" => json!({"header": {"musicImmersiveHeaderRenderer": {"startRadioButton": {"buttonRenderer": {"navigationEndpoint": {
                    "watchEndpoint": {"videoId": "a", "playlistId": "RDEM1", "other": 1}}}}}}}),
                _ => json!({}),
            });
        }
        Some(match body["playlistId"].as_str()? {
            "RDAMVMseed" => queue(vec![song("seed")], Some("RDAMmix")),
            _ => queue(vec![song("a"), song("b")], None),
        })
    });
    let radio = |kind, id| yt.radio().unwrap().seeded(kind, id).unwrap();
    let last = || seen.lock().unwrap().last().unwrap().clone();

    let tracks = radio(ItemKind::Song, "seed").unwrap();
    assert_eq!(ids(&tracks), ["a", "b"]);
    assert_eq!((last()["playlistId"].as_str(), last()["params"].as_str()), (Some("RDAMmix"), Some("p")));
    let t = &tracks[0];
    assert_eq!((t.artists.as_slice(), t.artist_id.as_deref(), t.duration_sec, t.video), (["Band".to_string()].as_slice(), Some("UC1"), Some(187), false));
    assert_eq!(t.thumbnail.as_deref(), Some("https://i.ytimg.com/vi/x/mqdefault.jpg"));

    radio(ItemKind::Playlist, "VLPL9").unwrap();
    assert_eq!((last()["playlistId"].as_str(), last()["params"].as_str()), (Some("RDAMPLPL9"), Some("wAEB8gECeAE%3D")));
    radio(ItemKind::Album, "MPREb_1").unwrap();
    assert_eq!(last()["playlistId"], "RDAMPLOLAK1");
    radio(ItemKind::Artist, "UC1").unwrap();
    assert_eq!((last()["playlistId"].as_str(), last()["videoId"].as_str(), last().get("other")), (Some("RDEM1"), Some("a"), None));
    assert!(radio(ItemKind::Artist, "UC2").is_none());
}
