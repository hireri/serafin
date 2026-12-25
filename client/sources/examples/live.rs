//! Read-only check of each source against the real service, with the accounts saved by the app. Never likes, edits or
//! reports plays, and prints counts and errors only.
//!
//! cargo run -p serafin-sources --example live -- <credentials.json> <path/to/serafin-login>

use serafin_sources::{bandcamp::Bandcamp, jellyfin::Jellyfin, soundcloud::SoundCloud, spotify, youtube, *};
use serde_json::Value;
use std::io::Read;

fn show<T>(what: &str, r: Result<T>, count: impl Fn(&T) -> String) -> Option<T> {
    match &r {
        Ok(v) => println!("  ok    {what:<18} {}", count(v)),
        Err(e) => println!("  FAIL  {what:<18} {e}"),
    }
    r.ok()
}

fn play(source: &dyn Source, http: &ureq::Agent, id: &str) {
    let fetch = |s: &HttpStream| {
        let mut request = http.get(&s.url).set("Range", "bytes=0-1023");
        for (k, v) in &s.headers {
            request = request.set(k, v);
        }
        let mut head = vec![];
        let response = request.call().map_err(|e| Error::Server(format!("fetch failed ({:?})", e.kind())))?;
        response.into_reader().take(1024).read_to_end(&mut head).map_err(|_| Error::Unreachable)?;
        Ok(head)
    };
    match source.stream(id) {
        Ok(Playback::Http(s)) => drop(show("stream http", fetch(&s), |b| format!("{} bytes, {}", b.len(), s.mime))),
        Ok(Playback::Hls(s)) => drop(show("stream hls", fetch(&s), |b| format!("playlist {}", b.starts_with(b"#EXTM3U")))),
        Ok(Playback::Spotify { .. }) => println!("  ok    stream             librespot (not fetched here)"),
        Err(Error::Unsupported) => println!("  --    stream             resolved by InnerTubeX, not checked here"),
        Err(e) => println!("  FAIL  stream             {e}"),
    }
}

fn check(name: &str, source: &dyn Source, http: &ureq::Agent) {
    println!("{name}");
    println!("  {}  ping", if source.ping() { "ok  " } else { "FAIL" });
    show("test", source.test(), |a| format!("avatar {}, premium {:?}", a.avatar.is_some(), a.premium));
    let mut song = None;
    for kind in [ItemKind::Song, ItemKind::Album, ItemKind::Artist, ItemKind::Playlist] {
        let found = show(&format!("search {kind:?}"), source.search("love", kind, 0), |v| v.len().to_string());
        let Some(first) = found.and_then(|v| v.into_iter().next()) else { continue };
        if kind == ItemKind::Song {
            song = Some(first);
        } else {
            show(&format!("page {kind:?}"), source.page(kind, &first.id), |p| format!("{} tracks, {} sections", p.tracks.len(), p.sections.len()));
        }
    }
    show("home", source.home(), |v| v.iter().map(|s| s.items.len().to_string()).collect::<Vec<_>>().join("+"));
    match source.library() {
        None => println!("  --    library            signed out"),
        Some(library) => {
            for kind in [ItemKind::Song, ItemKind::Album, ItemKind::Artist, ItemKind::Playlist] {
                let items = show(&format!("library {kind:?}"), library.saved(kind), |v| v.len().to_string());
                if song.is_none() && kind == ItemKind::Song {
                    song = items.and_then(|v| v.into_iter().next());
                }
            }
        }
    }
    let Some(song) = song else { return };
    play(source, http, &song.id);
    if let Some(radio) = source.radio() {
        show("radio", radio.seeded(ItemKind::Song, &song.id), |r| r.as_ref().map_or("none".into(), |t| t.len().to_string()));
    }
    if let Some(lyrics) = source.lyrics() {
        println!("  --    lyrics             {}", if lyrics.lyrics(&song.id, song.thumbnail.as_deref()).is_some() { "found" } else { "none" });
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (file, helper) = (args.next().expect("credentials.json"), args.next().expect("serafin-login path"));
    let creds: Value = serde_json::from_slice(&std::fs::read(file).expect("read credentials")).expect("parse credentials");
    let http = ureq::agent();
    let config = |kind: &str| {
        let saved = creds["sources"].as_array().and_then(|a| a.iter().find(|s| s["type"] == kind)).cloned().unwrap_or_default();
        let mut c: Config = serde_json::from_value(saved).unwrap_or_default();
        if c.id.is_empty() {
            c.id = kind.into();
        }
        c
    };

    let saved = &creds["youtube"];
    if saved.is_object() {
        let resolve: youtube::Resolve = Box::new(|_| Err(Error::Unsupported));
        let secret = Some(saved.to_string());
        let yt = youtube::YouTube::new(Config { secret, ..config("yt") }, http.clone(), resolve, Default::default());
        check("youtube", &yt, &http);
        let ids = |page| yt.search("love", ItemKind::Song, page).map(|v| v.into_iter().map(|i| i.id).collect::<Vec<_>>());
        show("search page 2", ids(0).and_then(|a| Ok((a, ids(1)?))), |(a, b)| format!("{} new of {}", b.iter().filter(|i| !a.contains(i)).count(), b.len()));
        show("suggestions", yt.suggestions("lov"), |s| format!("{} queries, {} items", s.queries.len(), s.items.len()));
        show("summary", yt.summary("love"), |v| v.iter().map(|s| s.items.len().to_string()).collect::<Vec<_>>().join("+"));
        show("explore", yt.explore(), |v| v.iter().map(|s| s.items.len().to_string()).collect::<Vec<_>>().join("+"));
        show("history", yt.history(), |v| format!("{} days, {} songs", v.len(), v.iter().map(|s| s.items.len()).sum::<usize>()));
    }

    let login = &creds["spotify"]["login"];
    if login.is_object() {
        let login = login.to_string();
        let mint = spotify::helper_mint(helper.into(), login.clone());
        let source = spotify::Spotify::new(Config { secret: Some(login), ..config("spotify") }, http.clone(), mint, Default::default());
        check("spotify", &source, &http);
    }
    check("soundcloud", &SoundCloud::new(config("soundcloud"), http.clone()), &http);
    check("soundcloud signed out", &SoundCloud::new(Config { secret: None, ..config("soundcloud") }, http.clone()), &http);
    check("bandcamp", &Bandcamp::new(config("bandcamp"), http.clone()), &http);
    if config("jellyfin").url.is_some() {
        check("jellyfin", &Jellyfin::new(config("jellyfin"), http.clone()), &http);
    }
}
