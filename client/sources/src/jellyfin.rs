//! Jellyfin (10.9 or newer for playlist edits).

use crate::navidrome::{enc, list, net, num, str_of, timestamp};
use crate::*;
use serde_json::{json, Value};
use std::io::BufReader;
use std::sync::Mutex;
use std::time::Duration;

/// Jellyfin has no favorites playlist; this virtual one lists the favorited songs. Real ids are 32 hex chars, so no clash.
const FAVORITES: &str = "favorites";
const TICKS_PER_SEC: u64 = 10_000_000;
const MAX_IDS: usize = 500;
const TIMEOUT: Duration = Duration::from_secs(30);
/// For SyncPlay, whose threads must not linger on a silent server.
const QUICK: Duration = Duration::from_secs(4);

#[derive(Clone)]
struct Session {
    token: String,
    user: String,
}

pub struct Jellyfin {
    config: Config,
    base: String,
    http: ureq::Agent,
    session: Mutex<Option<Session>>,
}

/// Content type and body.
type Body<'a> = Option<(&'a str, String)>;

fn json_body(v: Value) -> Body<'static> {
    Some(("application/json", v.to_string()))
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn refusal(code: u16) -> Error {
    match code {
        401 => Error::Auth,
        403 => Error::Server("Your Jellyfin account isn't allowed to do that".into()),
        404 => Error::Server("Jellyfin doesn't have that item, or this server is too old to support it (10.9 or newer is needed for playlist edits)".into()),
        _ => Error::Server(format!("Jellyfin request failed (HTTP {code})")),
    }
}

/// An empty or non-JSON body is `Null`.
fn parse(r: ureq::Response) -> Result<Value> {
    match serde_json::from_reader(BufReader::new(r.into_reader())) {
        Ok(v) => Ok(v),
        Err(e) if e.is_io() => Err(Error::Unreachable),
        Err(_) => Ok(Value::Null),
    }
}

fn is_favorite(o: &Value) -> bool {
    o["UserData"]["IsFavorite"] == true
}

fn seconds(o: &Value) -> Option<u32> {
    o["RunTimeTicks"].as_u64().and_then(|t| (t / TICKS_PER_SEC).try_into().ok())
}

fn artist_name(o: &Value) -> Option<String> {
    o["Artists"][0].as_str().map(str::to_string).or_else(|| str_of(o, "AlbumArtist"))
}

fn artist_id(o: &Value) -> Option<String> {
    str_of(&o["ArtistItems"][0], "Id").or_else(|| str_of(&o["AlbumArtists"][0], "Id"))
}

fn favorites_item() -> Item {
    Item { kind: ItemKind::Playlist, id: FAVORITES.into(), title: "Favorites".into(), ..Default::default() }
}

/// The album of a track, built from the track's own fields so a shelf needs no request per album.
fn album_of(t: &Value) -> Option<Value> {
    let id = t.get("AlbumId")?;
    let mut album = json!({ "Type": "MusicAlbum", "Id": id, "Name": t["Album"] });
    for key in ["AlbumArtist", "AlbumArtists", "ProductionYear"] {
        album[key] = t[key].clone();
    }
    if let Some(tag) = t.get("AlbumPrimaryImageTag") {
        album["ImageTags"] = json!({ "Primary": tag });
    }
    Some(album)
}

impl Jellyfin {
    pub fn new(config: Config, http: ureq::Agent) -> Self {
        let base = config.url.as_deref().unwrap_or_default().trim().trim_end_matches('/').to_string();
        Self { config, base, http, session: Mutex::new(None) }
    }

    /// An authenticated request with a short timeout, for SyncPlay.
    pub fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        self.call_within(QUICK, method, path, &[], body.and_then(json_body))
    }

    /// The access token, signing in if there is none or it is the `stale` one.
    pub fn token(&self, stale: Option<&str>) -> Result<String> {
        Ok(self.session_within(QUICK, stale)?.token)
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    pub fn device_id(&self) -> String {
        format!("serafin-{}", self.config.id)
    }

    /// The server's own id for this user: the same on every device and by any address.
    pub fn user_id(&self) -> Result<String> {
        Ok(self.session_within(QUICK, None)?.user)
    }

    pub fn config_id(&self) -> &str {
        &self.config.id
    }

    /// Tracks for many ids at once, in the order asked; unknown ids are skipped.
    pub fn tracks_by_ids(&self, ids: &[String]) -> Result<Vec<Track>> {
        let ids = &ids[..ids.len().min(MAX_IDS)];
        let mut found = std::collections::HashMap::new();
        // Batches keep the URL under Kestrel's default 8 KB request line.
        for chunk in ids.chunks(100) {
            let l = self.list("/Items", &[("userId", &self.uid()?), ("Ids", &chunk.join(","))])?;
            found.extend(self.tracks(&l).into_iter().map(|t| (t.id.clone(), t)));
        }
        Ok(ids.iter().filter_map(|id| found.get(id).cloned()).collect())
    }

    #[allow(clippy::result_large_err)] // ureq's own error, matched on right away
    fn send(&self, method: &str, path: &str, params: &[(&str, &str)], body: &Body, token: Option<&str>, timeout: Duration) -> std::result::Result<ureq::Response, ureq::Error> {
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
        let query = if query.is_empty() { String::new() } else { format!("?{}", query.join("&")) };
        let auth = format!("MediaBrowser Client=\"Serafin\", Device=\"Desktop\", DeviceId=\"serafin-{}\", Version=\"1\"", self.config.id);
        let mut request = self.http.request(method, &format!("{}{path}{query}", self.base)).timeout(timeout);
        request = match token {
            Some(t) => request.set("Authorization", &format!("{auth}, Token=\"{t}\"")).set("X-Emby-Token", t),
            None => request.set("Authorization", &auth),
        };
        match body {
            Some((mime, body)) => request.set("Content-Type", mime).send_string(body),
            None if method == "POST" => request.send_bytes(&[]),
            None => request.call(),
        }
    }

    /// Signs in unless there is a session whose token isn't `stale`. The lock is held across the login, so concurrent
    /// callers share one.
    fn session(&self, stale: Option<&str>) -> Result<Session> {
        self.session_within(TIMEOUT, stale)
    }

    fn session_within(&self, timeout: Duration, stale: Option<&str>) -> Result<Session> {
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = session.as_ref().filter(|s| Some(s.token.as_str()) != stale) {
            return Ok(s.clone());
        }
        let login = json_body(json!({
            "Username": self.config.username.as_deref().unwrap_or_default(),
            "Pw": self.config.secret.as_deref().unwrap_or_default(),
        }));
        let o = match self.send("POST", "/Users/AuthenticateByName", &[], &login, None, timeout) {
            Ok(r) => parse(r)?,
            Err(ureq::Error::Status(400 | 401, _)) => return Err(Error::Auth),
            Err(ureq::Error::Status(code, _)) => return Err(Error::Server(format!("Jellyfin login failed (HTTP {code})"))),
            Err(e) => return Err(net(e)),
        };
        let token = str_of(&o, "AccessToken").ok_or_else(|| Error::Server("Jellyfin returned no access token".into()))?;
        let user = str_of(&o["User"], "Id").ok_or_else(|| Error::Server("Jellyfin returned no user".into()))?;
        Ok(session.insert(Session { token, user }).clone())
    }

    fn uid(&self) -> Result<String> {
        Ok(self.session(None)?.user)
    }

    /// Authenticated call; signs in again once on 401.
    fn call(&self, method: &str, path: &str, params: &[(&str, &str)], body: Body) -> Result<Value> {
        self.call_within(TIMEOUT, method, path, params, body)
    }

    fn call_within(&self, timeout: Duration, method: &str, path: &str, params: &[(&str, &str)], body: Body) -> Result<Value> {
        let token = self.session_within(timeout, None)?.token;
        let mut response = self.send(method, path, params, &body, Some(&token), timeout);
        if matches!(response, Err(ureq::Error::Status(401, _))) {
            let token = self.session_within(timeout, Some(&token))?.token;
            response = self.send(method, path, params, &body, Some(&token), timeout);
        }
        match response {
            Ok(r) => parse(r),
            Err(ureq::Error::Status(code, _)) => Err(refusal(code)),
            Err(e) => Err(net(e)),
        }
    }

    fn list(&self, path: &str, params: &[(&str, &str)]) -> Result<Vec<Value>> {
        let mut v = self.call("GET", path, params, None)?;
        let v = if v.is_array() { v.take() } else { v["Items"].take() };
        Ok(match v {
            Value::Array(a) => a,
            _ => vec![],
        })
    }

    /// Pages a Jellyfin list endpoint via `StartIndex` and `Limit` until all items are read (capped at `max_items`).
    fn paged(&self, path: &str, params: &[(&str, &str)], page_size: usize, max_items: usize) -> Result<Vec<Value>> {
        let mut out = vec![];
        let limit = page_size.to_string();
        while out.len() < max_items {
            let start = out.len().to_string();
            let mut all = params.to_vec();
            all.push(("StartIndex", &start));
            all.push(("Limit", &limit));
            let mut v = self.call("GET", path, &all, None)?;
            let total = v["TotalRecordCount"].as_u64().map(|n| n as usize);
            let batch = match if v.is_array() { v.take() } else { v["Items"].take() } {
                Value::Array(a) => a,
                _ => vec![],
            };
            let n = batch.len();
            out.extend(batch);
            if n < page_size || total.is_some_and(|t| out.len() >= t) {
                break;
            }
        }
        Ok(out)
    }

    /// Items anywhere in the user's library.
    fn find(&self, params: &[(&str, &str)]) -> Result<Vec<Value>> {
        let user = self.uid()?;
        let mut all = vec![("userId", user.as_str()), ("Recursive", "true")];
        all.extend_from_slice(params);
        self.list("/Items", &all)
    }

    fn detail(&self, id: &str) -> Result<Value> {
        let o = self.call("GET", &format!("/Items/{}", enc(id)), &[("userId", &self.uid()?), ("Fields", "CanDelete,Overview")], None)?;
        o.is_object().then_some(o).ok_or_else(|| Error::Server("Item not found".into()))
    }

    fn thumb(&self, o: &Value) -> Option<String> {
        let own = o["ImageTags"].get("Primary");
        let id = if own.is_some() { o["Id"].as_str() } else if o["Type"] == "Audio" { o["AlbumId"].as_str() } else { None }?;
        // The tag changes when the image does.
        let tag = own.and_then(Value::as_str).map(|t| format!("&tag={}", enc(t))).unwrap_or_default();
        // ponytail: images need no auth on Jellyfin, so the URL stays token-free and can go to Discord; a server that gates them needs api_key back
        Some(format!("{}/Items/{}/Images/Primary?maxWidth=400{tag}", self.base, enc(id)))
    }

    fn item(&self, o: &Value) -> Option<Item> {
        let id = str_of(o, "Id")?;
        let kind = match o["Type"].as_str()? {
            "Audio" => ItemKind::Song,
            "MusicAlbum" => ItemKind::Album,
            "MusicArtist" => ItemKind::Artist,
            "Playlist" => ItemKind::Playlist,
            _ => return None,
        };
        let mut item = Item { kind, id, title: str_of(o, "Name").unwrap_or_default(), thumbnail: self.thumb(o), source: Some(self.config.id.clone()), ..Default::default() };
        match kind {
            ItemKind::Song => {
                item.subtitle = artist_name(o);
                item.duration_sec = seconds(o);
                item.artist_id = artist_id(o);
                item.album = str_of(o, "Album");
                item.album_id = str_of(o, "AlbumId");
            }
            ItemKind::Album => {
                let by: Vec<String> = str_of(o, "AlbumArtist").or_else(|| artist_name(o)).into_iter().chain(num(o, "ProductionYear").map(|y| y.to_string())).collect();
                item.subtitle = (!by.is_empty()).then(|| by.join(" · "));
                item.artist_id = str_of(&o["AlbumArtists"][0], "Id").or_else(|| artist_id(o));
            }
            ItemKind::Playlist => item.editable = o["CanDelete"] == true,
            _ => {}
        }
        item.savable = matches!(kind, ItemKind::Album | ItemKind::Playlist);
        item.saved = (kind != ItemKind::Song).then(|| is_favorite(o));
        Some(item)
    }

    fn track(&self, o: &Value) -> Option<Track> {
        let mut artists: Vec<String> = list(&o["Artists"]).filter_map(|a| a.as_str().map(str::to_string)).collect();
        if artists.is_empty() {
            artists.extend(str_of(o, "AlbumArtist"));
        }
        Some(Track {
            id: str_of(o, "Id")?,
            title: str_of(o, "Name").unwrap_or_default(),
            artists,
            album: str_of(o, "Album"),
            duration_sec: seconds(o),
            thumbnail: self.thumb(o),
            source: self.config.id.clone(),
            artist_id: artist_id(o),
            // ArtistItems pairs each name in `Artists` with its id.
            artist_ids: list(&o["ArtistItems"]).map(|a| str_of(a, "Id").unwrap_or_default()).collect(),
            album_id: str_of(o, "AlbumId"),
            disc: num(o, "ParentIndexNumber"),
            track_no: num(o, "IndexNumber"),
            liked: is_favorite(o),
            ..Default::default()
        })
    }

    fn items(&self, l: &[Value]) -> Vec<Item> {
        l.iter().filter_map(|o| self.item(o)).collect()
    }

    fn tracks(&self, l: &[Value]) -> Vec<Track> {
        l.iter().filter_map(|o| self.track(o)).collect()
    }

    fn section(&self, title: impl Into<String>, shelf: Option<&str>, items: Vec<Item>) -> Section {
        Section { title: title.into(), items, shelf: shelf.map(str::to_string), source: Some(self.config.id.clone()) }
    }

    /// New tracks grouped by album, newest first, as /Items/Latest groups them. Latest itself can't be used: unless the
    /// user turned "hide watched from latest" off, it drops everything already played, and no parameter asks for both.
    fn recently_added(&self) -> Result<Vec<Item>> {
        // ponytail: 300 newest tracks, so a few very large imports can leave fewer than 20 entries
        let tracks = self.find(&[("IncludeItemTypes", "Audio"), ("SortBy", "DateCreated"), ("SortOrder", "Descending"), ("Limit", "300")])?;
        let mut groups: Vec<(&Value, Vec<&Value>)> = vec![];
        for t in &tracks {
            let key = t.get("AlbumId").unwrap_or(&t["Id"]);
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.1.push(t),
                None => groups.push((key, vec![t])),
            }
        }
        Ok(groups
            .into_iter()
            .take(20)
            .filter_map(|(_, g)| match album_of(g[0]) {
                Some(album) if g.len() > 1 => self.item(&album),
                _ => self.item(g[0]),
            })
            .collect())
    }

    fn mix(&self, id: &str) -> Result<Vec<Value>> {
        self.list(&format!("/Items/{}/InstantMix", enc(id)), &[("userId", &self.uid()?), ("Limit", "50")])
    }
}

impl Source for Jellyfin {
    fn ping(&self) -> bool {
        self.send("GET", "/System/Info/Public", &[], &None, None, TIMEOUT).is_ok()
    }

    fn test(&self) -> Result<Account> {
        let info = match self.send("GET", "/System/Info/Public", &[], &None, None, TIMEOUT) {
            Ok(r) => parse(r)?,
            Err(ureq::Error::Status(..)) => Value::Null,
            Err(e) => return Err(net(e)),
        };
        let version = str_of(&info, "Version")
            .filter(|_| info["ProductName"].as_str().is_none_or(|p| p.to_lowercase().contains("jellyfin")))
            .ok_or_else(|| Error::Server("Not a Jellyfin server".into()))?;
        *self.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.session(None)?;
        Ok(Account::new(format!("Jellyfin {version} as {}", self.config.username.as_deref().unwrap_or_default())))
    }

    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let types = match kind {
            ItemKind::Song => "Audio",
            ItemKind::Album => "MusicAlbum",
            ItemKind::Playlist => "Playlist",
            ItemKind::Artist => "",
            _ => return Ok(vec![]),
        };
        let start = (page * 30).to_string();
        let params = [("searchTerm", query), ("Limit", "30"), ("StartIndex", &start)];
        let l = if kind == ItemKind::Artist {
            let user = self.uid()?;
            self.list("/Artists", &[&params[..], &[("userId", user.as_str())]].concat())?
        } else {
            self.find(&[&params[..], &[("IncludeItemTypes", types)]].concat())?
        };
        Ok(self.items(&l))
    }

    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        match kind {
            ItemKind::Album => {
                let item = self.item(&self.detail(id)?).ok_or_else(|| Error::Server("Not an album".into()))?;
                let t = self.find(&[("ParentId", id), ("IncludeItemTypes", "Audio"), ("SortBy", "ParentIndexNumber,IndexNumber,SortName")])?;
                Ok(Page { item, tracks: self.tracks(&t), ..Default::default() })
            }
            ItemKind::Playlist if id == FAVORITES => {
                let t = self.find(&[("IncludeItemTypes", "Audio"), ("Filters", "IsFavorite"), ("SortBy", "SortName")])?;
                Ok(Page { item: favorites_item(), tracks: self.tracks(&t), ..Default::default() })
            }
            ItemKind::Playlist => {
                let t = self.list(&format!("/Playlists/{}/Items", enc(id)), &[("userId", &self.uid()?)])?;
                let item = self.item(&self.detail(id)?).ok_or_else(|| Error::Server("Not a playlist".into()))?;
                Ok(Page { item, tracks: self.tracks(&t), ..Default::default() })
            }
            // Shelves only, like a YouTube artist page: a page with tracks shows as a bare track list.
            // Albums / Appears on use jellyfin-web's own artist queries.
            ItemKind::Artist => {
                let a = self.detail(id)?;
                let item = self.item(&a).ok_or_else(|| Error::Server("Not an artist".into()))?;
                let albums_by = |key| self.find(&[("SortBy", "PremiereDate,ProductionYear,SortName"), ("SortOrder", "Descending"), (key, id), ("IncludeItemTypes", "MusicAlbum")]);
                let top = self.find(&[("ArtistIds", id), ("IncludeItemTypes", "Audio"), ("SortBy", "PlayCount,SortName"), ("SortOrder", "Descending,Ascending"), ("Limit", "10")])?;
                let albums = albums_by("AlbumArtistIds")?;
                let appears = albums_by("ContributingArtistIds")?;
                let similar = self.list(&format!("/Artists/{}/Similar", enc(id)), &[("userId", &self.uid()?), ("limit", "12")]).unwrap_or_default();
                let sections = [("Top songs", top), ("Albums", albums), ("Appears on", appears), ("Similar artists", similar)]
                    .into_iter()
                    .map(|(title, l)| self.section(title, None, self.items(&l)))
                    .filter(|s| !s.items.is_empty())
                    .collect();
                Ok(Page { item, description: str_of(&a, "Overview"), sections, channel_id: Some(id.into()), subscribed: is_favorite(&a), ..Default::default() })
            }
            _ => Err(Error::Unsupported),
        }
    }

    fn stream(&self, id: &str) -> Result<Playback> {
        let o = self.detail(id)?;
        let source = &o["MediaSources"][0];
        let container = source["Container"].as_str().unwrap_or_default().to_lowercase();
        let has = |names: &[&str]| names.iter().any(|n| container.contains(n));
        let mime = match () {
            _ if has(&["flac"]) => "audio/flac",
            _ if has(&["mp3"]) => "audio/mpeg",
            _ if has(&["ogg", "opus"]) => "audio/ogg",
            _ if has(&["wav"]) => "audio/wav",
            _ if has(&["aac"]) => "audio/aac",
            _ if has(&["m4a", "mp4", "mov"]) => "audio/mp4",
            _ => "audio/mpeg",
        };
        let token = self.session(None)?.token;
        Ok(Playback::Http(HttpStream {
            // ponytail: api_key in the URL (the player can't set headers); token is exposed to anything that sees the URL
            url: format!("{}/Audio/{}/stream?static=true&api_key={}", self.base, enc(id), enc(&token)),
            mime: mime.into(),
            expires_in_secs: Some(86_400 * 30),
            duration_sec: seconds(&o),
            bitrate: num(source, "Bitrate"),
            // NormalizationGain is the dB needed to reach -18 LUFS
            loudness_lufs: o["NormalizationGain"].as_f64().map(|g| -18.0 - g),
            ..Default::default()
        }))
    }

    fn home(&self) -> Result<Vec<Section>> {
        self.uid()?;
        let songs = |extra: &[(&str, &str)]| self.find(&[&[("IncludeItemTypes", "Audio")], extra].concat());
        // Same queries as jellyfin-web's music views. /UserItems/Resume is for half-heard long tracks, not recently played.
        let (cont, recent, played, favorite) = std::thread::scope(|s| {
            let cont = s.spawn(|| songs(&[("Limit", "20"), ("SortBy", "DatePlayed"), ("SortOrder", "Descending"), ("Filters", "IsPlayed")]));
            let recent = s.spawn(|| self.recently_added());
            let played = s.spawn(|| songs(&[("Limit", "20"), ("SortBy", "PlayCount"), ("SortOrder", "Descending"), ("Filters", "IsPlayed")]));
            let favorite = songs(&[("Limit", "1"), ("Filters", "IsFavorite")]);
            (cont.join().expect("home worker"), recent.join().expect("home worker"), played.join().expect("home worker"), favorite)
        });
        let (cont, recent, played, favorite) = (cont?, recent?, played?, favorite?);
        let seed = favorite.first().or_else(|| played.first());
        let mix = match seed.and_then(|s| s["Id"].as_str()) {
            Some(id) => self.items(&self.mix(id)?),
            None => vec![],
        };
        let mix_title = format!("Mix from {}", seed.and_then(|s| s["Name"].as_str()).unwrap_or_default());
        Ok([
            self.section("Continue listening", Some("continue"), self.items(&cont)),
            self.section("Recently added", Some("recent"), recent),
            self.section("Most played", Some("played"), self.items(&played)),
            self.section(mix_title, Some("mixes"), mix),
        ]
        .into_iter()
        .filter(|s| !s.items.is_empty())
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

impl Library for Jellyfin {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>> {
        let user = self.uid()?;
        let sorted = |extra: &[(&str, &str)]| {
            let mut params = vec![("userId", user.as_str()), ("Recursive", "true"), ("SortBy", "SortName")];
            params.extend_from_slice(extra);
            self.paged("/Items", &params, 500, 10_000)
        };
        let l = match kind {
            ItemKind::Song => sorted(&[("IncludeItemTypes", "Audio"), ("Filters", "IsFavorite")])?,
            ItemKind::Album => sorted(&[("IncludeItemTypes", "MusicAlbum")])?,
            ItemKind::Artist => self.paged("/Artists/AlbumArtists", &[("userId", user.as_str()), ("SortBy", "SortName")], 500, 10_000)?,
            ItemKind::Playlist => sorted(&[("IncludeItemTypes", "Playlist"), ("Fields", "CanDelete")])?,
            _ => return Ok(vec![]),
        };
        let mut items = self.items(&l);
        if kind == ItemKind::Playlist {
            items.insert(0, favorites_item());
        }
        Ok(items)
    }
}

impl Favorites for Jellyfin {
    fn liked_id(&self) -> &str {
        FAVORITES
    }

    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()> {
        if matches!(kind, ItemKind::Video | ItemKind::Podcast | ItemKind::Top) || (kind == ItemKind::Playlist && id == FAVORITES) {
            return Err(Error::Unsupported);
        }
        let method = if on { "POST" } else { "DELETE" };
        self.call(method, &format!("/UserFavoriteItems/{}", enc(id)), &[("userId", &self.uid()?)], None).map(drop)
    }
}

impl Playlists for Jellyfin {
    fn create(&self, title: &str, _description: &str, tracks: &[String]) -> Result<String> {
        let body = json_body(json!({ "Name": title, "UserId": self.uid()?, "MediaType": "Audio", "Ids": tracks }));
        let o = self.call("POST", "/Playlists", &[], body)?;
        str_of(&o, "Id").ok_or_else(|| Error::Server("Jellyfin returned no playlist id".into()))
    }

    fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.call("POST", &format!("/Playlists/{}", enc(id)), &[], json_body(json!({ "Name": title }))).map(drop)
    }

    fn delete(&self, id: &str) -> Result<()> {
        self.call("DELETE", &format!("/Items/{}", enc(id)), &[], None).map(drop)
    }

    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()> {
        let path = format!("/Playlists/{}/Items", enc(id));
        let user = self.uid()?;
        // They go in the address, which servers cut off at 8 KB.
        for some in tracks.chunks(100) {
            self.call("POST", &path, &[("ids", &some.join(",")), ("userId", &user)], None)?;
        }
        if !top {
            return Ok(());
        }
        // Jellyfin appends: move the new entries (the tail) to the front in order.
        let all = self.list(&path, &[("userId", &user)])?;
        let tail = &all[all.len().saturating_sub(tracks.len())..];
        for (i, entry) in tail.iter().filter_map(|e| e["PlaylistItemId"].as_str()).enumerate() {
            self.call("POST", &format!("{path}/{}/Move/{i}", enc(entry)), &[], None)?;
        }
        Ok(())
    }

    fn remove(&self, id: &str, tracks: &[String]) -> Result<()> {
        // Jellyfin removes by playlist entry id (the same song can be in a playlist twice), which the playlist's items carry.
        let path = format!("/Playlists/{}/Items", enc(id));
        let entries: Vec<String> = self
            .list(&path, &[("userId", &self.uid()?)])?
            .iter()
            .filter(|e| str_of(e, "Id").is_some_and(|i| tracks.contains(&i)))
            .filter_map(|e| str_of(e, "PlaylistItemId"))
            .collect();
        entries.chunks(100).try_for_each(|some| self.call("DELETE", &path, &[("entryIds", &some.join(","))], None).map(drop))
    }

    fn reorder(&self, id: &str, moves: &[crate::Move]) -> Result<()> {
        let path = format!("/Playlists/{}/Items", enc(id));
        let mut rows = self.list(&path, &[("userId", &self.uid()?)])?;
        for m in moves {
            if let Some((_, to)) = crate::shift(&mut rows, m, |r, id| r["Id"].as_str() == Some(id)) {
                let entry = str_of(&rows[to], "PlaylistItemId").unwrap_or_default();
                self.call("POST", &format!("{path}/{}/Move/{to}", enc(&entry)), &[], None)?;
            }
        }
        Ok(())
    }
}

impl Images for Jellyfin {
    /// Jellyfin wants the image base64-encoded.
    fn set_image(&self, _kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()> {
        self.call("POST", &format!("/Items/{}/Images/Primary", enc(id)), &[], Some((mime, base64(bytes)))).map(drop)
    }
}

impl Radio for Jellyfin {
    fn seeded(&self, _kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
        if id == FAVORITES {
            return Ok(None);
        }
        Ok(Some(self.tracks(&self.mix(id)?)))
    }

    fn random(&self) -> Result<Vec<Track>> {
        let l = self.find(&[("IncludeItemTypes", "Audio"), ("SortBy", "Random"), ("Limit", "50")])?;
        Ok(self.tracks(&l))
    }
}

impl Lyrics for Jellyfin {
    fn lyrics(&self, id: &str, _cover: Option<&str>) -> Option<String> {
        let o = self.call("GET", &format!("/Audio/{}/Lyrics", enc(id)), &[], None).ok()?;
        let items = o["Lyrics"].as_array()?;
        // Unsynced Jellyfin lyrics often carry `Start: 0` on every line; emitting `[00:00.00]` would lock synced view to the last line.
        let synced = o["Metadata"]["IsSynced"].as_bool().unwrap_or_else(|| items.iter().any(|l| l["Start"].as_u64().is_some_and(|t| t > 0)));
        let lines: Vec<String> = items
            .iter()
            .map(|l| {
                let at = l["Start"].as_u64().filter(|_| synced).map(|t| format!("[{}]", timestamp(t / 10_000))).unwrap_or_default();
                at + l["Text"].as_str().unwrap_or_default()
            })
            .collect();
        let text = lines.join("\n");
        (!text.trim().is_empty()).then_some(text)
    }
}

/// Jellyfin counts the play (PlayCount, DatePlayed) at start; `Finish` is our own scrobble point, and the stop on leaving
/// the song ends it.
impl Reporter for Jellyfin {
    fn report(&self, id: &str, event: Play) -> Result<()> {
        let ticks = |pos: f64| (pos * TICKS_PER_SEC as f64) as u64;
        let info = |pos, paused| json!({ "ItemId": id, "PositionTicks": ticks(pos), "IsPaused": paused, "CanSeek": true, "PlayMethod": "DirectPlay" });
        let (path, body) = match event {
            Play::Start { pos } => ("/Sessions/Playing", info(pos, false)),
            Play::Progress { pos, paused } => ("/Sessions/Playing/Progress", info(pos, paused)),
            // The server's scrobble plugins count any stop past the middle, however it got there; only `Finish` may count.
            Play::Stop { .. } => ("/Sessions/Playing/Stopped", json!({ "ItemId": id, "PositionTicks": 0 })),
            Play::Finish { at, pos, len } => {
                self.call("POST", "/Sessions/Playing/Stopped", &[], json_body(json!({ "ItemId": id, "PositionTicks": ticks(len) })))?;
                // The stop took the song off the dashboard; put it back, unless this is a late retry. Failing here must
                // not have the counted stop sent again.
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                if now.saturating_sub(at) < (len * 1000.) as u64 + 30_000 {
                    let _ = self.call("POST", "/Sessions/Playing/Progress", &[], json_body(info(pos, false)));
                }
                return Ok(());
            }
        };
        self.call("POST", path, &[], json_body(body)).map(drop)
    }
}
