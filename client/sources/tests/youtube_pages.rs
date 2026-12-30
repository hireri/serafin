use serafin_sources::{youtube::*, *};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<Value>>>;

/// A one-thread fake `youtubei`: records each request body and answers with `reply(body)`.
fn server(reply: impl Fn(&Value) -> Value + Send + 'static) -> (Seen, YouTube) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}/youtubei/v1", listener.local_addr().unwrap());
    let seen: Seen = Default::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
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
            log.lock().unwrap().push(body.clone());
            let out = reply(&body).to_string();
            let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let yt = YouTube::new(
        Config { id: "yt".into(), ..Default::default() },
        ureq::agent(),
        Box::new(|_| Err(Error::Unsupported)),
        Options { api, ..Default::default() },
    );
    (seen, yt)
}

fn runs(parts: &[&str]) -> Value {
    json!({ "runs": parts.iter().map(|t| json!({ "text": t })).collect::<Vec<_>>() })
}

fn browse(id: &str, page_type: &str) -> Value {
    json!({ "browseEndpoint": { "browseId": id, "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": page_type } } } })
}

fn link(text: &str, id: &str) -> Value {
    json!({ "text": text, "navigationEndpoint": browse(id, "MUSIC_PAGE_TYPE_ARTIST") })
}

fn thumb(url: &str) -> Value {
    json!({ "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": url, "width": 60 }] } } })
}

fn row(video: &str, second: Value) -> Value {
    let col = |text: Value| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": text } });
    json!({ "musicResponsiveListItemRenderer": {
        "playlistItemData": { "videoId": video },
        "flexColumns": [col(runs(&[video])), col(second), col(runs(&["1.2M plays"]))],
        "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": { "text": runs(&["3:07"]) } }],
    } })
}

fn more(token: &str) -> Value {
    json!({ "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": token } } } })
}

fn section_list(contents: Value) -> Value {
    json!({ "sectionListRenderer": { "contents": contents } })
}

fn two_column(header: Value, secondary: Value) -> Value {
    json!({ "contents": { "twoColumnBrowseResultsRenderer": {
        "tabs": [{ "tabRenderer": { "content": section_list(json!([header])) } }],
        "secondaryContents": section_list(secondary),
    } } })
}

fn shelf(rows: Value) -> Value {
    two_column(json!({}), json!([{ "musicPlaylistShelfRenderer": { "contents": rows } }]))
}

fn appended(items: Value) -> Value {
    json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": items } }] })
}

#[test]
fn album() {
    let (seen, yt) = server(|body| match (body["browseId"].as_str(), body["continuation"].as_str()) {
        (Some("MPREb_a"), _) => {
            let header = json!({ "musicResponsiveHeaderRenderer": {
                "title": runs(&["Record"]), "subtitle": runs(&["Album", " • ", "2020"]),
                "straplineTextOne": { "runs": [link("Some Label", "UClabel")] },
                "thumbnail": thumb("cover"),
            } });
            let other = json!({ "musicCarouselShelfRenderer": { "contents": [{ "musicTwoRowItemRenderer": {
                "title": runs(&["Deluxe"]), "subtitle": runs(&["Album", " • ", "2021"]),
                "navigationEndpoint": browse("MPREb_b", "MUSIC_PAGE_TYPE_ALBUM"),
            } }] } });
            let mut page = two_column(header, json!([{}, other]));
            page["microformat"] = json!({ "microformatDataRenderer": { "urlCanonical": "https://x/playlist?list=OLAK1" } });
            page
        }
        (Some("VLOLAK1"), _) => shelf(json!([row("v1", json!({ "runs": [link("Band", "UCband")] })), more("t1")])),
        (_, Some("t1")) => appended(json!([row("v2", runs(&["Band"]))])),
        _ => json!({}),
    });
    let page = yt.page(ItemKind::Album, "MPREb_a").unwrap();
    assert_eq!(page.item.subtitle.as_deref(), Some("Band · 2020"), "the performer replaces the label");
    assert!(page.item.savable);
    assert_eq!(page.tracks.len(), 2);
    assert_eq!(page.tracks[1].artists, ["Band"], "not the play count");
    assert_eq!(page.tracks[0].artist_id.as_deref(), Some("UCband"));
    assert_eq!((page.tracks[0].album.as_deref(), page.tracks[0].album_id.as_deref()), (Some("Record"), Some("MPREb_a")));
    assert_eq!((page.tracks[0].duration_sec, page.tracks[0].thumbnail.as_deref()), (Some(187), Some("cover")));
    assert_eq!((page.sections[0].title.as_str(), page.sections[0].items[0].subtitle.as_deref()), ("Other versions", Some("2021")));
    assert_eq!(seen.lock().unwrap().len(), 3);
}

fn playlist_reply(body: &Value) -> Value {
    if let Some(t) = body["continuation"].as_str() {
        // Every continuation points at a new one, forever.
        let n: usize = t.parse().unwrap();
        return appended(json!([row("more", runs(&["A"])), more(&(n + 1).to_string())]));
    }
    let header = json!({ "musicResponsiveHeaderRenderer": {
        "title": runs(&["Mine"]), "thumbnail": thumb("cover"),
        "straplineTextOne": { "runs": [link("Me", "UCme")] },
        "buttons": [{ "toggleButtonRenderer": { "defaultIcon": { "iconType": "BOOKMARK_BORDER" } } }],
    } });
    two_column(header, json!([{ "musicPlaylistShelfRenderer": { "contents": [row("v1", runs(&["A"])), more("0")] } }]))
}

#[test]
fn playlist_follows_continuations_to_the_cap() {
    let (seen, yt) = server(playlist_reply);
    let page = yt.page(ItemKind::Playlist, "PLx").unwrap();
    assert_eq!(seen.lock().unwrap()[0]["browseId"], "VLPLx");
    assert_eq!(seen.lock().unwrap().len(), 51);
    assert_eq!(page.tracks.len(), 51);
    assert_eq!((page.item.id.as_str(), page.item.title.as_str()), ("PLx", "Mine"));
    assert_eq!((page.item.author.as_deref(), page.item.artist_id.as_deref()), (Some("Me"), Some("UCme")));
    assert!(page.item.savable && !page.item.editable);

    seen.lock().unwrap().clear();
    assert_eq!(yt.page(ItemKind::Playlist, "VLRDx").unwrap().tracks.len(), 6, "mixes stop early");
}

#[test]
fn repeated_continuation_stops_and_junk_fails() {
    let (seen, yt) = server(|body| match body["browseId"].as_str() {
        Some("VLjunk") => json!({}),
        Some(_) => shelf(json!([row("v1", runs(&["A"])), more("same")])),
        None => appended(json!([more("same")])),
    });
    assert_eq!(yt.page(ItemKind::Playlist, "PL").unwrap().tracks.len(), 1);
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(matches!(yt.page(ItemKind::Playlist, "junk"), Err(Error::Server(_))));
    assert!(matches!(yt.page(ItemKind::Song, "v"), Err(Error::Unsupported)));
}

#[test]
fn artist() {
    let (seen, yt) = server(|body| {
        if body["context"]["client"]["clientName"] == "WEB" {
            return json!({ "metadata": { "channelMetadataRenderer": { "avatar": { "thumbnails": [{ "url": "face=s900" }] } } } });
        }
        let card = |title: &str, id: &str, kind: &str| json!({ "musicTwoRowItemRenderer": {
            "title": runs(&[title]), "subtitle": runs(&["Chart", " • ", "2019"]), "navigationEndpoint": browse(id, kind),
        } });
        let carousel = json!({ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": runs(&["Releases"]) } },
            "contents": [
                card("LP", "MPREb_1", "MUSIC_PAGE_TYPE_ALBUM"),
                card("Mix", "VLPL1", "MUSIC_PAGE_TYPE_PLAYLIST"),
                card("Show", "MPSPx", "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE"),
            ],
        } });
        let songs = json!({ "musicShelfRenderer": { "title": runs(&["Songs"]), "contents": [row("v1", json!({ "runs": [link("Band", "UCband")] }))] } });
        json!({
            "header": { "musicImmersiveHeaderRenderer": {
                "title": runs(&["Band"]), "thumbnail": thumb("wide=w2880-h1200-p"),
                "description": runs(&["About ", "them"]), "monthlyListenerCount": runs(&["1M monthly listeners"]),
                "subscriptionButton": { "subscribeButtonRenderer": { "channelId": "UCband", "subscribed": true, "longSubscriberCountText": runs(&["2M"]) } },
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": section_list(json!([songs, carousel])) } }] } },
        })
    });
    let page = yt.page(ItemKind::Artist, "UCband").unwrap();
    assert_eq!((page.item.thumbnail.as_deref(), page.item.banner.as_deref()), (Some("face=w1200-h1200-l90-rj"), Some("wide=w2880-h1200-p")));
    assert_eq!((page.item.subtitle.as_deref(), page.channel_id.as_deref(), page.subscribed), (Some("2M"), Some("UCband"), true));
    assert_eq!((page.description.as_deref(), page.monthly_listeners.as_deref()), (Some("About them"), Some("1M monthly listeners")));
    assert_eq!(page.sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Songs", "Releases"]);
    assert_eq!(page.sections[0].items[0].subtitle.as_deref(), Some("Band"));
    let cards: Vec<_> = page.sections[1].items.iter().map(|i| (i.kind, i.id.as_str(), i.subtitle.as_deref().unwrap())).collect();
    assert_eq!(cards, [
        (ItemKind::Album, "MPREb_1", "2019"),
        (ItemKind::Playlist, "PL1", "Chart"),
        (ItemKind::Playlist, "MPSPx", "Podcast · Chart"),
    ]);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn artist_expands_top_songs_shelf() {
    let (seen, yt) = server(|body| {
        if body["context"]["client"]["clientName"] == "WEB" {
            return json!({ "metadata": { "channelMetadataRenderer": { "avatar": { "thumbnails": [{ "url": "face=s900" }] } } } });
        }
        match body["browseId"].as_str() {
            Some("UCband") => {
                let songs = json!({ "musicShelfRenderer": {
                    "title": runs(&["Top songs"]),
                    "contents": [row("v1", json!({ "runs": [link("Band", "UCband")] }))],
                    "bottomEndpoint": { "browseEndpoint": { "browseId": "VLOLAK_top", "params": "p1" } },
                } });
                json!({
                    "header": { "musicImmersiveHeaderRenderer": { "title": runs(&["Band"]) } },
                    "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": section_list(json!([songs])) } }] } },
                })
            }
            Some("VLOLAK_top") if body["params"] == "p1" => shelf(json!([
                row("v1", json!({ "runs": [link("Band", "UCband")] })),
                row("v2", json!({ "runs": [link("Band", "UCband")] })),
                row("v3", runs(&["10K plays"])),
            ])),
            _ => json!({}),
        }
    });
    let page = yt.page(ItemKind::Artist, "UCband").unwrap();
    let ids: Vec<&str> = page.sections[0].items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["v1", "v2", "v3"]);
    assert_eq!(page.sections[0].items[2].subtitle.as_deref(), Some("Band"));
    assert!(seen.lock().unwrap().iter().any(|b| b["browseId"] == "VLOLAK_top" && b["params"] == "p1"));
}

#[test]
fn artist_expands_carousels_across_grid_continuations_and_releases() {
    let (seen, yt) = server(|body| {
        if body["context"]["client"]["clientName"] == "WEB" {
            return json!({ "metadata": { "channelMetadataRenderer": { "avatar": { "thumbnails": [{ "url": "face=s900" }] } } } });
        }
        let card = |title: &str, id: &str, year: &str| json!({ "musicTwoRowItemRenderer": {
            "title": runs(&[title]), "subtitle": runs(&["Album", " • ", year]),
            "navigationEndpoint": browse(id, "MUSIC_PAGE_TYPE_ALBUM"),
        } });
        let carousel = |title: &str, bid: &str, params: &str, items: Value| json!({ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": {
                "title": runs(&[title]),
                "moreContentButton": { "buttonRenderer": { "navigationEndpoint": { "browseEndpoint": { "browseId": bid, "params": params } } } },
            } },
            "contents": items,
        } });
        match (body["browseId"].as_str(), body["params"].as_str(), body["continuation"].as_str()) {
            (Some("UCband"), _, _) => {
                let songs = json!({ "musicShelfRenderer": {
                    "title": runs(&["Top songs"]),
                    "contents": [row("v1", json!({ "runs": [link("Band", "UCband")] }))],
                    "bottomEndpoint": { "browseEndpoint": { "browseId": "VLOLAK_top", "params": "ptop" } },
                } });
                json!({
                    "header": { "musicImmersiveHeaderRenderer": { "title": runs(&["Band"]) } },
                    "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": section_list(json!([
                        songs,
                        carousel("Albums", "MPADUCband", "palb", json!([card("A1", "MPREb_1", "2024")])),
                        carousel("Singles & EPs", "MPADUCband", "psng", json!([card("S1", "MPREb_s1", "2025")])),
                    ])) } }] } },
                })
            }
            (Some("MPADUCband"), Some("palb"), _) => json!({
                "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": section_list(json!([{
                    "gridRenderer": {
                        "items": [card("A1", "MPREb_1", "2024"), card("A2", "MPREb_2", "2022")],
                        "continuations": [{ "nextContinuationData": { "continuation": "grid_p2" } }],
                    }
                }])) } }] } },
            }),
            (_, _, Some("grid_p2")) => json!({
                "continuationContents": { "gridContinuation": {
                    "items": [card("A3", "MPREb_3", "2020")],
                } }
            }),
            (Some("MPADUCband"), Some("psng"), _) => json!({
                "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": section_list(json!([{
                    "gridRenderer": { "items": [card("S1", "MPREb_s1", "2025"), card("S2", "MPREb_s2", "2023")] }
                }])) } }] } },
            }),
            (Some("VLOLAK_top"), _, _) => shelf(json!([row("v1", json!({ "runs": [link("Band", "UCband")] })), row("v2", runs(&["Band"]))])),
            _ => json!({}),
        }
    });

    let page = yt.page(ItemKind::Artist, "UCband").unwrap();
    let albums = page.sections.iter().find(|s| s.title == "Albums").unwrap();
    let singles = page.sections.iter().find(|s| s.title == "Singles & EPs").unwrap();
    assert_eq!(albums.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["MPREb_1", "MPREb_2", "MPREb_3"]);
    assert!(albums.items.iter().all(|i| i.release_kind.as_deref() == Some("Album")));
    assert_eq!(singles.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["MPREb_s1", "MPREb_s2"]);
    assert!(singles.items.iter().all(|i| i.release_kind.as_deref() == Some("Single")));

    seen.lock().unwrap().clear();
    let rels = yt.releases("UCband").unwrap();
    assert_eq!(rels.iter().map(|p| p.item.id.as_str()).collect::<Vec<_>>(), ["MPREb_s1", "MPREb_1", "MPREb_s2", "MPREb_2", "MPREb_3"]);
    assert!(rels.iter().all(|p| p.tracks.is_empty()));
    let calls = seen.lock().unwrap();
    assert!(!calls.iter().any(|b| b["context"]["client"]["clientName"] == "WEB"), "releases skips avatar");
    assert!(!calls.iter().any(|b| b["browseId"] == "VLOLAK_top"), "releases skips top songs");
}

#[test]
fn podcast() {
    let (_, yt) = server(|body| {
        let ep = |title: &str, id: &str| json!({ "musicMultiRowListItemRenderer": {
            "title": runs(&[title]), "subtitle": runs(&["Today", " • ", "12:00"]), "thumbnail": thumb("t"),
            "onTap": { "watchEndpoint": { "videoId": id } },
        } });
        if body["continuation"] == "ep_p2" {
            return appended(json!([ep("Ep 2", "e2")]));
        }
        let header = json!({ "musicResponsiveHeaderRenderer": { "title": runs(&["Show"]), "straplineTextOne": runs(&["Host"]) } });
        two_column(header, json!([{ "musicShelfRenderer": { "contents": [ep("Ep 1", "e1"), more("ep_p2")] } }]))
    });
    let page = yt.page(ItemKind::Playlist, "MPSPshow").unwrap();
    assert_eq!((page.item.title.as_str(), page.item.author.as_deref()), ("Show", Some("Host")));
    assert_eq!(page.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["e1", "e2"]);
    let e = &page.tracks[0];
    assert_eq!((e.id.as_str(), e.duration_sec, e.album.as_deref(), e.artists.join("")), ("e1", Some(720), Some("Show"), "Host".to_string()));
}
