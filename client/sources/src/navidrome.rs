//! Navidrome, or any OpenSubsonic server: Subsonic API 1.16.1 with token auth.

use crate::*;
use md5::{Digest, Md5};
use serde_json::Value;
use std::io::BufReader;
use std::sync::OnceLock;

/// Subsonic has no starred playlist; this virtual one lists the starred songs.
const STARRED: &str = "starred";

pub struct Navidrome {
    config: Config,
    base: String,
    http: ureq::Agent,
    /// OpenSubsonic `playbackReport` (Navidrome 0.62+), once the server has answered.
    playback_report: OnceLock<bool>,
}

pub(crate) fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Never keeps ureq's own message: it quotes the URL, token included.
pub(crate) fn net(e: ureq::Error) -> Error {
    match e.kind() {
        ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => Error::BadUrl,
        _ => Error::Unreachable,
    }
}

pub(crate) fn str_of(o: &Value, k: &str) -> Option<String> {
    o[k].as_str().map(str::to_string)
}
pub(crate) fn num(o: &Value, k: &str) -> Option<u32> {
    o[k].as_u64().and_then(|n| n.try_into().ok())
}
pub(crate) fn list(o: &Value) -> impl Iterator<Item = &Value> {
    o.as_array().into_iter().flatten()
}

fn artists_of(o: &Value) -> Vec<String> {
    let all: Vec<String> = list(&o["artists"]).filter_map(|a| str_of(a, "name")).collect();
    if all.is_empty() {
        str_of(o, "artist").into_iter().collect()
    } else {
        all
    }
}

fn artist_ids_of(o: &Value) -> Vec<String> {
    list(&o["artists"]).filter(|a| str_of(a, "name").is_some()).map(|a| str_of(a, "id").unwrap_or_default()).collect()
}

fn starred_item() -> Item {
    Item { kind: ItemKind::Playlist, id: STARRED.into(), title: "Starred songs".into(), ..Default::default() }
}

pub(crate) fn timestamp(ms: u64) -> String {
    format!("{:02}:{:02}.{:02}", ms / 60_000, ms / 1000 % 60, ms / 10 % 100)
}

impl Navidrome {
    pub fn new(config: Config, http: ureq::Agent) -> Self {
        let base = config.url.as_deref().unwrap_or_default().trim().trim_end_matches('/').to_string();
        Self { config, base, http, playback_report: OnceLock::new() }
    }

    fn url(&self, method: &str, params: &[(&str, &str)]) -> String {
        let mut salt = [0u8; 8];
        getrandom::fill(&mut salt).expect("system randomness");
        let salt = hex(&salt);
        let token = hex(&Md5::digest(format!("{}{salt}", self.config.secret.as_deref().unwrap_or_default())));
        let auth = [("u", self.config.username.as_deref().unwrap_or_default()), ("t", &token), ("s", &salt), ("v", "1.16.1"), ("c", "serafin"), ("f", "json")];
        let query: Vec<String> = auth.iter().chain(params).map(|(k, v)| format!("{k}={}", enc(v))).collect();
        format!("{}/rest/{method}.view?{}", self.base, query.join("&"))
    }

    fn call(&self, method: &str, params: &[(&str, &str)]) -> Result<Value> {
        let response = match self.http.get(&self.url(method, params)).timeout(std::time::Duration::from_secs(20)).call() {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(net(e)),
        };
        // Not `into_json`: that stops at 10 MB, which a big library's starred list can pass.
        let mut body: Value = serde_json::from_reader(BufReader::new(response.into_reader())).map_err(|_| Error::Server("Not a Subsonic server".into()))?;
        let r = body["subsonic-response"].take();
        if !r.is_object() {
            return Err(Error::Server("Not a Subsonic server".into()));
        }
        if r["status"] == "failed" {
            return Err(match r["error"]["code"].as_u64() {
                Some(40 | 41) => Error::Auth,
                _ => Error::Server(str_of(&r["error"], "message").unwrap_or_else(|| "Request failed".into())),
            });
        }
        Ok(r)
    }

    /// `method` with one `key` parameter per value, after `first`.
    fn call_many(&self, method: &str, first: (&str, &str), key: &str, values: &[String]) -> Result<Value> {
        let mut params = vec![first];
        params.extend(values.iter().map(|v| (key, v.as_str())));
        self.call(method, &params)
    }

    fn cover(&self, o: &Value) -> Option<String> {
        o["coverArt"].as_str().map(|id| self.url("getCoverArt", &[("id", id), ("size", "300")]))
    }

    fn track(&self, o: &Value) -> Track {
        Track {
            id: str_of(o, "id").unwrap_or_default(),
            title: str_of(o, "title").unwrap_or_default(),
            artists: artists_of(o),
            artist_ids: artist_ids_of(o),
            album: str_of(o, "album"),
            duration_sec: num(o, "duration"),
            thumbnail: self.cover(o),
            source: self.config.id.clone(),
            artist_id: str_of(o, "artistId"),
            album_id: str_of(o, "albumId"),
            liked: o["starred"].is_string(),
            ..Default::default()
        }
    }

    fn item(&self, kind: ItemKind, o: &Value) -> Item {
        let base = Item { kind, id: str_of(o, "id").unwrap_or_default(), thumbnail: self.cover(o), source: Some(self.config.id.clone()), ..Default::default() };
        match kind {
            ItemKind::Album => {
                let by: Vec<String> = str_of(o, "artist").into_iter().chain(num(o, "year").map(|y| y.to_string())).collect();
                Item {
                    title: str_of(o, "name").or_else(|| str_of(o, "title")).unwrap_or_default(),
                    subtitle: (!by.is_empty()).then(|| by.join(" · ")),
                    artist_id: str_of(o, "artistId"),
                    savable: true,
                    saved: Some(o["starred"].is_string()),
                    ..base
                }
            }
            ItemKind::Artist => Item {
                title: str_of(o, "name").unwrap_or_default(),
                subtitle: num(o, "albumCount").map(|n| format!("{n} albums")),
                saved: Some(o["starred"].is_string()),
                ..base
            },
            ItemKind::Playlist => Item {
                title: str_of(o, "name").unwrap_or_default(),
                subtitle: num(o, "songCount").map(|n| format!("{n} songs")),
                // Only the owner edits a playlist (an admin could too, but the server will say so).
                editable: o["owner"].as_str().is_none_or(|w| w.eq_ignore_ascii_case(self.config.username.as_deref().unwrap_or_default())),
                ..base
            },
            _ => {
                let artists = artists_of(o).join(", ");
                Item {
                    title: str_of(o, "title").unwrap_or_default(),
                    subtitle: (!artists.is_empty()).then_some(artists),
                    duration_sec: num(o, "duration"),
                    artist_id: str_of(o, "artistId"),
                    artist_ids: artist_ids_of(o),
                    album: str_of(o, "album"),
                    album_id: str_of(o, "albumId"),
                    ..base
                }
            }
        }
    }

    fn items(&self, kind: ItemKind, o: &Value) -> Vec<Item> {
        list(o).map(|o| self.item(kind, o)).collect()
    }

    fn tracks(&self, o: &Value) -> Vec<Track> {
        list(o).map(|o| self.track(o)).collect()
    }

    // ponytail: capped at 5000 albums (10 requests); page lazily if a library is bigger
    fn albums(&self, order: &str, max: usize) -> Result<Vec<Item>> {
        let mut out = vec![];
        while out.len() < max {
            let size = (max - out.len()).min(500).to_string();
            let r = self.call("getAlbumList2", &[("type", order), ("size", &size), ("offset", &out.len().to_string())])?;
            let page = self.items(ItemKind::Album, &r["albumList2"]["album"]);
            let n = page.len();
            out.extend(page);
            if n < 500 {
                break;
            }
        }
        Ok(out)
    }

    fn entries(&self, playlist: &str) -> Result<Vec<String>> {
        let r = self.call("getPlaylist", &[("id", playlist)])?;
        Ok(list(&r["playlist"]["entry"]).map(|e| str_of(e, "id").unwrap_or_default()).collect())
    }

    fn has_playback_report(&self) -> Result<bool> {
        if let Some(&known) = self.playback_report.get() {
            return Ok(known);
        }
        let has = match self.call("getOpenSubsonicExtensions", &[]) {
            Ok(r) => list(&r["openSubsonicExtensions"]).any(|e| e["name"] == "playbackReport"),
            // An older server says it has no such method; a network failure is worth asking again.
            Err(Error::Server(_)) => false,
            Err(e) => return Err(e),
        };
        Ok(*self.playback_report.get_or_init(|| has))
    }
}

impl Source for Navidrome {
    fn test(&self) -> Result<Account> {
        let r = self.call("ping", &[])?;
        let mut name = str_of(&r, "type").unwrap_or_else(|| "Subsonic".into());
        if let Some(first) = name.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        Ok(Account::new(str_of(&r, "serverVersion").map(|v| format!("{name} {v}")).unwrap_or(name)))
    }

    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let key = match kind {
            ItemKind::Playlist if page > 0 => return Ok(vec![]),
            ItemKind::Playlist => {
                let r = self.call("getPlaylists", &[])?;
                let q = query.to_lowercase();
                let mut all = self.items(kind, &r["playlists"]["playlist"]);
                all.retain(|p| p.title.to_lowercase().contains(&q));
                return Ok(all);
            }
            ItemKind::Song => "song",
            ItemKind::Album => "album",
            ItemKind::Artist => "artist",
            _ => return Ok(vec![]),
        };
        let count = |k| if k == kind { "50" } else { "0" };
        let offset = (page * 50).to_string();
        let r = self.call(
            "search3",
            &[
                ("query", query),
                ("songCount", count(ItemKind::Song)),
                ("albumCount", count(ItemKind::Album)),
                ("artistCount", count(ItemKind::Artist)),
                ("songOffset", &offset),
                ("albumOffset", &offset),
                ("artistOffset", &offset),
            ],
        )?;
        Ok(self.items(kind, &r["searchResult3"][key]))
    }

    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        match kind {
            ItemKind::Album => {
                let a = &self.call("getAlbum", &[("id", id)])?["album"];
                Ok(Page { item: self.item(kind, a), tracks: self.tracks(&a["song"]), ..Default::default() })
            }
            ItemKind::Artist => {
                let a = &self.call("getArtist", &[("id", id)])?["artist"];
                let mut albums: Vec<&Value> = list(&a["album"]).collect();
                albums.sort_by_cached_key(|o| (std::cmp::Reverse(num(o, "year").unwrap_or(0)), str_of(o, "name").unwrap_or_default().to_lowercase()));
                let items: Vec<Item> = albums.into_iter().map(|o| self.item(ItemKind::Album, o)).collect();
                let sections = if items.is_empty() { vec![] } else { vec![Section { title: "Albums".into(), items, ..Default::default() }] };
                Ok(Page { item: self.item(kind, a), sections, channel_id: Some(id.into()), subscribed: a["starred"].is_string(), ..Default::default() })
            }
            ItemKind::Playlist if id == STARRED => {
                let r = self.call("getStarred2", &[])?;
                Ok(Page { item: starred_item(), tracks: self.tracks(&r["starred2"]["song"]), ..Default::default() })
            }
            ItemKind::Playlist => {
                let p = &self.call("getPlaylist", &[("id", id)])?["playlist"];
                let mut item = self.item(kind, p);
                item.author = str_of(p, "owner");
                item.author_avatar = item.author.as_ref().map(|o| self.url("getAvatar", &[("username", o)]));
                Ok(Page { item, description: str_of(p, "comment"), tracks: self.tracks(&p["entry"]), ..Default::default() })
            }
            _ => Err(Error::Unsupported),
        }
    }

    fn stream(&self, id: &str) -> Result<Playback> {
        let s = &self.call("getSong", &[("id", id)])?["song"];
        Ok(Playback::Http(HttpStream {
            url: self.url("stream", &[("id", id), ("format", "raw")]),
            mime: str_of(s, "contentType").unwrap_or_else(|| "audio/mpeg".into()),
            duration_sec: num(s, "duration"),
            bitrate: num(s, "bitRate").map(|b| b.saturating_mul(1000)),
            loudness_lufs: s["replayGain"]["trackGain"].as_f64().map(|g| -18.0 - g),
            ..Default::default()
        }))
    }

    fn home(&self) -> Result<Vec<Section>> {
        let shelves = [("Recently added", "recent", "newest"), ("Most played", "played", "frequent"), ("Recently played", "continue", "recent"), ("Random albums", "mixes", "random")];
        // One shelf failing must not take the others with it.
        Ok(shelves
            .into_iter()
            .filter_map(|(title, shelf, order)| {
                let items = self.albums(order, 20).ok()?;
                (!items.is_empty()).then(|| Section { title: title.into(), items, shelf: Some(shelf.into()), source: Some(self.config.id.clone()) })
            })
            .collect())
    }

    fn library(&self) -> Option<&dyn Library> {
        Some(self)
    }

    fn favorites(&self) -> Option<&dyn Favorites> {
        Some(self)
    }
    fn playlists(&self) -> Option<&dyn Playlists> {
        Some(self)
    }
    fn radio(&self) -> Option<&dyn Radio> {
        Some(self)
    }
    fn images(&self) -> Option<&dyn Images> {
        Some(self)
    }
    fn lyrics(&self) -> Option<&dyn Lyrics> {
        Some(self)
    }
    fn reporter(&self) -> Option<&dyn Reporter> {
        Some(self)
    }
}

impl Library for Navidrome {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>> {
        Ok(match kind {
            ItemKind::Song => self.items(kind, &self.call("getStarred2", &[])?["starred2"]["song"]),
            ItemKind::Album => self.albums("alphabeticalByName", 5000)?,
            ItemKind::Artist => list(&self.call("getArtists", &[])?["artists"]["index"]).flat_map(|i| self.items(kind, &i["artist"])).collect(),
            ItemKind::Playlist => {
                let mut all = vec![starred_item()];
                all.extend(self.items(kind, &self.call("getPlaylists", &[])?["playlists"]["playlist"]));
                all
            }
            _ => vec![],
        })
    }
}

impl Favorites for Navidrome {
    fn liked_id(&self) -> &str {
        STARRED
    }

    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()> {
        let key = match kind {
            ItemKind::Song => "id",
            ItemKind::Album => "albumId",
            ItemKind::Artist => "artistId",
            _ => return Err(Error::Unsupported),
        };
        self.call(if on { "star" } else { "unstar" }, &[(key, id)]).map(drop)
    }
}

impl Playlists for Navidrome {
    fn create(&self, title: &str, description: &str, tracks: &[String]) -> Result<String> {
        let r = self.call_many("createPlaylist", ("name", title), "songId", tracks)?;
        let id = str_of(&r["playlist"], "id").ok_or_else(|| Error::Server("Navidrome returned no playlist id".into()))?;
        if !description.is_empty() {
            // Best effort: the playlist exists either way.
            let _ = self.call("updatePlaylist", &[("playlistId", &id), ("comment", description)]);
        }
        Ok(id)
    }

    fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.call("updatePlaylist", &[("playlistId", id), ("name", title)]).map(drop)
    }

    fn delete(&self, id: &str) -> Result<()> {
        self.call("deletePlaylist", &[("id", id)]).map(drop)
    }

    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()> {
        if !top {
            return self.call_many("updatePlaylist", ("playlistId", id), "songIdToAdd", tracks).map(drop);
        }
        // Subsonic only appends, so rewrite it: createPlaylist with an existing id replaces its songs.
        let all: Vec<String> = tracks.iter().cloned().chain(self.entries(id)?).collect();
        self.call_many("createPlaylist", ("playlistId", id), "songId", &all).map(drop)
    }

    fn remove(&self, id: &str, tracks: &[String]) -> Result<()> {
        // Subsonic removes by position in the playlist.
        let at: Vec<String> = self.entries(id)?.iter().enumerate().filter(|(_, e)| tracks.contains(e)).map(|(i, _)| i.to_string()).collect();
        if at.is_empty() {
            return Ok(());
        }
        self.call_many("updatePlaylist", ("playlistId", id), "songIndexToRemove", &at).map(drop)
    }

    fn describe(&self, id: &str, text: &str) -> Result<()> {
        self.call("updatePlaylist", &[("playlistId", id), ("comment", text)]).map(drop)
    }

    fn reorder(&self, id: &str, moves: &[crate::Move]) -> Result<()> {
        // Rewritten whole, as in `add` to the top.
        let mut all = self.entries(id)?;
        if moves.iter().filter(|m| crate::shift(&mut all, m, |t, id| t == id).is_some()).count() == 0 {
            return Ok(());
        }
        self.call_many("createPlaylist", ("playlistId", id), "songId", &all).map(drop)
    }
}

impl Images for Navidrome {
    /// Navidrome's own API, not Subsonic's: log in for a token, then post the image as a form.
    fn set_image(&self, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()> {
        if kind != ItemKind::Playlist {
            return Err(Error::Unsupported);
        }
        let refused = || Error::Server("Navidrome refused the login for the image upload".into());
        let login = serde_json::json!({ "username": self.config.username, "password": self.config.secret });
        let response = self.http.post(&format!("{}/auth/login", self.base)).set("Content-Type", "application/json").send_string(&login.to_string());
        let token = match response {
            Ok(r) => r.into_json::<Value>().ok().and_then(|v| str_of(&v, "token")).ok_or_else(refused)?,
            Err(ureq::Error::Status(..)) => return Err(refused()),
            Err(e) => return Err(net(e)),
        };
        let boundary = "serafin-image-7f3a9c41d2";
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"cover\"\r\nContent-Type: {mime}\r\n\r\n").into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        match self
            .http
            .post(&format!("{}/api/playlist/{}/image", self.base, enc(id)))
            .set("X-ND-Authorization", &format!("Bearer {token}"))
            .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send_bytes(&body)
        {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(code, _)) => Err(Error::Server(format!("Navidrome refused the image (HTTP {code}); playlist images need a recent Navidrome"))),
            Err(e) => Err(net(e)),
        }
    }
}

impl Radio for Navidrome {
    fn seeded(&self, _kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
        // `getSimilarSongs` takes any id; starred is not a playlist on the server.
        if id == STARRED {
            return Ok(None);
        }
        let r = self.call("getSimilarSongs", &[("id", id), ("count", "50")])?;
        Ok(Some(self.tracks(&r["similarSongs"]["song"])))
    }

    fn random(&self) -> Result<Vec<Track>> {
        let r = self.call("getRandomSongs", &[("size", "50")])?;
        Ok(self.tracks(&r["randomSongs"]["song"]))
    }
}

impl Lyrics for Navidrome {
    fn lyrics(&self, id: &str, _cover: Option<&str>) -> Option<String> {
        let r = self.call("getLyricsBySongId", &[("id", id)]).ok()?;
        let s = &r["lyricsList"]["structuredLyrics"][0];
        let synced = s["synced"] == true;
        let text: Vec<String> = list(&s["line"])
            .map(|l| {
                let at = l["start"].as_u64().filter(|_| synced).map(|ms| format!("[{}]", timestamp(ms))).unwrap_or_default();
                at + l["value"].as_str().unwrap_or_default()
            })
            .collect();
        let text = text.join("\n");
        (!text.trim().is_empty()).then_some(text)
    }
}

/// The server counts a play on `scrobble` submission=true at the finish, never from `reportPlayback` (ignoreScrobble), so a
/// crash before the stop can't lose it and nothing counts twice. Without `playbackReport` there is no pause or stop:
/// now-playing just expires.
impl Reporter for Navidrome {
    fn report(&self, id: &str, event: Play) -> Result<()> {
        if let Play::Finish { at, .. } = event {
            let at = at.to_string();
            let mut params = vec![("id", id), ("submission", "true")];
            if at != "0" {
                params.push(("time", &at));
            }
            return self.call("scrobble", &params).map(drop);
        }
        let playback = |state: &str, pos: f64| {
            let ms = ((pos * 1000.0) as u64).to_string();
            self.call("reportPlayback", &[("mediaId", id), ("mediaType", "song"), ("positionMs", &ms), ("state", state), ("ignoreScrobble", "true")]).map(drop)
        };
        let rich = self.has_playback_report()?;
        let (pos, paused) = match event {
            Play::Start { pos } => (pos, false),
            Play::Progress { pos, paused } => (pos, paused),
            Play::Stop { pos } => return if rich { playback("stopped", pos) } else { Ok(()) },
            Play::Finish { .. } => return Ok(()),
        };
        if rich {
            if matches!(event, Play::Start { .. }) {
                playback("starting", pos)?;
            }
            playback(if paused { "paused" } else { "playing" }, pos)
        } else if paused {
            Ok(())
        } else {
            self.call("scrobble", &[("id", id), ("submission", "false"), ("position", &(pos as u64).to_string())]).map(drop)
        }
    }
}
