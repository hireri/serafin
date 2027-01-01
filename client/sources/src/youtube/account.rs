//! What needs the sign-in: the account, its library and history, and the writes (likes and playlists).

use super::{pages, parse, YouTube};
use crate::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Pages followed at most in one list, in case YouTube hands out tokens forever.
const MAX_PAGES: usize = 200;

/// The containers a list comes in: first pages, then continuation replies.
const LISTS: [&str; 7] = [
    "gridRenderer",
    "musicPlaylistShelfRenderer",
    "musicShelfRenderer",
    "gridContinuation",
    "musicPlaylistShelfContinuation",
    "musicShelfContinuation",
    "appendContinuationItemsAction",
];

impl YouTube {
    /// What the account played, newest first, in YouTube's own groups ("Today", "Yesterday", ...).
    pub fn history(&self) -> Result<Vec<Section>> {
        signed(self)?;
        let reply = self.browse("FEmusic_history", None)?;
        Ok(parse::find_all(&reply, "musicShelfRenderer")
            .into_iter()
            .map(|shelf| Section {
                title: parse::text(&shelf["title"]).unwrap_or_default(),
                items: parse::items(shelf, &self.config.id),
                ..Default::default()
            })
            .filter(|s| !s.items.is_empty())
            .collect())
    }
}

/// Enters a play into the account's history, as the web player does: ask for the song's tracking URL, then call it.
pub(super) fn register_playback(yt: &YouTube, id: &str) -> Result<()> {
    if !yt.signed_in() {
        return Ok(());
    }
    let mut body = json!({ "videoId": id, "contentCheckOk": true, "racyCheckOk": true, "videoCheckOk": true });
    // Without the player's signatureTimestamp the reply is UNPLAYABLE and carries no tracking URL.
    let playback = json!({ "html5Preference": "HTML5_PREF_WANTS", "signatureTimestamp": signature_timestamp(yt) });
    body["playbackContext"] = json!({ "contentPlaybackContext": playback });
    let reply = yt.post("player", body, true)?;

    let failed = || Error::Server("YouTube didn't take the play".into());
    let url = reply["playbackTracking"]["videostatsPlaybackUrl"]["baseUrl"].as_str().ok_or_else(failed)?;
    // The account's cookie goes with it, so only to YouTube.
    let ours = ["https://s.youtube.com", "https://music.youtube.com", &yt.web()]
        .iter()
        .any(|host| url.strip_prefix(*host).and_then(|u| u.strip_prefix("/api/stats/playback")).is_some_and(|u| u.is_empty() || u.starts_with('?')));
    if !ours {
        return Err(failed());
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| failed())?;
    let cpn: String = random.iter().map(|b| b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"[usize::from(b & 63)] as char).collect();
    let request = ureq::AgentBuilder::new()
        .redirects(0)
        .build()
        .get(url)
        .timeout(Duration::from_secs(15))
        .query("ver", "2")
        .query("c", "WEB_REMIX")
        .query("cpn", &cpn)
        .set("User-Agent", super::USER_AGENT)
        .set("Origin", super::ORIGIN)
        .set("Referer", "https://music.youtube.com/");
    sent(yt.signed(request).call()).map(drop)
}

/// The number in YouTube's current player script, kept for six hours.
fn signature_timestamp(yt: &YouTube) -> Option<u32> {
    let mut cached = yt.sts.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, sts)) = cached.filter(|(at, _)| at.elapsed() < Duration::from_secs(6 * 3600)) {
        return Some(sts);
    }
    let get = |path: String| yt.http.get(&format!("{}{path}", yt.web())).timeout(Duration::from_secs(15)).call().ok()?.into_string().ok();
    // `player\/1a2b3c4d`, escaped or not.
    let api = get("/iframe_api".into())?;
    let player = api.split("player").skip(1).find_map(|s| s.trim_start_matches('\\').strip_prefix('/')?.get(..8).filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit())))?;
    let script = get(format!("/s/player/{player}/player_ias.vflset/en_US/base.js"))?;
    let digits = script.split_once("signatureTimestamp:")?.1;
    let sts = digits[..digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len())].parse().ok()?;
    *cached = Some((Instant::now(), sts));
    Some(sts)
}

fn signed(yt: &YouTube) -> Result<()> {
    if yt.signed_in() {
        Ok(())
    } else {
        Err(Error::Auth)
    }
}

pub(super) fn test(yt: &YouTube) -> Result<Account> {
    if !yt.signed_in() {
        return Ok(Account::new("Not signed in"));
    }
    let reply = yt.post("account/account_menu", json!({}), true)?;
    // YouTube answers 200 with a signed-out menu for a stale cookie.
    let header = parse::find(&reply, "activeAccountHeaderRenderer").ok_or(Error::Auth)?;
    Ok(Account {
        detail: parse::text(&header["accountName"]).ok_or(Error::Auth)?,
        avatar: parse::thumbnail(&header["accountPhoto"]),
        premium: None,
    })
}

impl YouTube {
    /// The channels of the signed-in Google account. `id` is what to save as the sign-in's `dataSyncId`.
    pub fn channels(&self) -> Result<Vec<Value>> {
        signed(self)?;
        let reply = self.post("account/accounts_list", json!({}), true)?;
        let mut items = parse::find_all(&reply, "accountItem");
        items.extend(parse::find_all(&reply, "accountItemRenderer"));
        Ok(items.into_iter().filter_map(|item| account_channel(self, item)).collect())
    }
}

fn account_channel(yt: &YouTube, item: &Value) -> Option<Value> {
    let page = parse::find(item, "pageId").and_then(Value::as_str);
    let id = match page {
        Some(page) => page,
        None => parse::find(item, "datasyncIdToken")?["datasyncIdToken"].as_str()?.split("||").next()?,
    };
    // With no channel saved, requests go to the main one.
    let current = yt.login.data_sync_id.as_deref().map_or(page.is_none(), |saved| saved == id);
    Some(json!({
        "id": format!("{id}||"), "name": parse::text(&item["accountName"])?, "handle": parse::text(&item["channelHandle"]),
        "selected": current, "avatar": parse::thumbnail(&item["accountPhoto"]),
    }))
}

/// Every page of the list at `browse_id`, handing each list container to `each`.
fn walk(yt: &YouTube, browse_id: &str, mut each: impl FnMut(&Value)) -> Result<()> {
    let mut reply = yt.browse(browse_id, None)?;
    let mut seen = HashSet::new();
    for _ in 0..MAX_PAGES {
        let Some(list) = LISTS.iter().find_map(|key| parse::find(&reply, key)) else { break };
        each(list);
        let Some(token) = next_token(list).filter(|t| seen.insert(t.clone())) else { break };
        reply = yt.post("browse", json!({ "continuation": token }), true)?;
    }
    Ok(())
}

/// Looked for only where lists keep it, so a row's or a sort menu's own command is never taken for the next page.
fn next_token(list: &Value) -> Option<String> {
    parse::continuation(&list["continuations"]).or_else(|| {
        ["contents", "items", "continuationItems"]
            .iter()
            .flat_map(|key| parse::list(&list[*key]))
            .find_map(|row| parse::continuation(&row["continuationItemRenderer"]))
    })
}

pub(super) fn saved(yt: &YouTube, kind: ItemKind) -> Result<Vec<Item>> {
    signed(yt)?;
    let browse_id = match kind {
        ItemKind::Song => "FEmusic_liked_videos",
        ItemKind::Album => "FEmusic_liked_albums",
        ItemKind::Artist => "FEmusic_library_corpus_artists",
        ItemKind::Playlist => "FEmusic_liked_playlists",
        _ => return Err(Error::Unsupported),
    };
    let mut out = vec![];
    walk(yt, browse_id, |list| {
        for key in ["items", "contents", "continuationItems"] {
            for entry in parse::list(&list[key]) {
                out.extend(parse::items(entry, &yt.config.id).into_iter().next().map(|item| library_item(item, entry)));
            }
        }
    })?;
    out.retain(|i| i.kind == kind);
    Ok(out)
}

fn library_item(mut item: Item, entry: &Value) -> Item {
    let subtitle = parse::find(entry, "subtitle")
        .unwrap_or(&entry["musicResponsiveListItemRenderer"]["flexColumns"][1]["musicResponsiveListItemFlexColumnRenderer"]["text"]);
    match item.kind {
        ItemKind::Playlist => {
            item.id = bare(&item.id).to_string();
            item.subtitle = pages::owner_name(subtitle);
            let icons = |renderer: &str, icon: &str| -> Vec<&str> {
                parse::find_all(entry, renderer).iter().filter_map(|m| m[icon]["iconType"].as_str()).collect()
            };
            item.editable = icons("menuNavigationItemRenderer", "icon").contains(&"EDIT");
            item.mine = item.editable;
            item.savable = !item.editable && icons("toggleMenuServiceItemRenderer", "defaultIcon").iter().any(|i| i.starts_with("LIBRARY_") || i.starts_with("BOOKMARK"));
        }
        ItemKind::Album => {
            item.subtitle = pages::album_subtitle(subtitle);
            item.savable = true;
        }
        // Library artists link to `MPLA` + channel id: the library's view of them, not their page.
        ItemKind::Artist => {
            item.id = channel(&item.id).to_string();
            item.subtitle = None;
        }
        _ => {}
    }
    item
}

/// A playlist id as the write endpoints take it; browse ids carry a `VL`.
fn bare(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

fn channel(id: &str) -> &str {
    id.strip_prefix("MPLA").unwrap_or(id)
}

/// A change to the account. YouTube can refuse one with HTTP 200, saying so in `status`.
fn write(yt: &YouTube, endpoint: &str, body: Value) -> Result<Value> {
    signed(yt)?;
    // One write at a time, 200 ms apart, so a burst isn't taken for abuse.
    let reply = {
        let mut last = yt.last_write.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = *last {
            std::thread::sleep(Duration::from_millis(200).saturating_sub(t.elapsed()));
        }
        *last = Some(Instant::now());
        yt.post(endpoint, body, true)?
    };
    match reply["status"].as_str() {
        Some(s) if s != "STATUS_SUCCEEDED" => Err(Error::Server("YouTube Music refused the change".into())),
        _ => Ok(reply),
    }
}

fn edit(yt: &YouTube, id: &str, actions: Vec<Value>) -> Result<()> {
    write(yt, "browse/edit_playlist", json!({ "playlistId": bare(id), "actions": actions })).map(drop)
}

pub(super) fn set_favorite(yt: &YouTube, kind: ItemKind, id: &str, on: bool) -> Result<()> {
    signed(yt)?;
    let like = if on { "like/like" } else { "like/removelike" };
    let (endpoint, body) = match kind {
        ItemKind::Song | ItemKind::Video => (like, json!({ "target": { "videoId": id } })),
        ItemKind::Playlist => (like, json!({ "target": { "playlistId": bare(id) } })),
        ItemKind::Album => (like, json!({ "target": { "playlistId": album_playlist(yt, id)? } })),
        ItemKind::Podcast | ItemKind::Top => return Err(Error::Unsupported),
        ItemKind::Artist => {
            let endpoint = if on { "subscription/subscribe" } else { "subscription/unsubscribe" };
            // The web client's own params; YouTube ignores the subscription without them.
            (endpoint, json!({ "channelIds": [channel(id)], "params": "EgIIAhgA" }))
        }
    };
    write(yt, endpoint, body).map(drop)
}

/// Albums are saved through the playlist behind them, which only the album page names.
fn album_playlist(yt: &YouTube, id: &str) -> Result<String> {
    if id.starts_with("OLAK") {
        return Ok(id.to_string());
    }
    let reply = yt.browse(id, None)?;
    let canonical = parse::find(&reply, "urlCanonical").and_then(Value::as_str).and_then(|u| u.split_once("list=")).map(|(_, l)| l);
    canonical
        .or_else(|| parse::find_all(&reply, "playlistId").into_iter().filter_map(Value::as_str).find(|p| p.starts_with("OLAK")))
        .map(str::to_string)
        .ok_or_else(|| Error::Server("YouTube Music didn't say how to save this album".into()))
}

pub(super) fn create_playlist(yt: &YouTube, title: &str, description: &str, tracks: &[String]) -> Result<String> {
    let mut body = json!({ "title": title, "privacyStatus": "PRIVATE" });
    if !description.is_empty() {
        body["description"] = description.into();
    }
    let tracks = unique(tracks);
    if !tracks.is_empty() {
        body["videoIds"] = tracks.into();
    }
    let reply = write(yt, "playlist/create", body)?;
    reply["playlistId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| Error::Server("YouTube Music did not return a playlist id".into()))
}

fn unique(tracks: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    tracks.iter().map(String::as_str).filter(|t| seen.insert(*t)).collect()
}

pub(super) fn rename_playlist(yt: &YouTube, id: &str, title: &str) -> Result<()> {
    edit(yt, id, vec![json!({ "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title })])
}

pub(super) fn describe_playlist(yt: &YouTube, id: &str, text: &str) -> Result<()> {
    edit(yt, id, vec![json!({ "action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": text })])
}

pub(super) fn reorder_playlist(yt: &YouTube, id: &str, moves: &[crate::Move]) -> Result<()> {
    signed(yt)?;
    let rows = entries(yt, id)?;
    let entry = |video: &str| {
        let row = rows.iter().find(|(v, _)| v == video);
        row.and_then(|(_, e)| e.as_deref()).ok_or_else(|| Error::Server("The playlist changed in the meantime".into()))
    };
    let mut actions = vec![];
    for (song, before) in moves {
        let mut action = json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": entry(song)? });
        // Without a successor it goes last.
        if let Some(b) = before {
            action["movedSetVideoIdSuccessor"] = entry(b)?.into();
        }
        actions.push(action);
    }
    if actions.is_empty() { Ok(()) } else { edit(yt, id, actions) }
}

pub(super) fn delete_playlist(yt: &YouTube, id: &str) -> Result<()> {
    write(yt, "playlist/delete", json!({ "playlistId": bare(id) })).map(drop)
}

/// A playlist's rows as (video id, the id of that row). Removing and moving go by the row.
fn entries(yt: &YouTube, id: &str) -> Result<Vec<(String, Option<String>)>> {
    let mut out = vec![];
    let mut found = false;
    walk(yt, &format!("VL{}", bare(id)), |list| {
        found = true;
        for key in ["contents", "continuationItems"] {
            for row in parse::list(&list[key]) {
                let row = &row["musicResponsiveListItemRenderer"];
                if let Some(video) = parse::video_id(row) {
                    let entry = parse::find(row, "playlistSetVideoId").and_then(Value::as_str);
                    out.push((video.to_string(), entry.map(str::to_string)));
                }
            }
        }
    })?;
    // An unreadable page must not pass for a playlist without the songs.
    if found {
        Ok(out)
    } else {
        Err(Error::Server("Couldn't read the playlist".into()))
    }
}

pub(super) fn add_to_playlist(yt: &YouTube, id: &str, tracks: &[String], top: bool) -> Result<()> {
    if tracks.is_empty() {
        return Ok(());
    }
    // Without SKIP, one song already on the playlist has YouTube refuse the whole batch.
    edit(yt, id, tracks.iter().map(|t| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": t, "dedupeOption": "DEDUPE_OPTION_SKIP" })).collect())?;
    if !top {
        return Ok(());
    }
    // YouTube always appends: find the new rows at the tail and move each ahead of the old first one, in order.
    // ponytail: reads the whole playlist; fine for normal sizes, slow for thousands of songs.
    let all = entries(yt, id)?;
    // Nothing but the new songs: they are already at the top.
    if all.len() <= tracks.len() {
        return Ok(());
    }
    let Some(first) = &all[0].1 else { return Ok(()) };
    let moves: Vec<Value> = all[all.len() - tracks.len()..]
        .iter()
        .filter(|(video, _)| tracks.contains(video))
        .filter_map(|(_, entry)| entry.as_ref())
        .map(|entry| json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": entry, "movedSetVideoIdSuccessor": first }))
        .collect();
    if moves.is_empty() {
        return Ok(());
    }
    edit(yt, id, moves)
}

pub(super) fn remove_from_playlist(yt: &YouTube, id: &str, tracks: &[String]) -> Result<()> {
    signed(yt)?;
    if tracks.is_empty() {
        return Ok(());
    }
    let mut actions = vec![];
    for (video, entry) in entries(yt, id)?.into_iter().filter(|(video, _)| tracks.contains(video)) {
        let entry = entry.ok_or_else(|| Error::Server("YouTube Music won't let this playlist be edited".into()))?;
        actions.push(json!({ "action": "ACTION_REMOVE_VIDEO", "setVideoId": entry, "removedVideoId": video }));
    }
    if actions.is_empty() {
        return Ok(());
    }
    edit(yt, id, actions)
}

/// The thumbnail upload lives beside the API, not under it, and takes raw bytes, so [`YouTube::post`] can't send it.
fn upload(yt: &YouTube, command: &str) -> Result<ureq::Request> {
    if !yt.signed_in() {
        return Err(Error::Auth);
    }
    let host = yt.opts.api.strip_suffix("/youtubei/v1").unwrap_or(&yt.opts.api);
    Ok(yt
        .request(&format!("{host}/playlist_image_upload/playlist_custom_thumbnail"), true)
        .timeout(Duration::from_secs(60))
        .set("X-Goog-Upload-Command", command))
}

fn sent(reply: std::result::Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
    reply.map_err(|e| match e {
        ureq::Error::Status(401 | 403, _) => Error::Auth,
        ureq::Error::Status(code, _) => Error::Server(format!("YouTube Music HTTP {code}")),
        _ => Error::Unreachable,
    })
}

pub(super) fn set_image(yt: &YouTube, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()> {
    if kind != ItemKind::Playlist || !["image/jpeg", "image/png", "image/webp"].contains(&mime) {
        return Err(Error::Unsupported);
    }
    if bytes.is_empty() {
        return Err(Error::Server("The image is empty".into()));
    }
    let failed = || Error::Server("YouTube Music didn't take the image".into());
    let start = upload(yt, "start")?
        .set("X-Goog-Upload-Protocol", "resumable")
        .set("X-Goog-Upload-Header-Content-Length", &bytes.len().to_string());
    let start = sent(start.send_bytes(&[]))?;
    let upload_id = start.header("X-Goog-Upload-Id").or_else(|| start.header("X-Guploader-Uploadid")).ok_or_else(failed)?;
    let finish = upload(yt, "upload, finalize")?
        .query("upload_id", upload_id)
        .query("upload_protocol", "resumable")
        .set("X-Goog-Upload-Offset", "0")
        .set("Content-Type", mime);
    let reply: Value = serde_json::from_reader(sent(finish.send_bytes(bytes))?.into_reader()).map_err(|_| failed())?;
    let blob = reply["encryptedBlobId"].as_str().ok_or_else(failed)?;
    edit(yt, id, vec![json!({ "action": "ACTION_SET_CUSTOM_THUMBNAIL", "addedCustomThumbnail": { "playlistScottyEncryptedBlobId": blob } })])
}
