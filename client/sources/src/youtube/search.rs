//! Search: one kind at a time (paged), the mixed "summary" and the suggestions under the search box. All of it is asked
//! signed out, so that looking something up never enters the account's search history.

use super::{parse, YouTube};
use crate::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

const ROW: &str = "musicResponsiveListItemRenderer";
const TOP_RESULT: &str = "Top result";
/// How many "next page" tokens are remembered before they are all dropped.
const MAX_TOKENS: usize = 256;

#[derive(Debug, Default)]
pub struct Suggestions {
    pub queries: Vec<String>,
    pub items: Vec<Item>,
}

/// The `params` of each filter tab, as the web client sends them.
fn filter(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Song => "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D",
        ItemKind::Video => "EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D",
        ItemKind::Album => "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D",
        ItemKind::Artist => "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D",
        // Community playlists.
        ItemKind::Playlist => "EgeKAQQoAEABagoQAxAEEAoQCRAF",
        ItemKind::Podcast => "EgWKAQJQAWoKEAkQChAFEAMQBA%3D%3D",
        // The unfiltered search has no filter.
        ItemKind::Top => "",
    }
}

pub(super) fn search(yt: &YouTube, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
    if kind == ItemKind::Top {
        if page > 0 {
            return Ok(vec![]);
        }
        return Ok(yt.summary(query)?.into_iter().find(|s| s.title == TOP_RESULT).map(|s| s.items).unwrap_or_default());
    }
    let key = |page: usize| format!("search/{kind:?}/{page}/{query}");
    let tokens = || yt.continuations.lock().unwrap_or_else(|e| e.into_inner());
    let body = if page == 0 {
        json!({ "query": query, "params": filter(kind) })
    } else {
        let Some(token) = tokens().get(&key(page)).cloned() else { return Ok(vec![]) };
        // ponytail: the token goes in the body; InnerTubeX sends it as `?continuation=&ctoken=`, which `post` can't.
        json!({ "continuation": token })
    };
    let reply = yt.post("search", body, false)?;

    let source = &yt.config.id;
    let (items, next) = if page == 0 {
        let (mut items, mut next) = (vec![], None);
        for section in sections(&reply) {
            if let Some(shelf) = section.get("musicShelfRenderer") {
                items.extend(rows(shelf, source));
                next = next.or_else(|| parse::continuation(shelf));
            } else if let Some(other) = section.get("itemSectionRenderer") {
                items.extend(rows(other, source));
            }
        }
        (items, next)
    } else {
        let items = rows(&reply, source);
        let next = parse::continuation(&reply).filter(|_| !items.is_empty());
        (items, next)
    };

    let mut tokens = tokens();
    match next {
        Some(next) => {
            if tokens.keys().filter(|k| k.starts_with("search/")).count() >= MAX_TOKENS {
                tokens.retain(|k, _| !k.starts_with("search/"));
            }
            tokens.insert(key(page + 1), next);
        }
        None => drop(tokens.remove(&key(page + 1))),
    }
    let mut items = items;
    if kind == ItemKind::Video && page == 0 {
        // Plenty of songs exist only on youtube.com; failing to ask it is not the search's failure.
        items.extend(web_videos(yt, query).unwrap_or_default());
    }
    Ok(unique(items))
}

fn web_videos(yt: &YouTube, query: &str) -> Option<Vec<Item>> {
    let client = json!({ "clientName": "WEB", "clientVersion": "2.20250101.00.00", "hl": "en", "gl": "US" });
    // The "videos only" filter.
    let body = json!({ "context": { "client": client }, "query": query, "params": "EgIQAQ%3D%3D" });
    let reply = yt
        .http
        .post(&format!("{}/youtubei/v1/search?prettyPrint=false", yt.web()))
        .timeout(Duration::from_secs(10))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .ok()?;
    let reply: Value = serde_json::from_reader(reply.into_reader()).ok()?;
    let sections = &reply["contents"]["twoColumnSearchResultsRenderer"]["primaryContents"]["sectionListRenderer"]["contents"];
    let videos = parse::list(sections).flat_map(|s| parse::list(&s["itemSectionRenderer"]["contents"])).filter_map(|c| {
        let v = &c["videoRenderer"];
        let id = v["videoId"].as_str()?;
        Some(Item {
            kind: ItemKind::Song,
            id: id.into(),
            title: v["title"]["runs"][0]["text"].as_str()?.into(),
            subtitle: v["ownerText"]["runs"][0]["text"].as_str().map(str::to_string),
            thumbnail: Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")),
            // Live streams have no length; they are not songs.
            duration_sec: Some(parse::duration(v["lengthText"]["simpleText"].as_str()?)?),
            video: true,
            source: Some(yt.config.id.clone()),
            ..Default::default()
        })
    });
    Some(videos.collect())
}

impl YouTube {
    /// Completions of what has been typed, and the few things YouTube Music offers to open straight away.
    pub fn suggestions(&self, query: &str) -> Result<Suggestions> {
        let reply = self.post("music/get_search_suggestions", json!({ "input": query }), false)?;
        let section = |i: usize| &reply["contents"][i]["searchSuggestionsSectionRenderer"];
        Ok(Suggestions {
            queries: parse::find_all(section(0), "searchSuggestionRenderer").into_iter().filter_map(|s| parse::text(&s["suggestion"])).collect(),
            items: unique(rows(section(1), &self.config.id)),
        })
    }

    /// The unfiltered search: the "Top result" card, then everything else in sections by title.
    pub fn summary(&self, query: &str) -> Result<Vec<Section>> {
        let reply = self.post("search", json!({ "query": query }), false)?;
        let source = &self.config.id;
        let mut out: Vec<Section> = vec![];
        for section in sections(&reply) {
            if let Some(card) = section.get("musicCardShelfRenderer") {
                let title = parse::find(&card["header"], "title").and_then(parse::text);
                add(&mut out, title.unwrap_or_else(|| TOP_RESULT.into()), top_result(card, source));
            } else if let Some(shelf) = section.get("musicShelfRenderer") {
                match parse::text(&shelf["title"]) {
                    Some(title) => add(&mut out, title, rows(shelf, source)),
                    None => rows(shelf, source).into_iter().for_each(|i| add(&mut out, group(&i).into(), vec![i])),
                }
            } else if let Some(other) = section.get("itemSectionRenderer") {
                rows(other, source).into_iter().for_each(|i| add(&mut out, group(&i).into(), vec![i]));
            }
        }
        let order = [TOP_RESULT, "Songs", "Videos", "Albums", "Artists", "Playlists"];
        out.sort_by_key(|s| order.iter().position(|t| *t == s.title).unwrap_or(order.len()));
        Ok(out)
    }
}

/// The sections of the first (only) result tab.
fn sections(reply: &Value) -> impl Iterator<Item = &Value> {
    parse::find(&reply["contents"], "sectionListRenderer").into_iter().flat_map(|s| parse::list(&s["contents"]))
}

fn group(item: &Item) -> &'static str {
    match item.kind {
        ItemKind::Song if !item.video => "Songs",
        ItemKind::Song | ItemKind::Video => "Videos",
        ItemKind::Album => "Albums",
        ItemKind::Artist => "Artists",
        ItemKind::Playlist | ItemKind::Podcast => "Playlists",
        ItemKind::Top => TOP_RESULT,
    }
}

/// Appends to the section called `title`, making it if there is none yet.
fn add(out: &mut Vec<Section>, title: String, items: Vec<Item>) {
    if items.is_empty() {
        return;
    }
    let i = out.iter().position(|s| s.title == title).unwrap_or_else(|| {
        out.push(Section { title, ..Default::default() });
        out.len() - 1
    });
    let mut all = std::mem::take(&mut out[i].items);
    all.extend(items);
    out[i].items = unique(all);
}

fn unique(mut items: Vec<Item>) -> Vec<Item> {
    let mut seen = HashSet::new();
    items.retain(|i| seen.insert(i.id.clone()));
    items
}

fn rows(v: &Value, source: &str) -> Vec<Item> {
    parse::find_all(v, ROW)
        .into_iter()
        .filter_map(|r| {
            let subtitle = &r["flexColumns"][1]["musicResponsiveListItemFlexColumnRenderer"]["text"];
            let item = parse::item(r, source)?;
            if !parse::is_podcast(&r["navigationEndpoint"]) {
                return Some(tidy(item, subtitle));
            }
            // "Podcast · host"; the row may or may not link the host, and may lead with the word itself.
            let host = parse::runs(subtitle).filter_map(|r| r["text"].as_str()).map(str::trim).find(|t| !["", "•", "Podcast"].contains(t));
            let subtitle = ["Podcast"].into_iter().chain(host).collect::<Vec<_>>().join(" · ");
            Some(Item { subtitle: Some(subtitle), artist_id: None, ..item })
        })
        .collect()
}

/// The card itself and the rows listed under it.
fn top_result(card: &Value, source: &str) -> Vec<Item> {
    // Read it as a two-row card: the same fields under other names.
    let two_row = json!({
        "title": card["title"],
        "subtitle": card["subtitle"],
        "subtitleBadges": card["subtitleBadges"],
        "navigationEndpoint": card["onTap"],
        "thumbnail": card["thumbnail"],
    });
    let head = parse::item(&two_row, source).map(|i| tidy(i, &card["subtitle"]));
    let artist = head.clone().filter(|h| h.kind == ItemKind::Artist);
    let mut under = rows(&card["contents"], source);
    // Songs under an artist's card often don't name the artist.
    if let Some(artist) = artist {
        for song in under.iter_mut().filter(|i| i.kind == ItemKind::Song && i.artist_id.is_none()) {
            song.subtitle = Some(artist.title.clone());
            song.artist_id = Some(artist.id.clone());
        }
    }
    unique(head.into_iter().chain(under).collect())
}

/// What the app shows for each kind, where that differs from the row's own text.
fn tidy(mut item: Item, subtitle: &Value) -> Item {
    let artists: Vec<&str> = parse::runs(subtitle)
        .filter(|r| parse::browse_kind(&r["navigationEndpoint"]) == Some(ItemKind::Artist))
        .filter_map(|r| r["text"].as_str())
        .collect();
    let runs: Vec<&Value> = parse::runs(subtitle).collect();
    let segments: Vec<&[&Value]> = runs.split(|r| r["text"].as_str().is_some_and(|t| t.trim() == "•")).collect();
    match item.kind {
        ItemKind::Song | ItemKind::Video => item.thumbnail = item.thumbnail.map(parse::full_frame),
        ItemKind::Artist => item.subtitle = None,
        ItemKind::Album => {
            let year = segments.iter().rev().find_map(|s| s.first()?["text"].as_str()?.trim().parse::<u16>().ok());
            let parts: Vec<String> = [(!artists.is_empty()).then(|| artists.join(", ")), year.map(|y| y.to_string())].into_iter().flatten().collect();
            item.subtitle = (!parts.is_empty()).then(|| parts.join(" · "));
            item.savable = true;
        }
        ItemKind::Playlist => {
            // The last segment counts songs or views; the one before it is the owner, linked or not.
            let unlinked = || {
                let run = segments.get(segments.len().checked_sub(2)?)?.first()?;
                run.get("navigationEndpoint").is_none().then(|| run["text"].as_str())?
            };
            item.subtitle = artists.first().copied().or_else(unlinked).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            item.id = item.id.strip_prefix("VL").map(str::to_string).unwrap_or(item.id);
            item.savable = true;
        }
        ItemKind::Podcast | ItemKind::Top => {}
    }
    item
}
