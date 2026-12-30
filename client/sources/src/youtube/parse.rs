//! Reading `youtubei` replies. They are walked as plain JSON: every step is optional, so a renamed block drops one item
//! or shelf instead of failing a whole page.

use crate::*;
use serde_json::Value;

/// Every object named `key`, anywhere under `v`, in document order. Outermost only: a match is not searched again.
/// Finding renderers by name survives YouTube re-nesting them, which is what usually breaks a fixed path.
pub fn find_all<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    fn walk<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| if k == key { out.push(v) } else { walk(v, key, out) }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(v, key, &mut out);
    out
}

pub fn find<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    find_all(v, key).into_iter().next()
}

pub fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// The runs of a text object (`{"runs": [...]}`).
pub fn runs(v: &Value) -> impl Iterator<Item = &Value> {
    list(&v["runs"])
}

/// A text object as one string; `None` when empty.
pub fn text(v: &Value) -> Option<String> {
    let s: String = runs(v).filter_map(|r| r["text"].as_str()).collect();
    let s = if s.is_empty() { v["simpleText"].as_str().unwrap_or_default().to_string() } else { s };
    (!s.is_empty()).then_some(s)
}

/// The largest thumbnail anywhere under `v`.
pub fn thumbnail(v: &Value) -> Option<String> {
    let all = find(v, "thumbnails")?;
    list(all).max_by_key(|t| t["width"].as_u64().unwrap_or(0))?["url"].as_str().map(str::to_string)
}

/// The token for the next page of the list `v`, in either shape YouTube uses.
pub fn continuation(v: &Value) -> Option<String> {
    find(v, "nextContinuationData")
        .and_then(|c| c["continuation"].as_str())
        .or_else(|| find(v, "continuationCommand").and_then(|c| c["token"].as_str()))
        .map(str::to_string)
}

/// `3:07` or `1:02:03`, in seconds.
pub fn duration(s: &str) -> Option<u32> {
    if !s.contains(':') {
        return None;
    }
    s.trim().split(':').try_fold(0u32, |total, part| total.checked_mul(60)?.checked_add(part.parse().ok()?))
}

/// What a browse endpoint leads to.
pub fn browse_kind(endpoint: &Value) -> Option<ItemKind> {
    let browse = &endpoint["browseEndpoint"];
    let Some(page) = find(browse, "pageType").and_then(Value::as_str) else {
        return browse["browseId"].as_str().filter(|id| id.starts_with("UC")).map(|_| ItemKind::Artist);
    };
    if page.ends_with("_ARTIST") || page.ends_with("_USER_CHANNEL") {
        Some(ItemKind::Artist)
    } else if page.ends_with("_ALBUM") || page.ends_with("_AUDIOBOOK") {
        Some(ItemKind::Album)
    } else if page.ends_with("_PLAYLIST") || page.ends_with("_PODCAST_SHOW_DETAIL_PAGE") {
        Some(ItemKind::Playlist)
    } else {
        None
    }
}

/// A podcast show: it opens like a playlist of its episodes.
pub fn is_podcast(endpoint: &Value) -> bool {
    find(&endpoint["browseEndpoint"], "pageType").and_then(Value::as_str).is_some_and(|t| t.ends_with("_PODCAST_SHOW_DETAIL_PAGE"))
}

fn browse_id(run: &Value) -> Option<String> {
    run["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str().map(str::to_string)
}

fn explicit(renderer: &Value) -> bool {
    ["badges", "subtitleBadges"].iter().any(|k| find_all(&renderer[*k], "iconType").iter().any(|i| *i == "MUSIC_EXPLICIT_BADGE"))
}

/// What the subtitle runs of a song say.
#[derive(Default)]
struct Details {
    artists: Vec<String>,
    artist_id: Option<String>,
    artist_ids: Vec<String>,
    album: Option<String>,
    album_id: Option<String>,
    duration_sec: Option<u32>,
}

fn details<'a>(all: impl Iterator<Item = &'a Value>) -> Details {
    let mut d = Details::default();
    let mut unlinked = vec![];
    for run in all {
        let Some(t) = run["text"].as_str() else { continue };
        match browse_kind(&run["navigationEndpoint"]) {
            Some(ItemKind::Artist) => {
                d.artist_id = d.artist_id.or_else(|| browse_id(run));
                d.artists.push(t.to_string());
                d.artist_ids.push(browse_id(run).unwrap_or_default());
            }
            Some(ItemKind::Album) => (d.album, d.album_id) = (Some(t.to_string()), browse_id(run)),
            _ => match duration(t) {
                Some(s) => d.duration_sec = Some(s),
                None => unlinked.push(t),
            },
        }
    }
    // An artist without a page has no link: take the first segment that isn't the row's type.
    if d.artists.is_empty() {
        let counts = |t: &str| t.ends_with(" plays") || t.ends_with(" views");
        let name = unlinked.into_iter().map(str::trim).find(|t| !["", "•", "&", ",", "Song", "Video", "Episode"].contains(t) && !counts(t));
        d.artists.extend(name.map(str::to_string));
    }
    d
}

fn column(renderer: &Value, i: usize) -> &Value {
    &renderer["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}

/// The video a `musicResponsiveListItemRenderer` or `musicTwoRowItemRenderer` plays, if it plays one.
pub fn video_id(renderer: &Value) -> Option<&str> {
    if browse_kind(&renderer["navigationEndpoint"]).is_some() {
        return None;
    }
    renderer["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| renderer["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str())
        // A podcast episode's card links to its page; only the play button names the video.
        .or_else(|| ["overlay", "thumbnailOverlay"].iter().find_map(|o| find(&renderer[*o], "watchEndpoint")?["videoId"].as_str()))
        .or_else(|| column(renderer, 0)["runs"][0]["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str())
}

fn music_video_type(renderer: &Value) -> Option<&str> {
    // Only the item's own play endpoints count; `menu` sorts before `overlay` and may name other types.
    [&renderer["overlay"], &renderer["thumbnailOverlay"], &renderer["navigationEndpoint"], column(renderer, 0), &renderer["title"]]
        .into_iter()
        .find_map(|v| find(v, "musicVideoType").and_then(Value::as_str))
}

/// A song from a `musicResponsiveListItemRenderer` (a list row) or a `musicTwoRowItemRenderer` (a card).
pub fn track(renderer: &Value, source: &str) -> Option<Track> {
    let id = video_id(renderer)?.to_string();
    let (title, d) = if renderer["flexColumns"].is_array() {
        let rest = (1..).map(|i| column(renderer, i)).take_while(|c| c.is_object()).flat_map(runs);
        let fixed = list(&renderer["fixedColumns"]).flat_map(|c| find_all(c, "runs")).flat_map(list);
        (text(column(renderer, 0))?, details(rest.chain(fixed)))
    } else {
        (text(&renderer["title"])?, details(runs(&renderer["subtitle"])))
    };
    Some(Track {
        id,
        title,
        artists: d.artists,
        artist_id: d.artist_id,
        artist_ids: d.artist_ids,
        album: d.album,
        album_id: d.album_id,
        duration_sec: d.duration_sec,
        thumbnail: thumbnail(renderer).map(full_frame),
        explicit: explicit(renderer),
        video: music_video_type(renderer).is_some_and(|t| !["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_PODCAST_EPISODE"].contains(&t)),
        source: source.into(),
        ..Default::default()
    })
}

pub fn song_item(t: Track) -> Item {
    Item {
        kind: ItemKind::Song,
        id: t.id,
        title: t.title,
        subtitle: (!t.artists.is_empty()).then(|| t.artists.join(", ")),
        thumbnail: t.thumbnail,
        duration_sec: t.duration_sec,
        artist_id: t.artist_id,
        artist_ids: t.artist_ids,
        album: t.album,
        album_id: t.album_id,
        explicit: t.explicit,
        video: t.video,
        source: Some(t.source),
        ..Default::default()
    }
}

/// Any row or card: a song, or something that opens a page.
pub fn item(renderer: &Value, source: &str) -> Option<Item> {
    let podcast = is_podcast(&renderer["navigationEndpoint"]) || music_video_type(renderer) == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE");
    let Some(kind) = browse_kind(&renderer["navigationEndpoint"]) else { return track(renderer, source).map(|t| Item { podcast, ..song_item(t) }) };
    let row = renderer["flexColumns"].is_array();
    let subtitle = if row { column(renderer, 1) } else { &renderer["subtitle"] };
    let id = renderer["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?;
    Some(Item {
        kind,
        id: if kind == ItemKind::Playlist { id.strip_prefix("VL").unwrap_or(id) } else { id }.to_string(),
        title: text(if row { column(renderer, 0) } else { &renderer["title"] })?,
        subtitle: text(subtitle),
        artist_id: runs(subtitle).find(|r| browse_kind(&r["navigationEndpoint"]) == Some(ItemKind::Artist)).and_then(browse_id),
        thumbnail: thumbnail(renderer),
        explicit: explicit(renderer),
        podcast,
        source: Some(source.into()),
        ..Default::default()
    })
}

/// Every row and card under `v`, in order.
pub fn items(v: &Value, source: &str) -> Vec<Item> {
    fn walk(v: &Value, source: &str, out: &mut Vec<Item>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| match k.as_str() {
                "musicResponsiveListItemRenderer" | "musicTwoRowItemRenderer" => out.extend(item(v, source)),
                _ => walk(v, source, out),
            }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, source, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(v, source, &mut out);
    out
}

/// A ytimg thumbnail's `sqp` query is a server-side crop; without it the picture is the whole 16:9 frame.
pub fn full_frame(url: String) -> String {
    let split = url.strip_prefix("https://i.ytimg.com/vi/").and_then(|rest| {
        let (video, file) = rest.split_once('/')?;
        Some((video, file.split_once(".jpg")?.0))
    });
    match split {
        Some((video, name)) => {
            let name = if name == "hq720" { "hq720" } else { "mqdefault" };
            format!("https://i.ytimg.com/vi/{video}/{name}.jpg")
        }
        None => url,
    }
}

/// The visitor data in `sw.js_data`: a `)]}'` line, then JSON.
pub fn sw_visitor_data(body: &str) -> Option<String> {
    let json: Value = serde_json::from_str(body.split_once('\n')?.1.trim_start()).ok()?;
    json[0][2][0][0][13].as_str().map(str::to_string)
}

/// The visitor data written into a page's script.
pub fn page_visitor_data(html: &str) -> Option<String> {
    ["\"VISITOR_DATA\"", "\"visitorData\""].iter().find_map(|key| {
        let rest = html.split_once(key)?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        Some(rest.split_once('"')?.0.to_string())
    })
}
