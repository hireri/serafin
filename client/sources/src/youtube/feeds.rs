//! Home, explore (new releases and charts) and radio.

use super::{pages, parse, YouTube};
use crate::*;
use serde_json::{json, Value};

/// The first page of Home is only a handful of shelves, so keep pulling continuations up to this many pages.
const HOME_PAGES: usize = 4;
const CHARTS_PARAMS: &str = "ggMGCgQIgAQ%3D";
const RADIO_PARAMS: &str = "wAEB8gECeAE%3D";

pub(super) fn home(yt: &YouTube) -> Result<Vec<Section>> {
    let mut reply = yt.browse("FEmusic_home", None)?;
    let mut out = vec![];
    for page in 1.. {
        let list = parse::find(&reply, "sectionListRenderer").or_else(|| parse::find(&reply, "sectionListContinuation"));
        let Some(list) = list else { break };
        out.extend(shelves(&list["contents"], &yt.config.id));
        // Each carousel may have its own continuation, so only the list's counts.
        let Some(token) = parse::continuation(&list["continuations"]).filter(|_| page < HOME_PAGES) else { break };
        let Ok(next) = yt.post("browse", json!({ "continuation": token }), true) else { break };
        reply = next;
    }
    for s in &mut out {
        s.shelf = shelf(&s.title).map(str::to_string);
    }
    Ok(out)
}

/// Maps a Home section title onto a typed shelf, so it can mix with other sources' shelves.
fn shelf(title: &str) -> Option<&'static str> {
    let t = title.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| t.contains(k));
    Some(if has(&["listen again"]) {
        "continue"
    } else if has(&["favorites"]) {
        "played"
    } else if has(&["new release", "new album"]) {
        "recent"
    } else if has(&["mix", "picks", "for you", "made for"]) {
        "mixes"
    } else if has(&["trending", "chart", "top ", "popular", "discover"]) {
        "discover"
    } else {
        return None;
    })
}

/// The carousels and grids of a section list; ones that are untitled or end up empty are dropped.
fn shelves(contents: &Value, source: &str) -> Vec<Section> {
    parse::list(contents)
        .filter_map(|c| {
            let carousel = &c["musicCarouselShelfRenderer"];
            let (title, cards) = if carousel.is_object() {
                (&carousel["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"], &carousel["contents"])
            } else {
                (&c["gridRenderer"]["header"]["gridHeaderRenderer"]["title"], &c["gridRenderer"]["items"])
            };
            let title = parse::text(title)?;
            let items: Vec<Item> = parse::list(cards).filter_map(|c| card(c, source)).collect();
            (!items.is_empty()).then(|| Section { title, items, ..Default::default() })
        })
        .collect()
}

/// One entry of a shelf, shaped as the app shows it.
fn card(entry: &Value, source: &str) -> Option<Item> {
    let episode = &entry["musicMultiRowListItemRenderer"];
    if episode.is_object() {
        return Some(Item {
            kind: ItemKind::Song,
            id: episode["onTap"]["watchEndpoint"]["videoId"].as_str()?.to_string(),
            title: parse::text(&episode["title"])?,
            duration_sec: parse::runs(&episode["subtitle"]).last().and_then(|r| parse::duration(r["text"].as_str()?)),
            thumbnail: parse::thumbnail(episode),
            source: Some(source.into()),
            ..Default::default()
        });
    }
    let r = [&entry["musicTwoRowItemRenderer"], &entry["musicResponsiveListItemRenderer"]].into_iter().find(|r| r.is_object())?;

    // A podcast opens like a playlist of its episodes.
    let endpoint = &r["navigationEndpoint"]["browseEndpoint"];
    if parse::is_podcast(&r["navigationEndpoint"]) {
        return Some(Item {
            kind: ItemKind::Playlist,
            id: endpoint["browseId"].as_str()?.to_string(),
            title: parse::text(&r["title"])?,
            subtitle: Some("Podcast".into()),
            thumbnail: parse::thumbnail(r),
            source: Some(source.into()),
            ..Default::default()
        });
    }

    let mut item = parse::item(r, source)?;
    match item.kind {
        ItemKind::Album => {
            item.savable = true;
            let mut parts: Vec<&str> = parse::runs(&r["subtitle"])
                .filter(|run| parse::browse_kind(&run["navigationEndpoint"]) == Some(ItemKind::Artist))
                .filter_map(|run| run["text"].as_str())
                .collect();
            let artists = parts.join(", ");
            let year = parse::runs(&r["subtitle"]).last().and_then(|run| run["text"].as_str()).filter(|t| t.parse::<u16>().is_ok());
            parts = [Some(artists.as_str()), year].into_iter().flatten().filter(|p| !p.is_empty()).collect();
            if !parts.is_empty() {
                item.subtitle = Some(parts.join(" · "));
            }
        }
        ItemKind::Artist => item.subtitle = None,
        ItemKind::Playlist => {
            item.id = item.id.strip_prefix("VL").unwrap_or(&item.id).to_string();
            item.subtitle = pages::owner_name(&r["subtitle"]);
            item.savable = true;
        }
        ItemKind::Song | ItemKind::Video => item.thumbnail = item.thumbnail.map(parse::full_frame),
        ItemKind::Podcast | ItemKind::Top => {}
    }
    Some(item)
}

impl YouTube {
    /// The "New releases" shelf, then the charts. Either half failing leaves the other.
    pub fn explore(&self) -> Result<Vec<Section>> {
        let (new, charts) = std::thread::scope(|s| {
            let charts = s.spawn(|| charts(self));
            (new_releases(self), charts.join().unwrap_or(Err(Error::Unreachable)))
        });
        if let (Err(e), Err(_)) = (&new, &charts) {
            return Err(e.clone());
        }
        Ok(new.unwrap_or_default().into_iter().chain(charts.unwrap_or_default()).collect())
    }
}

fn new_releases(yt: &YouTube) -> Result<Option<Section>> {
    let reply = yt.browse("FEmusic_explore", None)?;
    let carousel = parse::find_all(&reply, "musicCarouselShelfRenderer").into_iter().find(|c| {
        c["header"]["musicCarouselShelfBasicHeaderRenderer"]["moreContentButton"]["buttonRenderer"]["navigationEndpoint"]["browseEndpoint"]["browseId"]
            == "FEmusic_new_releases_albums"
    });
    let inline: Vec<Item> = carousel.into_iter().flat_map(|c| parse::list(&c["contents"])).filter_map(|c| card(c, &yt.config.id)).collect();
    let full: Vec<Item> = carousel
        .and_then(|_| yt.browse("FEmusic_new_releases_albums", None).ok())
        .map(|full| {
            parse::find_all(&full, "gridRenderer")
                .into_iter()
                .flat_map(|g| parse::list(&g["items"]))
                .filter_map(|c| card(c, &yt.config.id))
                .filter(|i| i.kind == ItemKind::Album)
                .collect()
        })
        .unwrap_or_default();
    let items = if full.len() > inline.len() { full } else { inline };
    Ok((!items.is_empty()).then(|| Section { title: "New releases".into(), items, ..Default::default() }))
}

fn charts(yt: &YouTube) -> Result<Vec<Section>> {
    let reply = yt.browse("FEmusic_charts", Some(CHARTS_PARAMS))?;
    Ok(parse::find(&reply, "sectionListRenderer").map(|l| shelves(&l["contents"], &yt.config.id)).unwrap_or_default())
}

impl YouTube {
    /// One song with its album, which feed items often lack.
    pub fn song(&self, id: &str) -> Result<Track> {
        let reply = self.post("music/get_queue", json!({ "videoIds": [id] }), true)?;
        let song = parse::list(&reply["queueDatas"]).find_map(|q| queued(&q["content"], &self.config.id));
        song.or_else(|| self.web_video(id)).ok_or_else(|| Error::Server("YouTube didn't find the video".into()))
    }

    /// A video YouTube Music knows nothing of, as youtube.com describes it.
    fn web_video(&self, id: &str) -> Option<Track> {
        let reply = self.post_web("player", json!({ "videoId": id }))?;
        let v = &reply["videoDetails"];
        Some(Track {
            id: id.into(),
            title: v["title"].as_str()?.into(),
            artists: v["author"].as_str().map(str::to_string).into_iter().collect(),
            artist_id: v["channelId"].as_str().map(str::to_string),
            duration_sec: v["lengthSeconds"].as_str().and_then(|s| s.parse().ok()).filter(|s| *s > 0),
            thumbnail: Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")),
            video: true,
            source: self.config.id.clone(),
            ..Default::default()
        })
    }

    /// The channel behind an address that names it (`@name`, `c/name`, `user/name`).
    pub fn channel(&self, name: &str) -> Option<String> {
        let reply = self.post_web("navigation/resolve_url", json!({ "url": format!("https://www.youtube.com/{name}") }))?;
        reply["endpoint"]["browseEndpoint"]["browseId"].as_str().filter(|i| i.starts_with("UC")).map(str::to_string)
    }

    /// YouTube Music's own lyrics, as plain text: the watch page names the lyrics tab, which is a page of its own.
    pub fn lyrics_for(&self, video_id: &str) -> Option<String> {
        let watch = self.post("next", json!({ "videoId": video_id }), true).ok()?;
        let tabs = &parse::find(&watch, "watchNextTabbedResultsRenderer")?["tabs"];
        let endpoint = &tabs[1]["tabRenderer"]["endpoint"]["browseEndpoint"];
        let mut body = json!({ "browseId": endpoint["browseId"].as_str()? });
        if let Some(params) = endpoint["params"].as_str() {
            body["params"] = params.into();
        }
        let page = self.post("browse", body, false).ok()?;
        let text = parse::text(&parse::find(&page, "musicDescriptionShelfRenderer")?["description"]);
        text
    }
}

pub(super) fn radio(yt: &YouTube, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
    let list = |playlist: &str| next(yt, json!({ "playlistId": format!("RDAMPL{playlist}"), "params": RADIO_PARAMS }));
    Ok(Some(match kind {
        ItemKind::Podcast | ItemKind::Top => return Ok(None),
        ItemKind::Song | ItemKind::Video => {
            let mut tracks = next(yt, json!({ "videoId": id, "playlistId": format!("RDAMVM{id}") }))?;
            tracks.retain(|t| t.id != id);
            tracks
        }
        ItemKind::Playlist => list(id.strip_prefix("VL").unwrap_or(id))?,
        ItemKind::Album => {
            // An album's radio is seeded by its playlist, which only the album page names.
            let page = yt.browse(id, None)?;
            let url = page["microformat"]["microformatDataRenderer"]["urlCanonical"].as_str();
            let playlist = url.and_then(|u| u.rsplit_once('=')).ok_or_else(|| Error::Server("YouTube Music gave no playlist for this album".into()))?.1;
            list(playlist)?
        }
        ItemKind::Artist => {
            let page = yt.browse(id, None)?;
            let watch = &page["header"]["musicImmersiveHeaderRenderer"]["startRadioButton"]["buttonRenderer"]["navigationEndpoint"]["watchEndpoint"];
            if !watch.is_object() {
                return Ok(None);
            }
            next(yt, watch_body(watch))?
        }
    }))
}

/// A `next` request for a watch endpoint found in a reply.
fn watch_body(endpoint: &Value) -> Value {
    let keys = ["videoId", "playlistId", "playlistSetVideoId", "index", "params"];
    Value::Object(keys.iter().filter_map(|k| Some((k.to_string(), endpoint.get(*k)?.clone()))).collect())
}

/// The watch queue for `body`. A queue ending in an automix preview is followed once per preview, so the mix is included.
fn next(yt: &YouTube, mut body: Value) -> Result<Vec<Track>> {
    let mut tracks = vec![];
    // ponytail: bounded at 3 hops; YouTube has only ever needed one, and this stops a preview that points at itself.
    for _ in 0..3 {
        let reply = yt.post("next", body, true)?;
        let panel = parse::find(&reply, "playlistPanelRenderer")
            .or_else(|| parse::find(&reply, "playlistPanelContinuation"))
            .ok_or_else(|| Error::Server("YouTube Music sent no queue".into()))?;
        tracks.extend(parse::list(&panel["contents"]).filter_map(|c| queued(c, &yt.config.id)));
        let automix = parse::list(&panel["contents"])
            .last()
            .map(|c| &c["automixPreviewVideoRenderer"]["content"]["automixPlaylistVideoRenderer"]["navigationEndpoint"]["watchPlaylistEndpoint"]);
        let Some(endpoint) = automix.filter(|e| e.is_object()) else { break };
        body = watch_body(endpoint);
    }
    Ok(tracks)
}

/// A song of the watch queue. It is a card with its subtitle under `longBylineText` and its length apart.
fn queued(entry: &Value, source: &str) -> Option<Track> {
    let wrapped = &entry["playlistPanelVideoWrapperRenderer"]["primaryRenderer"];
    let mut r = if wrapped.is_object() { wrapped } else { entry }.get("playlistPanelVideoRenderer")?.clone();
    let mut runs: Vec<Value> = parse::runs(&r["longBylineText"]).cloned().collect();
    runs.extend(parse::runs(&r["lengthText"]).cloned());
    r["subtitle"] = json!({ "runs": runs });
    let mut track = parse::track(&r, source)?;
    if let Some(id) = r["videoId"].as_str() {
        track.id = id.to_string();
    }
    // The menu may name other videos' types, so only the row's own endpoint counts.
    track.video = parse::find(&r["navigationEndpoint"], "musicVideoType")
        .and_then(Value::as_str)
        .is_some_and(|t| !["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_PODCAST_EPISODE"].contains(&t));
    track.thumbnail = track.thumbnail.map(parse::full_frame);
    Some(track)
}
