use serafin_sources::{bandcamp::Bandcamp, *};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

// base64url ids of fixed URLs, as the Kotlin daemon wrote them.
const NEW_LP: &str = "aHR0cHM6Ly9iYW5kLmV4YW1wbGUvYWxidW0vbmV3LWxw"; // https://band.example/album/new-lp

fn id(url: &str) -> String {
    const B: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bits: String = url.bytes().map(|b| format!("{b:08b}")).collect();
    bits.as_bytes()
        .chunks(6)
        .map(|c| B[c.iter().enumerate().fold(0, |n, (i, &b)| n | ((b - b'0') as usize) << (5 - i))] as char)
        .collect()
}

fn tralbum(json: &str) -> String {
    format!(r#"<div data-tralbum="{}"></div>"#, json.replace('"', "&quot;"))
}

fn reply(path: &str, base: &str) -> Option<String> {
    let stream = r#""file":{"mp3-128":"https://t4.bcbits.com/stream/x"}"#;
    Some(match path {
        "/api/bcsearch_public_api/1/autocomplete_elastic" => format!(
            r#"{{"auto":{{"results":[
            {{"type":"t","name":"Song","band_name":"Band","album_name":"LP","art_id":5,"item_url_root":"{base}","item_url_path":"{base}/track/song"}},
            {{"type":"a","name":"LP","band_name":"Band","art_id":6,"item_url_root":"{base}","item_url_path":"{base}/album/lp"}},
            {{"type":"b","name":"Band","genre_name":"Rock","art_id":7,"item_url_root":"{base}"}}]}}}}"#
        ),
        "/api/discover/3/get_web" => r#"{"items":[{"type":"a","primary_text":"New LP","secondary_text":"Band","art_id":9,"url_hints":{"subdomain":"band","custom_domain":"band.example","slug":"new-lp"}}]}"#.into(),
        "/album/lp" => tralbum(&format!(
            r#"{{"artist":"Band","art_id":6,"current":{{"title":"LP","about":"hi"}},"is_preorder":false,"trackinfo":[
            {{"title":"Song","title_link":"/track/song","duration":61.5,"unreleased_track":false,{stream}}},
            {{"title":"Locked","title_link":"/track/locked","duration":10,"file":null}}]}}"#
        )),
        "/track/song" => tralbum(&format!(r#"{{"is_preorder":false,"trackinfo":[{{"title":"Song","duration":61.5,{stream}}}]}}"#)),
        "/track/locked" => tralbum(r#"{"is_preorder":false,"trackinfo":[{"title":"Locked","file":null}]}"#),
        "/track/pre" => tralbum(&format!(r#"{{"is_preorder":true,"trackinfo":[{{"title":"Pre",{stream}}}]}}"#)),
        "/music" => r#"<meta property="og:title" content="Band &amp; Co"><ol><li data-item-id="album-1" class="x"><a href="/album/lp"><div class="art"><img src="https://f4.bcbits.com/img/a6_2.jpg"></div>
            <p class="title">
              LP
            </p></a></li><li data-item-id="track-2"><a href="/track/song"><img class="lazy" src="/img/0.gif" data-original="https://f4.bcbits.com/img/a5_2.jpg"><p class="title">Song<br></p></a></li></ol>"#
            .into(),
        _ => return None,
    })
}

/// A one-thread fake Bandcamp; unknown paths are 404.
fn server() -> (String, Bandcamp) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = base.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let path = first.split([' ', '?']).nth(1).unwrap_or_default().to_string();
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
            reader.read_exact(&mut vec![0; length]).unwrap();
            let (status, out) = reply(&path, &url).map_or((404, String::new()), |b| (200, b));
            let _ = write!(reader.get_mut(), "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    let source = open(&base);
    (base, source)
}

fn open(url: &str) -> Bandcamp {
    Bandcamp::new(Config { id: "bandcamp".into(), url: Some(url.into()), ..Default::default() }, ureq::agent())
}

#[test]
fn search_maps_all_three_types() {
    let (base, s) = server();
    assert!(s.test().is_ok());
    let found = s.search("x", ItemKind::Song, 0).unwrap();
    assert_eq!(found.iter().map(|i| i.kind).collect::<Vec<_>>(), [ItemKind::Song, ItemKind::Album, ItemKind::Artist]);
    let song = &found[0];
    assert_eq!((song.id.clone(), song.title.as_str(), song.subtitle.as_deref()), (id(&format!("{base}/track/song")), "Song", Some("Band")));
    assert_eq!(song.thumbnail.as_deref(), Some("https://f4.bcbits.com/img/a5_10.jpg"));
    assert_eq!((song.artist_id.clone(), song.album.as_deref()), (Some(id(&base)), Some("LP")));
    let artist = &found[2];
    assert_eq!((artist.id.clone(), artist.subtitle.as_deref(), &artist.artist_id), (id(&base), Some("Rock"), &None));
    assert!(s.search("x", ItemKind::Video, 0).unwrap().is_empty());
    assert!(s.search("x", ItemKind::Song, 1).unwrap().is_empty());
}

#[test]
fn home_is_discover_shelves() {
    let home = server().1.home().unwrap();
    assert_eq!(home.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Popular", "New releases"]);
    assert_eq!(home[0].shelf.as_deref(), Some("discover"));
    assert_eq!(home[0].items.len(), 1);
    assert_eq!(home[0].items[0].id, NEW_LP);
}

#[test]
fn album_lists_streamable_track_ids() {
    let (base, s) = server();
    let p = s.page(ItemKind::Album, &id(&format!("{base}/album/lp"))).unwrap();
    assert_eq!(p.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Song", "Locked"]);
    assert_eq!(p.tracks[0].id, id(&format!("{base}/track/song")));
    assert_eq!(p.tracks[0].duration_sec, Some(61));
    assert_eq!(p.tracks[0].source, "bandcamp");
    assert_eq!(p.description.as_deref(), Some("hi"));
}

#[test]
fn artist_page_lists_releases() {
    let (base, s) = server();
    let p = s.page(ItemKind::Artist, &id(&base)).unwrap();
    assert_eq!(p.item.title, "Band & Co");
    let items = &p.sections[0].items;
    assert_eq!(items.iter().map(|i| i.kind).collect::<Vec<_>>(), [ItemKind::Album, ItemKind::Song]);
    assert_eq!((items[0].title.as_str(), items[0].id.clone()), ("LP", id(&format!("{base}/album/lp"))));
    assert_eq!(p.item.thumbnail.as_deref(), Some("https://f4.bcbits.com/img/a6_10.jpg"));
    assert_eq!(items[1].thumbnail.as_deref(), Some("https://f4.bcbits.com/img/a5_10.jpg"));

    let rels = s.releases(&id(&base)).unwrap();
    assert_eq!(
        rels.iter().map(|r| (r.item.title.as_str(), r.item.release_kind.as_deref())).collect::<Vec<_>>(),
        [("LP", Some("Album")), ("Song", Some("Single"))]
    );
    let single = s.page(ItemKind::Album, &rels[1].item.id).unwrap();
    assert_eq!(single.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Song"]);
}

#[test]
fn stream_is_progressive_mp3_and_errors_are_clear() {
    let (base, s) = server();
    let stream = |path: &str| s.stream(&id(&format!("{base}{path}")));
    let Playback::Http(st) = stream("/track/song").unwrap() else { panic!("not a plain stream") };
    assert_eq!((st.url.as_str(), st.mime.as_str()), ("https://t4.bcbits.com/stream/x", "audio/mpeg"));
    assert!(st.headers.is_empty() && st.range_chunk.is_none());
    assert!(stream("/track/locked").unwrap_err().to_string().contains("not streamable"));
    assert!(stream("/track/pre").is_err());
    // No URL in any message.
    assert_eq!(stream("/track/gone").unwrap_err(), Error::Server("Bandcamp HTTP 404".into()));
    assert_eq!(s.stream("!!").unwrap_err(), Error::Server("Bad Bandcamp id".into()));
    assert_eq!(open("http://127.0.0.1:1").test(), Err(Error::Unreachable));
}
