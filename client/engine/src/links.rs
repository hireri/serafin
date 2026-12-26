//! A pasted YouTube, Spotify or Apple Music link, turned into the thing it points at.

use crate::Result;
use serafin_sources::ItemKind;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Service {
    YouTube,
    Spotify,
    Apple,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub service: Service,
    pub kind: ItemKind,
    pub id: String,
    pub country: String,
}

/// What a public page says the link is.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub artists: String,
    pub seconds: Option<u32>,
}

pub fn parse(text: &str) -> Option<Link> {
    let s = text.trim();
    if let Some(rest) = s.strip_prefix("spotify:") {
        let mut parts = rest.split(':');
        return spotify(parts.next(), parts.next());
    }
    let s = s.split_once("://").map_or(s, |(_, rest)| rest).split('#').next()?;
    let (address, query) = s.split_once('?').unwrap_or((s, ""));
    let (host, path) = address.split_once('/').unwrap_or((address, ""));
    let host = host.to_ascii_lowercase();
    let host = host.split(':').next()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    let host = host.strip_prefix("m.").unwrap_or(host);
    let param = |name: &str| query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v));
    let path: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let (first, id) = (path.first().copied(), path.get(1).copied());
    match host {
        "open.spotify.com" => {
            // Localised links carry an `intl-xx` segment first.
            let p = &path[usize::from(first.is_some_and(|f| f.starts_with("intl-")))..];
            spotify(p.first().copied(), p.get(1).copied())
        }
        "music.apple.com" => apple(&path, param("i")),
        "youtu.be" => youtube(ItemKind::Song, first),
        "youtube.com" | "music.youtube.com" => match first? {
            "watch" => youtube(ItemKind::Song, param("v")),
            "shorts" | "live" | "embed" => youtube(ItemKind::Song, id),
            "playlist" => youtube(ItemKind::Playlist, param("list")),
            "channel" => youtube(ItemKind::Artist, id),
            "browse" => match id? {
                i if i.starts_with("MPRE") => youtube(ItemKind::Album, id),
                i if i.starts_with("UC") => youtube(ItemKind::Artist, id),
                i => youtube(ItemKind::Playlist, Some(i.strip_prefix("VL").unwrap_or(i))),
            },
            // A channel by name, which only YouTube can turn into its id.
            f if f.len() > 1 && f.starts_with('@') => Some(Link { service: Service::YouTube, kind: ItemKind::Artist, id: f.into(), country: "us".into() }),
            f @ ("c" | "user") => Some(Link { service: Service::YouTube, kind: ItemKind::Artist, id: format!("{f}/{}", id?), country: "us".into() }),
            _ => None,
        },
        _ => None,
    }
}

fn link(service: Service, kind: ItemKind, id: Option<&str>) -> Option<Link> {
    let id = id.filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))?;
    Some(Link { service, kind, id: id.into(), country: "us".into() })
}

fn youtube(kind: ItemKind, id: Option<&str>) -> Option<Link> {
    link(Service::YouTube, kind, id)
}

fn spotify(kind: Option<&str>, id: Option<&str>) -> Option<Link> {
    let kind = match kind? {
        "track" => ItemKind::Song,
        "album" => ItemKind::Album,
        "playlist" => ItemKind::Playlist,
        "artist" => ItemKind::Artist,
        _ => return None,
    };
    link(Service::Spotify, kind, id)
}

/// `/{country}/{type}/{slug}/{id}`; a song inside an album is the album's address plus `?i=`.
fn apple(path: &[&str], track: Option<&str>) -> Option<Link> {
    let kind = match *path.get(1)? {
        "song" => ItemKind::Song,
        "album" if track.is_none() => ItemKind::Album,
        "album" => ItemKind::Song,
        "artist" => ItemKind::Artist,
        _ => return None,
    };
    let id = track.or_else(|| path.last().copied()).filter(|i| i.bytes().all(|b| b.is_ascii_digit()));
    Some(Link { country: path[0].into(), ..link(Service::Apple, kind, id)? })
}

fn get(http: &ureq::Agent, url: &str) -> Result<String> {
    let reply = http.get(url).timeout(Duration::from_secs(15)).set("User-Agent", "Mozilla/5.0").call().map_err(|e| match e {
        ureq::Error::Status(404, _) => "Link not found".to_string(),
        ureq::Error::Status(code, _) => format!("Couldn't look up the link (HTTP {code})"),
        _ => "Couldn't reach the service to look up the link".into(),
    })?;
    reply.into_string().map_err(|_| "Couldn't read the link's page".into())
}

fn string(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn seconds(millis: &Value) -> Option<u32> {
    u32::try_from(millis.as_u64()? / 1000).ok().filter(|s| *s > 0)
}

/// Needs no account. Spotify and Apple only.
pub fn look_up(link: &Link, http: &ureq::Agent) -> Result<Named> {
    match link.service {
        Service::Apple => apple_lookup(link, http),
        Service::Spotify => embed(link, http),
        Service::YouTube => Err("YouTube links are opened directly".into()),
    }
}

/// Apple's public iTunes lookup; it has no playlists.
fn apple_lookup(link: &Link, http: &ureq::Agent) -> Result<Named> {
    let country: String = link.country.chars().filter(char::is_ascii_alphabetic).collect();
    let body = get(http, &format!("https://itunes.apple.com/lookup?id={}&country={country}", crate::enc(&link.id)))?;
    let reply: Value = serde_json::from_str(&body).map_err(|_| "Couldn't read Apple Music's reply")?;
    let r = &reply["results"][0];
    let name = match link.kind {
        ItemKind::Song => "trackName",
        ItemKind::Album => "collectionName",
        _ => "artistName",
    };
    Ok(Named {
        name: string(&r[name]).ok_or("Apple Music link not found")?,
        artists: if link.kind == ItemKind::Artist { String::new() } else { string(&r["artistName"]).unwrap_or_default() },
        seconds: seconds(&r["trackTimeMillis"]),
    })
}

/// Spotify's public embed page carries the item as JSON.
fn embed(link: &Link, http: &ureq::Agent) -> Result<Named> {
    let kind = match link.kind {
        ItemKind::Album => "album",
        ItemKind::Playlist => "playlist",
        ItemKind::Artist => "artist",
        _ => "track",
    };
    let page = get(http, &format!("https://open.spotify.com/embed/{kind}/{}", crate::enc(&link.id)))?;
    let data = page.split_once(r#"<script id="__NEXT_DATA__" type="application/json">"#).and_then(|(_, rest)| rest.split_once("</script>"));
    let data: Value = data.and_then(|(json, _)| serde_json::from_str(json).ok()).ok_or("Couldn't read Spotify's page")?;
    let e = &data["props"]["pageProps"]["state"]["data"]["entity"];
    let mut artists = e["artists"].as_array().into_iter().flatten().filter_map(|a| string(&a["name"])).collect::<Vec<_>>().join(", ");
    if artists.is_empty() && link.kind == ItemKind::Album {
        artists = string(&e["subtitle"]).unwrap_or_default();
    }
    Ok(Named { name: string(&e["name"]).ok_or("Spotify link not found")?, artists, seconds: seconds(&e["duration"]) })
}
