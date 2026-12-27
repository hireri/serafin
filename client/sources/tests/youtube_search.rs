use serafin_sources::{youtube::*, *};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Request path and body.
type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// A one-thread HTTP server that records each request and answers with `reply(body)`.
fn open(reply: impl Fn(&Value) -> Value + Send + 'static) -> (Seen, YouTube) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Default::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let target = first.split(' ').nth(1).unwrap_or_default().to_string();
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
            let out = reply(&body).to_string();
            log.lock().unwrap().push((target, body));
            let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let config = Config { id: "yt".into(), ..Default::default() };
    let yt = YouTube::new(config, ureq::agent(), Box::new(|_| Err(Error::Unsupported)), Options { api, ..Default::default() });
    (seen, yt)
}

fn page_type(id: &str, page: &str) -> Value {
    json!({"browseEndpoint": {"browseId": id,
        "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": format!("MUSIC_PAGE_TYPE_{page}")}}}})
}

fn linked(text: &str, id: &str, page: &str) -> Value {
    json!({"text": text, "navigationEndpoint": page_type(id, page)})
}

fn dot() -> Value {
    json!({"text": " • "})
}

fn row(title: &str, subtitle: Vec<Value>, extra: Value) -> Value {
    let column = |runs: Value| json!({"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": runs}}});
    let mut r = extra;
    r["flexColumns"] = json!([column(json!([{"text": title}])), column(json!(subtitle))]);
    json!({"musicResponsiveListItemRenderer": r})
}

fn song(id: &str, subtitle: Vec<Value>) -> Value {
    row(id, subtitle, json!({"playlistItemData": {"videoId": id}}))
}

fn results(sections: Value) -> Value {
    json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": sections}}}}]}}})
}

#[test]
fn filtered_pages() {
    let (seen, yt) = open(|body| match body["continuation"].as_str() {
        None => results(json!([{"musicShelfRenderer": {
            "contents": [song("v1", vec![linked("Band", "UC1", "ARTIST"), dot(), json!({"text": "3:07"})]), song("v1", vec![])],
            "continuations": [{"nextContinuationData": {"continuation": "next"}}],
        }}])),
        Some(_) => json!({"continuationContents": {"musicShelfContinuation": {"contents": [song("v2", vec![])]}}}),
    });
    let ids = |page| yt.search("q", ItemKind::Song, page).unwrap().into_iter().map(|i| i.id).collect::<Vec<_>>();
    assert!(ids(1).is_empty(), "no token before the first page");
    assert_eq!(ids(0), ["v1"]);
    assert_eq!(ids(1), ["v2"]);
    assert!(ids(2).is_empty());

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].0.starts_with("/search?"));
    assert_eq!((&seen[0].1["query"], &seen[0].1["params"]), (&json!("q"), &json!("EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D")));
    assert_eq!(seen[1].1["continuation"], "next");
}

#[test]
fn albums_and_playlists() {
    let (_, yt) = open(|_| {
        results(json!([{"musicShelfRenderer": {"contents": [
            row("LP", vec![json!({"text": "Album"}), dot(), linked("Band", "UC1", "ARTIST"), dot(), json!({"text": "2024"})],
                json!({"navigationEndpoint": page_type("MPREb_1", "ALBUM")})),
            row("Mix", vec![json!({"text": "Someone"}), dot(), json!({"text": "50 songs"})],
                json!({"navigationEndpoint": page_type("VLPL1", "PLAYLIST")})),
        ]}}]))
    });
    let items = yt.search("q", ItemKind::Album, 0).unwrap();
    let (album, list) = (&items[0], &items[1]);
    assert_eq!((album.id.as_str(), album.subtitle.as_deref(), album.savable), ("MPREb_1", Some("Band · 2024"), true));
    assert_eq!((list.id.as_str(), list.subtitle.as_deref()), ("PL1", Some("Someone")));
}

#[test]
fn summary_sections() {
    let (_, yt) = open(|_| {
        results(json!([
            {"itemSectionRenderer": {"contents": [row("LP", vec![], json!({"navigationEndpoint": page_type("MPREb_1", "ALBUM")}))]}},
            {"musicCardShelfRenderer": {
                "title": {"runs": [{"text": "Band"}]},
                "subtitle": {"runs": [{"text": "Artist"}]},
                "onTap": page_type("UC1", "ARTIST"),
                "thumbnail": {"thumbnails": [{"url": "face", "width": 60}]},
                "contents": [song("v1", vec![])],
            }},
            {"musicShelfRenderer": {"title": {"runs": [{"text": "Songs"}]}, "contents": [song("v2", vec![])]}},
        ]))
    });
    let summary = yt.summary("band").unwrap();
    assert_eq!(summary.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Top result", "Songs", "Albums"]);
    let top = &summary[0].items;
    assert_eq!((top[0].kind, top[0].id.as_str(), top[0].thumbnail.as_deref()), (ItemKind::Artist, "UC1", Some("face")));
    assert_eq!((top[1].id.as_str(), top[1].subtitle.as_deref(), top[1].artist_id.as_deref()), ("v1", Some("Band"), Some("UC1")));
}

#[test]
fn suggestions() {
    let (seen, yt) = open(|_| {
        json!({"contents": [
            {"searchSuggestionsSectionRenderer": {"contents": [{"searchSuggestionRenderer": {"suggestion": {"runs": [{"text": "ba"}, {"text": "nd"}]}}}]}},
            {"searchSuggestionsSectionRenderer": {"contents": [song("v1", vec![])]}},
        ]})
    });
    let s = yt.suggestions("ba").unwrap();
    assert_eq!(s.queries, ["band"]);
    assert_eq!(s.items[0].id, "v1");
    let seen = seen.lock().unwrap();
    assert!(seen[0].0.starts_with("/music/get_search_suggestions?"));
    assert_eq!(seen[0].1["input"], "ba");
}

#[test]
fn videos_add_youtube_coms_own() {
    let video = |id: &str, length: Option<&str>| json!({"videoRenderer": {"videoId": id, "title": {"runs": [{"text": id}]},
        "ownerText": {"runs": [{"text": "Channel"}]}, "lengthText": length.map(|l| json!({"simpleText": l}))}});
    let (seen, yt) = open(move |body| match body["context"]["client"]["clientName"].as_str() {
        Some("WEB") => json!({"contents": {"twoColumnSearchResultsRenderer": {"primaryContents": {"sectionListRenderer": {"contents": [
            {"itemSectionRenderer": {"contents": [video("v1", Some("3:07")), video("web", Some("1:02:03")), video("live", None)]}}]}}}}}),
        _ => results(json!([{"musicShelfRenderer": {"contents": [song("v1", vec![])]}}])),
    });
    let items = yt.search("q", ItemKind::Video, 0).unwrap();
    assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["v1", "web"]);
    let web = &items[1];
    assert_eq!((web.subtitle.as_deref(), web.duration_sec, web.video), (Some("Channel"), Some(3723), true));
    assert!(seen.lock().unwrap()[1].0.starts_with("/youtubei/v1/search?"));

    // Its failure is not the search's.
    let (_, yt) = open(|body| match body["context"]["client"]["clientName"].as_str() {
        Some("WEB") => json!("junk"),
        _ => results(json!([{"musicShelfRenderer": {"contents": [song("v1", vec![])]}}])),
    });
    assert_eq!(yt.search("q", ItemKind::Video, 0).unwrap().len(), 1);
}

#[test]
fn podcasts_and_top() {
    let (_, yt) = open(|body| match body["params"].as_str() {
        Some(_) => results(json!([{"musicShelfRenderer": {"contents": [
            row("Show", vec![json!({"text": "Podcast"}), dot(), json!({"text": "Host"})], json!({"navigationEndpoint": page_type("MPSP1", "PODCAST_SHOW_DETAIL_PAGE")})),
        ]}}])),
        None => results(json!([{"musicCardShelfRenderer": {"title": {"runs": [{"text": "Band"}]}, "onTap": page_type("UC1", "ARTIST")}}])),
    });
    let shows = yt.search("q", ItemKind::Podcast, 0).unwrap();
    assert_eq!((shows[0].kind, shows[0].subtitle.as_deref(), shows[0].savable), (ItemKind::Playlist, Some("Podcast · Host"), false));
    assert_eq!(yt.search("q", ItemKind::Top, 0).unwrap()[0].id, "UC1");
    assert!(yt.search("q", ItemKind::Top, 1).unwrap().is_empty());
}

#[test]
fn one_song_and_its_lyrics() {
    let (seen, yt) = open(|body| match (body["videoIds"][0].as_str(), body["videoId"].as_str(), body["browseId"].as_str()) {
        (Some(id), ..) => json!({"queueDatas": [{"content": {"playlistPanelVideoRenderer": {
            "videoId": id, "title": {"runs": [{"text": "Song"}]},
            "longBylineText": {"runs": [linked("Band", "UC1", "ARTIST"), dot(), linked("LP", "MPREb_1", "ALBUM")]},
            "lengthText": {"runs": [{"text": "3:07"}]},
            "navigationEndpoint": {"watchEndpoint": {"videoId": id}},
        }}}]}),
        (_, Some(_), _) => json!({"contents": {"watchNextTabbedResultsRenderer": {"tabs": [{}, {"tabRenderer": {"endpoint": page_type("MPLYt_1", "TRACK_LYRICS")}}]}}}),
        (.., Some("MPLYt_1")) => json!({"contents": {"sectionListRenderer": {"contents": [{"musicDescriptionShelfRenderer": {"description": {"runs": [{"text": "la\nla"}]}}}]}}}),
        _ => json!({}),
    });
    let t = yt.song("v1").unwrap();
    assert_eq!((t.id.as_str(), t.artists.join(""), t.album.as_deref(), t.album_id.as_deref(), t.duration_sec), ("v1", "Band".to_string(), Some("LP"), Some("MPREb_1"), Some(187)));
    // One only youtube.com has.
    let (_, web) = open(|body| match body["videoId"].as_str() {
        Some(_) => json!({"videoDetails": {"title": "Zoo", "author": "jawed", "channelId": "UC2", "lengthSeconds": "19"}}),
        None => json!({}),
    });
    let t = web.song("w1").unwrap();
    assert_eq!((t.id.as_str(), t.title.as_str(), t.artists.join(""), t.duration_sec, t.video), ("w1", "Zoo", "jawed".to_string(), Some(19), true));
    assert_eq!(yt.lyrics_for("v1").as_deref(), Some("la\nla"));
    assert!(seen.lock().unwrap()[0].0.starts_with("/music/get_queue?"));
}
