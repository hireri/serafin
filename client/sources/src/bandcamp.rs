//! Bandcamp through its public web endpoints (no key, no account). Raw ids are the base64url of the track, album or artist
//! page URL, so lookups need no state. Streams are the 128 kbps progressive mp3 Bandcamp embeds in every public page.

use crate::*;
use serde_json::{json, Value};
use std::time::Duration;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

pub struct Bandcamp {
    config: Config,
    base: String,
    http: ureq::Agent,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn enc(url: &str) -> String {
    let mut out = String::new();
    for c in url.trim_end_matches('/').as_bytes().chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        out.extend((0..=c.len()).map(|i| B64[(n >> (18 - 6 * i)) as usize & 63] as char));
    }
    out
}

fn dec(id: &str) -> Result<String> {
    let (mut bytes, mut n, mut bits) = (vec![], 0u32, 0);
    let url = id.trim_end_matches('=').bytes().try_for_each(|c| {
        n = n << 6 | B64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((n >> bits) as u8);
        }
        Some(())
    });
    url.and_then(|_| String::from_utf8(bytes).ok())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .ok_or_else(|| Error::Server("Bad Bandcamp id".into()))
}

/// The text between the first `start` and the following `end`.
fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    Some(s.split_once(start)?.1.split_once(end)?.0)
}

fn unescape(s: &str) -> String {
    [("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")]
        .iter()
        .fold(s.to_string(), |s, (from, to)| s.replace(from, to))
}

fn origin(url: &str) -> &str {
    let host = url.find("://").map_or(0, |i| i + 3);
    url[host..].find(['/', '?', '#']).map_or(url, |i| &url[..host + i])
}

/// An `href` on the artist page at `root`.
fn join(root: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.into()
    } else if href.starts_with("//") {
        format!("{}{href}", root.split_once("//").map_or("", |s| s.0))
    } else if href.starts_with('/') {
        format!("{}{href}", origin(root))
    } else {
        format!("{root}/{href}")
    }
}

fn str_of(o: &Value, k: &str) -> Option<String> {
    o[k].as_str().map(str::to_string)
}
fn list(o: &Value) -> impl Iterator<Item = &Value> {
    o.as_array().into_iter().flatten()
}

fn art(o: &Value) -> Option<String> {
    o["art_id"].as_u64().map(|id| format!("https://f4.bcbits.com/img/a{id}_10.jpg"))
}

/// The full size version of a grid thumbnail (`..._2.jpg` to `..._10.jpg`).
fn up(src: &str) -> String {
    match src.strip_suffix(".jpg").and_then(|s| s.rsplit_once('_')) {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => format!("{head}_10.jpg"),
        _ => src.into(),
    }
}

/// The releases in an artist page's music grid.
fn grid(html: &str) -> impl Iterator<Item = (ItemKind, &str)> {
    html.split("<li data-item-id=\"").skip(1).filter_map(|li| {
        let kind = if li.starts_with("album-") {
            ItemKind::Album
        } else if li.starts_with("track-") {
            ItemKind::Song
        } else {
            return None;
        };
        Some((kind, li.split_once("</li>")?.0))
    })
}

/// Never keeps ureq's own message: it quotes the URL.
fn net(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(code, _) => Error::Server(format!("Bandcamp HTTP {code}")),
        e => match e.kind() {
            ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => Error::BadUrl,
            _ => Error::Unreachable,
        },
    }
}

impl Bandcamp {
    /// `config.url` replaces bandcamp.com (for tests).
    pub fn new(config: Config, http: ureq::Agent) -> Self {
        let base = config.url.as_deref().unwrap_or("https://bandcamp.com").trim_end_matches('/').to_string();
        Self { config, base, http }
    }

    fn send(&self, url: &str, body: Option<&Value>) -> Result<String> {
        let method = if body.is_some() { "POST" } else { "GET" };
        let request = self.http.request(method, url).set("User-Agent", USER_AGENT).timeout(Duration::from_secs(30));
        let response = match body {
            Some(b) => request.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => request.call(),
        };
        response.map_err(net)?.into_string().map_err(|_| Error::Unreachable)
    }

    fn json(&self, url: &str, body: Option<&Value>) -> Result<Value> {
        serde_json::from_str(&self.send(url, body)?).map_err(|_| Error::Server("Unreadable Bandcamp response".into()))
    }

    /// The page's `data-tralbum` JSON.
    fn tralbum(&self, url: &str) -> Result<Value> {
        let html = self.send(url, None)?;
        let raw = between(&html, "data-tralbum=\"", "\"").ok_or_else(|| Error::Server("Not a Bandcamp track or album page".into()))?;
        serde_json::from_str(&unescape(raw)).map_err(|_| Error::Server("Unreadable Bandcamp page data".into()))
    }

    fn item(&self, kind: ItemKind, url: &str, title: String) -> Item {
        Item { kind, id: enc(url), title, source: Some(self.config.id.clone()), ..Default::default() }
    }

    fn search_item(&self, o: &Value) -> Option<Item> {
        let kind = match o["type"].as_str()? {
            "t" => ItemKind::Song,
            "a" => ItemKind::Album,
            "b" => ItemKind::Artist,
            _ => return None,
        };
        let artist = kind == ItemKind::Artist;
        let url = o[if artist { "item_url_root" } else { "item_url_path" }].as_str()?;
        Some(Item {
            subtitle: str_of(o, if artist { "genre_name" } else { "band_name" }),
            thumbnail: art(o),
            artist_id: if artist { None } else { o["item_url_root"].as_str().map(enc) },
            album: if kind == ItemKind::Song { str_of(o, "album_name") } else { None },
            ..self.item(kind, url, str_of(o, "name")?)
        })
    }

    fn discover_item(&self, o: &Value) -> Option<Item> {
        let h = &o["url_hints"];
        let root = match h["custom_domain"].as_str() {
            Some(d) => format!("https://{d}"),
            None => format!("https://{}.bandcamp.com", h["subdomain"].as_str()?),
        };
        let (kind, path) = if o["type"] == "t" { (ItemKind::Song, "track") } else { (ItemKind::Album, "album") };
        let url = format!("{root}/{path}/{}", h["slug"].as_str()?);
        Some(Item { subtitle: str_of(o, "secondary_text"), thumbnail: art(o), artist_id: Some(enc(&root)), ..self.item(kind, &url, str_of(o, "primary_text")?) })
    }

    fn album(&self, id: &str) -> Result<Page> {
        let url = dec(id)?;
        let d = self.tralbum(&url)?;
        let title = str_of(&d["current"], "title")
            .or_else(|| str_of(&d["trackinfo"][0], "title"))
            .ok_or_else(|| Error::Server("Bandcamp page has no title".into()))?;
        let artist = str_of(&d, "artist");
        let root = origin(&url);
        let thumbnail = art(&d);
        let tracks = list(&d["trackinfo"])
            .filter_map(|t| {
                let track_id = t["title_link"].as_str().map(|l| enc(&format!("{root}{l}"))).unwrap_or_else(|| id.to_string());
                Some(Track {
                    id: track_id,
                    title: str_of(t, "title")?,
                    artists: str_of(t, "artist").or_else(|| artist.clone()).into_iter().collect(),
                    album: Some(title.clone()),
                    duration_sec: t["duration"].as_f64().map(|d| d as u32),
                    thumbnail: thumbnail.clone(),
                    source: self.config.id.clone(),
                    artist_id: Some(enc(root)),
                    album_id: Some(id.into()),
                    ..Default::default()
                })
            })
            .collect();
        let item = Item { id: id.into(), subtitle: artist, thumbnail, artist_id: Some(enc(root)), ..self.item(ItemKind::Album, &url, title) };
        Ok(Page { item, description: str_of(&d["current"], "about"), tracks, ..Default::default() })
    }

    fn artist(&self, id: &str) -> Result<Page> {
        let root = dec(id)?;
        let mut html = self.send(&format!("{root}/music"), None)?;
        // An artist with a single release has no grid at /music.
        if grid(&html).next().is_none() {
            html = self.send(&root, None)?;
        }
        let name = between(&html, "og:title\" content=\"", "\"")
            .or_else(|| between(&html, "<title>", "<").map(|t| t.strip_prefix("Music | ").unwrap_or(t).trim()))
            .map_or_else(|| "Bandcamp artist".into(), unescape);
        let items: Vec<Item> = grid(&html)
            .filter_map(|(kind, li)| {
                let href = between(li, "<a href=\"", "\"")?;
                let title = unescape(between(li, "class=\"title\">", "<")?.trim());
                // Lazy-loaded covers keep a placeholder in `src` and the real one in `data-original`.
                let img = between(li, "<img", ">").and_then(|tag| between(tag, "data-original=\"", "\"").or_else(|| between(tag, "src=\"", "\"")));
                Some(Item { subtitle: Some(name.clone()), thumbnail: img.map(up), artist_id: Some(id.into()), ..self.item(kind, &join(&root, href), title) })
            })
            .collect();
        let thumbnail = items.iter().find_map(|i| i.thumbnail.clone());
        let item = Item { id: id.into(), thumbnail, ..self.item(ItemKind::Artist, &root, name) };
        let sections = if items.is_empty() { vec![] } else { vec![Section { title: "Discography".into(), items, source: Some(self.config.id.clone()), ..Default::default() }] };
        Ok(Page { item, sections, ..Default::default() })
    }
}

impl Source for Bandcamp {
    fn is_catalog(&self) -> bool {
        true
    }

    fn test(&self) -> Result<Account> {
        self.search("a", ItemKind::Song, 0)?;
        Ok(Account::new("Public catalogue (search and streaming only)"))
    }

    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let filter = match kind {
            ItemKind::Song => "t",
            ItemKind::Album => "a",
            ItemKind::Artist => "b",
            _ => return Ok(vec![]),
        };
        if page > 0 {
            return Ok(vec![]);
        }
        let body = json!({ "search_text": query, "search_filter": filter, "full_page": false, "fan_id": null });
        let r = self.json(&format!("{}/api/bcsearch_public_api/1/autocomplete_elastic", self.base), Some(&body))?;
        Ok(list(&r["auto"]["results"]).filter_map(|o| self.search_item(o)).collect())
    }

    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        match kind {
            ItemKind::Album => self.album(id),
            ItemKind::Artist => self.artist(id),
            _ => Err(Error::Unsupported),
        }
    }

    /// Bandcamp artists list both albums and standalone tracks in their music grid; include both in releases.
    fn releases(&self, artist: &str) -> Result<Vec<Page>> {
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .artist(artist)?
            .sections
            .into_iter()
            .flat_map(|s| s.items)
            .filter(|i| matches!(i.kind, ItemKind::Album | ItemKind::Song) && seen.insert(i.id.clone()))
            .map(|mut item| {
                let kind = if item.kind == ItemKind::Song { "Single" } else { "Album" };
                item.kind = ItemKind::Album;
                item.release_kind = Some(kind.into());
                Page { item, ..Default::default() }
            })
            .collect())
    }

    fn stream(&self, id: &str) -> Result<Playback> {
        let page = self.tralbum(&dec(id)?)?;
        let t = &page["trackinfo"][0];
        if !t.is_object() {
            return Err(Error::Server("Bandcamp page has no track".into()));
        }
        match t["file"]["mp3-128"].as_str() {
            Some(url) if page["is_preorder"] != true && t["unreleased_track"] != true => Ok(Playback::Http(HttpStream {
                url: url.into(),
                mime: "audio/mpeg".into(),
                expires_in_secs: Some(3600),
                duration_sec: t["duration"].as_f64().map(|d| d as u32),
                bitrate: Some(128_000),
                ..Default::default()
            })),
            _ => Err(Error::Server(format!(
                "\"{}\" is not streamable on Bandcamp (unreleased, pre-order or not available for streaming)",
                t["title"].as_str().unwrap_or("This track")
            ))),
        }
    }

    fn home(&self) -> Result<Vec<Section>> {
        // One shelf failing must not take the other with it.
        Ok([("Popular", "top"), ("New releases", "new")]
            .into_iter()
            .filter_map(|(title, sort)| {
                // ponytail: first page only (p=0); the endpoint paginates with p=1,2,...
                let r = self.json(&format!("{}/api/discover/3/get_web?g=all&s={sort}&p=0&gn=0&f=all&w=0", self.base), None).ok()?;
                let items: Vec<Item> = list(&r["items"]).filter_map(|o| self.discover_item(o)).collect();
                (!items.is_empty()).then(|| Section { title: title.into(), items, shelf: Some("discover".into()), source: Some(self.config.id.clone()) })
            })
            .collect())
    }
}
