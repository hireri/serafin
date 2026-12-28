//! Album, artist, playlist and podcast pages.

use super::parse::{self, find, find_all, list, runs, text};
use super::YouTube;
use crate::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

const MAX_REQUESTS: usize = 50;
/// Mixes ("RD…") can page forever.
const MAX_MIX_REQUESTS: usize = 5;

pub(super) fn page(yt: &YouTube, kind: ItemKind, id: &str) -> Result<Page> {
    match kind {
        ItemKind::Album => album(yt, id),
        ItemKind::Artist => artist(yt, id),
        ItemKind::Playlist if id.starts_with("MPSP") => podcast(yt, id),
        ItemKind::Playlist => playlist(yt, id),
        _ => Err(Error::Unsupported),
    }
}

fn missing() -> Error {
    Error::Server("YouTube Music sent a page that couldn't be read".into())
}

fn owned(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn first_run(v: &Value) -> Option<String> {
    owned(&v["runs"][0]["text"])
}

fn column(row: &Value, i: usize) -> &Value {
    &row["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}

/// The linked artists in a text object, with their channel ids.
fn artists(v: &Value) -> Vec<(String, String)> {
    runs(v)
        .filter_map(|run| {
            let endpoint = &run["navigationEndpoint"]["browseEndpoint"];
            let id = endpoint["browseId"].as_str()?;
            let is_artist = match find(endpoint, "pageType") {
                Some(_) => parse::browse_kind(&run["navigationEndpoint"]) == Some(ItemKind::Artist),
                None => id.starts_with("UC"),
            };
            let name = run["text"].as_str()?.trim();
            (is_artist && !name.is_empty()).then(|| (name.to_string(), id.to_string()))
        })
        .collect()
}

/// The runs between the "•" separators.
fn groups(v: &Value) -> Vec<Vec<&Value>> {
    let all: Vec<&Value> = runs(v).collect();
    all.split(|r| r["text"].as_str().is_some_and(|t| t.trim() == "•")).map(<[_]>::to_vec).collect()
}

fn unlinked(run: &Value) -> Option<String> {
    let t = run["text"].as_str()?.trim();
    (!t.is_empty() && run["navigationEndpoint"].is_null()).then(|| t.to_string())
}

fn year(v: &Value) -> Option<String> {
    runs(v).last()?["text"].as_str().filter(|t| t.parse::<u32>().is_ok()).map(str::to_string)
}

/// The list that holds a page's songs or episodes: the right-hand column, or the only one.
fn shelf(reply: &Value) -> Option<&Value> {
    let two = &reply["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"]["sectionListRenderer"]["contents"];
    let one = &reply["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    [two, one].into_iter().flat_map(list).find_map(|s| {
        ["musicPlaylistShelfRenderer", "musicShelfRenderer"].iter().map(|k| &s[*k]).find(|v| v["contents"].is_array())
    })
}

fn next_token(contents: &Value, continuations: &Value) -> Option<String> {
    list(contents)
        .find_map(|c| parse::continuation(&c["continuationItemRenderer"]))
        .or_else(|| parse::continuation(continuations))
}

/// Every row of the shelf, following continuations up to `max` requests.
fn all_rows(yt: &YouTube, shelf: &Value, max: usize) -> Result<Vec<Value>> {
    fn take(v: &Value, out: &mut Vec<Value>) {
        out.extend(find_all(v, "musicResponsiveListItemRenderer").into_iter().cloned());
    }
    let mut out = vec![];
    take(&shelf["contents"], &mut out);
    let mut token = next_token(&shelf["contents"], &shelf["continuations"]);
    let mut seen = HashSet::new();
    while let Some(t) = token.take().filter(|t| seen.len() < max && seen.insert(t.clone())) {
        let reply = yt.post("browse", json!({ "continuation": t }), true)?;
        let (more, appended) = (&reply["continuationContents"], &reply["onResponseReceivedActions"]);
        take(more, &mut out);
        take(appended, &mut out);
        token = find(more, "nextContinuationData")
            .and_then(|c| owned(&c["continuation"]))
            .or_else(|| find_all(appended, "continuationItemRenderer").into_iter().find_map(parse::continuation))
            .or_else(|| find_all(more, "continuationItemRenderer").into_iter().find_map(parse::continuation));
    }
    Ok(out)
}

/// A song row, crediting only linked artists.
fn row_track(yt: &YouTube, row: &Value) -> Option<Track> {
    let mut t = parse::track(row, &yt.config.id)?;
    let credited = artists(column(row, 1));
    t.artist_id = credited.first().map(|a| a.1.clone());
    (t.artists, t.artist_ids) = credited.into_iter().unzip();
    Some(t)
}

fn album(yt: &YouTube, id: &str) -> Result<Page> {
    let reply = yt.browse(id, None)?;
    // Uploaded ("privately owned") releases have the older header and carry their songs in the same reply.
    let private = id.contains("FEmusic_library_privately_owned_release_detail");
    let header = find(&reply, if private { "musicDetailHeaderRenderer" } else { "musicResponsiveHeaderRenderer" }).ok_or_else(missing)?;
    let title = first_run(&header["title"]).ok_or_else(missing)?;
    let cover = parse::thumbnail(&header["thumbnail"]);
    let by = if private { &header["subtitle"] } else { &header["straplineTextOne"] };
    let mut credited = artists(by);

    let playlist_id = find(&reply["microformat"], "urlCanonical").and_then(Value::as_str).and_then(|u| u.rsplit('=').next());
    let rows = if private {
        find_all(&reply["contents"], "musicResponsiveListItemRenderer").into_iter().cloned().collect()
    } else {
        let songs = yt.browse(&format!("VL{}", playlist_id.ok_or_else(missing)?), None)?;
        match shelf(&songs) {
            Some(s) => all_rows(yt, s, MAX_REQUESTS)?,
            None => vec![],
        }
    };
    // Art tracks and uploads name their performer without a link.
    let unlinked_performers = private || playlist_id.is_some_and(|p| p.starts_with("OLAK"));

    let tracks: Vec<Track> = rows
        .iter()
        .filter_map(|row| {
            let mut t = row_track(yt, row)?;
            t.duration_sec?;
            if t.artists.is_empty() && unlinked_performers {
                if let Some(first) = groups(column(row, 1)).first() {
                    t.artists = first.iter().step_by(2).filter_map(|r| unlinked(r)).collect();
                }
            }
            if t.artists.is_empty() {
                t.artists = credited.iter().map(|a| a.0.clone()).collect();
                t.artist_id = credited.first().map(|a| a.1.clone());
                t.artist_ids = credited.iter().map(|a| a.1.clone()).collect();
            }
            t.album = Some(title.clone());
            t.album_id = Some(id.to_string());
            t.thumbnail = t.thumbnail.or_else(|| cover.clone());
            Some(t)
        })
        .collect();

    // A label's channel in the header, but one performer on every track: the album is the performer's.
    if let Some(first) = tracks.first().and_then(|t| t.artists.first().cloned()) {
        if tracks.iter().all(|t| t.artists.first() == Some(&first)) && !credited.iter().any(|a| a.0 == first) {
            credited = vec![(first, tracks[0].artist_id.clone().unwrap_or_default())];
        }
    }

    let names = credited.iter().map(|a| a.0.as_str()).collect::<Vec<_>>().join(", ");
    let subtitle = [Some(names).filter(|n| !n.is_empty()), year(&header["subtitle"])].into_iter().flatten().collect::<Vec<_>>().join(" · ");

    let others: Vec<Item> = find(&reply["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"], "musicCarouselShelfRenderer")
        .into_iter()
        .flat_map(|c| find_all(c, "musicTwoRowItemRenderer"))
        .filter_map(|card| card_item(yt, card).filter(|i| i.kind == ItemKind::Album))
        .collect();

    Ok(Page {
        item: Item {
            kind: ItemKind::Album,
            id: id.into(),
            title,
            subtitle: Some(subtitle),
            thumbnail: cover,
            savable: true,
            source: Some(yt.config.id.clone()),
            ..Default::default()
        },
        tracks,
        sections: (!others.is_empty()).then(|| section(yt, "Other versions".into(), others)).into_iter().collect(),
        ..Default::default()
    })
}

fn section(yt: &YouTube, title: String, items: Vec<Item>) -> Section {
    Section { title, items, source: Some(yt.config.id.clone()), ..Default::default() }
}

/// A playlist's owner: the first linked artist, else the unlinked name it starts with.
pub(super) fn owner_name(subtitle: &Value) -> Option<String> {
    artists(subtitle).into_iter().next().map(|a| a.0).or_else(|| groups(subtitle).first()?.first().and_then(|r| unlinked(r)))
}

/// "Artist, Artist · year".
pub(super) fn album_subtitle(subtitle: &Value) -> Option<String> {
    let names: Vec<String> = artists(subtitle).into_iter().map(|a| a.0).collect();
    let parts: Vec<String> = [Some(names.join(", ")).filter(|n| !n.is_empty()), year(subtitle)].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// A card or row on an artist or album page.
fn card_item(yt: &YouTube, r: &Value) -> Option<Item> {
    let row = r["flexColumns"].is_array();
    let title = if row { column(r, 0) } else { &r["title"] };
    let subtitle = if row { column(r, 1) } else { &r["subtitle"] };
    let endpoint = &r["navigationEndpoint"];
    let browse_id = endpoint["browseEndpoint"]["browseId"].as_str();

    if let (true, Some(id)) = (parse::is_podcast(endpoint), browse_id) {
        let author = owner_name(subtitle);
        return Some(Item {
            kind: ItemKind::Playlist,
            id: id.into(),
            title: first_run(title)?,
            subtitle: Some(["Podcast".to_string()].into_iter().chain(author).collect::<Vec<_>>().join(" · ")),
            thumbnail: parse::thumbnail(r),
            source: Some(yt.config.id.clone()),
            ..Default::default()
        });
    }

    let mut item = parse::item(r, &yt.config.id)?;
    match item.kind {
        ItemKind::Album => {
            item.subtitle = album_subtitle(subtitle);
            item.artist_id = None;
            item.explicit = false;
            item.savable = true;
        }
        ItemKind::Playlist => {
            item.id = item.id.strip_prefix("VL").unwrap_or(&item.id).to_string();
            item.subtitle = owner_name(subtitle);
            item.artist_id = None;
            item.explicit = false;
            item.savable = true;
        }
        ItemKind::Artist => {
            item.subtitle = None;
            item.artist_id = None;
            item.explicit = false;
        }
        ItemKind::Song | ItemKind::Video => item.thumbnail = item.thumbnail.map(parse::full_frame),
        ItemKind::Podcast | ItemKind::Top => {}
    }
    Some(item)
}

/// The `=wN-hN` size of a googleusercontent URL: where it starts, ends, and the two numbers.
fn size(url: &str) -> Option<(usize, usize, u32, u32)> {
    let start = url.find("=w")?;
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let rest = &url[start + 2..];
    let w = &rest[..digits(rest)];
    let rest = rest[w.len()..].strip_prefix("-h")?;
    let h = &rest[..digits(rest)];
    Some((start, start + 4 + w.len() + h.len(), w.parse().ok()?, h.parse().ok()?))
}

/// The channel's square avatar, which the music page doesn't carry. Anonymous; `None` when it can't be had.
fn avatar(yt: &YouTube, channel: &str) -> Option<String> {
    let cache = || yt.avatars.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(url) = cache().get(channel) {
        return Some(url.clone());
    }
    let body = json!({ "context": { "client": { "clientName": "WEB", "clientVersion": "2.20250101.00.00" } }, "browseId": channel });
    let reply = yt
        .http
        .post(&format!("{}/youtubei/v1/browse?prettyPrint=false", yt.web()))
        .timeout(Duration::from_secs(5))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .ok()?;
    let reply: Value = serde_json::from_reader(reply.into_reader()).ok()?;
    let url = list(&reply["metadata"]["channelMetadataRenderer"]["avatar"]["thumbnails"]).last()?["url"].as_str()?;
    let url = format!("{}=w1200-h1200-l90-rj", url.split('=').next()?);
    let mut cache = cache();
    if cache.len() >= 500 {
        cache.clear();
    }
    cache.insert(channel.into(), url.clone());
    Some(url)
}

fn artist(yt: &YouTube, id: &str) -> Result<Page> {
    let reply = yt.browse(id, None)?;
    let header = &reply["header"];
    let immersive = &header["musicImmersiveHeaderRenderer"];
    let visual = &header["musicVisualHeaderRenderer"];
    let title = [immersive, visual, &header["musicHeaderRenderer"]].iter().find_map(|h| first_run(&h["title"])).ok_or_else(missing)?;
    let picture = parse::thumbnail(&immersive["thumbnail"])
        .or_else(|| parse::thumbnail(&visual["foregroundThumbnail"]))
        .or_else(|| parse::thumbnail(&header["musicDetailHeaderRenderer"]["thumbnail"]));
    let button = &immersive["subscriptionButton"]["subscribeButtonRenderer"];
    let visual_button = &visual["subscriptionButton"]["subscribeButtonRenderer"];
    let channel_id = owned(&button["channelId"]).or_else(|| owned(&visual_button["channelId"]));
    let subscribers = first_run(&immersive["subscriptionButton2"]["subscribeButtonRenderer"]["subscriberCountWithSubscribeText"])
        .or_else(|| first_run(&button["longSubscriberCountText"]))
        .or_else(|| first_run(&button["shortSubscriberCountText"]));

    let contents = &reply["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"];
    // The description sits in the page body, or failing that in the header.
    let about = &reply["contents"]["sectionListRenderer"]["contents"];
    let description = list(about)
        .chain(list(contents))
        .find_map(|s| text(&s["musicDescriptionShelfRenderer"]["description"]))
        .or_else(|| text(&immersive["description"]));

    let sections = list(contents)
        .filter_map(|s| {
            let (songs, carousel) = (&s["musicShelfRenderer"], &s["musicCarouselShelfRenderer"]);
            let (title, items): (String, Vec<Item>) = if songs.is_object() {
                let items = list(&songs["contents"])
                    .filter_map(|c| row_track(yt, &c["musicResponsiveListItemRenderer"]))
                    .map(|mut t| {
                        t.thumbnail = t.thumbnail.map(parse::full_frame);
                        parse::song_item(t)
                    })
                    .collect();
                (first_run(&songs["title"]).unwrap_or_default(), items)
            } else {
                let title = first_run(&carousel["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"])?;
                let items = list(&carousel["contents"])
                    .filter_map(|c| card_item(yt, c.get("musicTwoRowItemRenderer").unwrap_or(&c["musicResponsiveListItemRenderer"])))
                    .collect();
                (title, items)
            };
            (!items.is_empty()).then(|| section(yt, title, items))
        })
        .collect();

    let thumbnail = channel_id
        .as_deref()
        .or_else(|| Some(id).filter(|i| i.starts_with("UC")))
        .and_then(|c| avatar(yt, c))
        .or_else(|| {
            let url = picture.as_deref()?;
            Some(match size(url) {
                Some((start, end, ..)) => format!("{}=w1200-h1200{}", &url[..start], &url[end..]),
                None => url.to_string(),
            })
        });

    Ok(Page {
        item: Item {
            kind: ItemKind::Artist,
            id: id.into(),
            title,
            subtitle: subscribers,
            thumbnail,
            banner: picture.filter(|u| size(u).is_some_and(|(.., w, h)| w > h)),
            source: Some(yt.config.id.clone()),
            ..Default::default()
        },
        description,
        channel_id,
        subscribed: button["subscribed"].as_bool().or_else(|| visual_button["subscribed"].as_bool()).unwrap_or(false),
        monthly_listeners: first_run(&immersive["monthlyListenerCount"]),
        sections,
        ..Default::default()
    })
}

/// The playlist's owner, from wherever this layout puts it.
fn owner(reply: &Value, header: &Value) -> Option<(String, Option<String>)> {
    let linked = |v: &Value| artists(v).into_iter().next().map(|(n, i)| (n, Some(i)));
    let strapline = |v: &Value| {
        let run = &v["straplineTextOne"]["runs"][0];
        Some((owned(&run["text"])?, owned(&run["navigationEndpoint"]["browseEndpoint"]["browseId"])))
    };
    let detail = find(reply, "musicDetailHeaderRenderer").map(|d| &d["subtitle"]);
    strapline(header)
        .or_else(|| detail.and_then(linked))
        .or_else(|| linked(&header["subtitle"]))
        .or_else(|| {
            let face = &header["facepile"]["avatarStackViewModel"];
            let id = &face["rendererContext"]["commandContext"]["onTap"]["innertubeCommand"]["browseEndpoint"]["browseId"];
            Some((owned(&face["text"]["content"])?, owned(id)))
        })
        .or_else(|| strapline(&reply["header"]["musicHeaderRenderer"]))
        .or_else(|| {
            let groups = groups(detail?);
            let second = groups.get(1)?;
            let run = second.first()?;
            Some((unlinked(run)?, None))
        })
}

fn playlist(yt: &YouTube, id: &str) -> Result<Page> {
    let id = id.strip_prefix("VL").unwrap_or(id);
    let reply = yt.browse(&format!("VL{id}"), None)?;
    let base = &reply["contents"]["twoColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["contents"][0];
    let editable = base["musicEditablePlaylistDetailHeaderRenderer"].is_object();
    let header = find(base, "musicResponsiveHeaderRenderer").unwrap_or(&Value::Null);
    let old = &reply["header"]["musicHeaderRenderer"];
    let title = first_run(&header["title"]).or_else(|| first_run(&old["title"]));
    let songs = shelf(&reply);
    if title.is_none() && songs.is_none() {
        return Err(missing());
    }
    let thumbnail = parse::thumbnail(&header["thumbnail"]).or_else(|| parse::thumbnail(&old["thumbnail"]));
    let author = owner(&reply, header);

    let is_library = |icon: &Value| {
        icon.as_str().is_some_and(|i| i == "BOOKMARK" || i == "BOOKMARK_BORDER" || i.starts_with("LIBRARY_"))
    };
    let savable = !editable
        && [&header["buttons"], &old["buttons"], &reply["header"]["musicDetailHeaderRenderer"]["menu"]].iter().any(|buttons| {
            ["toggleButtonRenderer", "toggleMenuServiceItemRenderer"]
                .iter()
                .flat_map(|k| find_all(buttons, k))
                .any(|t| is_library(&t["defaultIcon"]["iconType"]))
        });

    let max = if id.starts_with("RD") { MAX_MIX_REQUESTS } else { MAX_REQUESTS };
    let tracks = match songs {
        Some(s) => all_rows(yt, s, max)?.iter().filter_map(|row| row_track(yt, row)).collect(),
        None => vec![],
    };

    let avatar = &header["facepile"]["avatarStackViewModel"]["avatars"][0]["avatarViewModel"]["image"]["sources"][0]["url"];
    let (name, channel) = author.map_or((None, None), |(n, c)| (Some(n), c));
    Ok(Page {
        item: Item {
            kind: ItemKind::Playlist,
            id: id.into(),
            title: title.unwrap_or_default(),
            subtitle: name.clone(),
            thumbnail,
            artist_id: channel,
            author: name,
            author_avatar: owned(avatar),
            editable,
            savable,
            source: Some(yt.config.id.clone()),
            ..Default::default()
        },
        tracks,
        ..Default::default()
    })
}

/// A podcast opens like a playlist whose tracks are its episodes.
fn podcast(yt: &YouTube, id: &str) -> Result<Page> {
    let reply = yt.browse(id, None)?;
    let header = find(&reply, "musicResponsiveHeaderRenderer").ok_or_else(missing)?;
    let title = first_run(&header["title"]).ok_or_else(missing)?;
    let author = first_run(&header["straplineTextOne"]);
    let author_id = owned(&header["straplineTextOne"]["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"]);
    // Only the first batch of episodes, as before.
    let tracks = shelf(&reply)
        .into_iter()
        .flat_map(|s| list(&s["contents"]))
        .filter_map(|c| {
            let r = &c["musicMultiRowListItemRenderer"];
            Some(Track {
                id: owned(&r["onTap"]["watchEndpoint"]["videoId"])?,
                title: first_run(&r["title"])?,
                artists: author.clone().into_iter().collect(),
                artist_id: author_id.clone(),
                album: Some(title.clone()),
                album_id: Some(id.into()),
                duration_sec: groups(&r["subtitle"]).last().and_then(|g| parse::duration(g.first()?["text"].as_str()?)),
                thumbnail: Some(parse::thumbnail(&r["thumbnail"])?),
                source: yt.config.id.clone(),
                ..Default::default()
            })
        })
        .collect();
    Ok(Page {
        item: Item {
            kind: ItemKind::Playlist,
            id: id.into(),
            title,
            subtitle: author.clone(),
            thumbnail: parse::thumbnail(&header["thumbnail"]),
            author,
            source: Some(yt.config.id.clone()),
            ..Default::default()
        },
        tracks,
        ..Default::default()
    })
}
