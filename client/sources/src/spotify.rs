//! Spotify's library and catalogue through the web player's own queries ("pathfinder"). It only describes music: a song
//! is played by the player, from its Spotify track id.
//!
//! Tokens come from the caller's [`Mint`] (librespot, see [`helper_mint`]). The saved login never rotates, so there is
//! nothing to hand back for storing; a login Spotify refuses shows up as [`Error::Auth`].

use crate::Held;
use crate::*;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Liked Songs' playlist id; stored by the app, so it must not change.
const LIKED_ID: &str = "liked";
/// Spotify's own Liked Songs artwork; the collection has no cover of its own.
const LIKED_COVER: &str = "https://misc.scdn.co/liked-songs/liked-songs-640.png";
/// Spotify's DJ is not a playlist anything but its own apps can play.
const DJ_ID: &str = "37i9dQZF1EYkqdzj48dyYq";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";
const PROTO: &str = "application/vnd.collection-v2.spotify.proto";
const MADE_FOR_YOU: &str = "spotify:section:0JQ5DAUnp4wcj0bCb3wh3S";
const TOP_MIXES: &str = "spotify:section:0JQ5DAnM3wGh0gz1MXnu89";

const PROFILE_HASH: &str = "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0";
const SEARCH_HASH: &str = "eef7cc54888d91bdd6802623477873caa3948ae173a0c34fd86827b267e94c03";
const ALBUM_HASH: &str = "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f";
const ARTIST_HASH: &str = "4bc52527bb77a5f8bbb9afe491e9aa725698d29ab73bff58d49169ee29800167";
const DISCOGRAPHY_HASH: &str = "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599";
const HOME_SECTION_HASH: &str = "eb3fba2d388cf4fc4d696b1757a58584e9538a3b515ea742e9cc9465807340be";
const NEW_HASH: &str = "d889c8c936ab192af8ced595427f5ba2acdf63478fdc0a181c8d477f8322630e";
const LIBRARY_HASH: &str = "973e511ca44261fda7eebac8b653155e7caee3675abb4fb110cc1b8c78b091c3";
const PLAYLIST_HASH: &str = "346811f856fb0b7e4f6c59f8ebea78dd081c6e2fb01b77c954b26259d5fc6763";
const LIKED_HASH: &str = "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240";

/// The account's own pages, kept on disk so a restart shows them at once.
const SNAPSHOT: [&str; 5] = ["profileAttributes", "libraryV3", "fetchLibraryTracks", "fetchPlaylist", "homeSection"];

#[derive(Clone, Debug)]
pub struct Tokens {
    pub bearer: String,
    pub client_token: Option<String>,
    pub expires_in: u64,
    pub premium: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MintError {
    /// Spotify no longer accepts the saved login.
    Rejected,
    /// Network or anything else passing; the login is kept.
    Unavailable,
}

/// Makes fresh tokens from the saved login. Blocks.
pub type Mint = Box<dyn Fn() -> std::result::Result<Tokens, MintError> + Send + Sync>;

/// Reads the `{bearer, clientToken, expiresIn, premium}` a mint produces.
pub fn tokens(v: &Value) -> std::result::Result<Tokens, MintError> {
    Ok(Tokens {
        bearer: v["bearer"].as_str().ok_or(MintError::Unavailable)?.into(),
        client_token: v["clientToken"].as_str().map(Into::into),
        expires_in: v["expiresIn"].as_u64().unwrap_or(3600),
        premium: v["premium"].as_bool(),
    })
}

/// Mints by running `serafin-login spotify-token`. `login` is the saved `{deviceId, credentials}` JSON.
pub fn helper_mint(helper: PathBuf, login: String) -> Mint {
    use std::process::{Command, Stdio};
    Box::new(move || {
        let down = |_| MintError::Unavailable;
        let mut child = Command::new(&helper).arg("spotify-token").env("SPOTIFY_LOGIN", &login).stdout(Stdio::piped()).spawn().map_err(down)?;
        // The helper gives up by itself after 20 s; this only covers one that hangs.
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().map_err(down)? {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(MintError::Unavailable);
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        match status.code() {
            Some(0) => {}
            Some(2) => return Err(MintError::Rejected),
            _ => return Err(MintError::Unavailable),
        }
        let mut out = String::new();
        child.stdout.take().ok_or(MintError::Unavailable)?.read_to_string(&mut out).map_err(down)?;
        tokens(&serde_json::from_str(&out).map_err(|_| MintError::Unavailable)?)
    })
}

#[derive(Clone)]
pub struct Options {
    pub pathfinder: String,
    pub spclient: String,
    pub image_upload: String,
    /// Where the account's pages are kept between runs; `None` keeps them in memory only.
    pub snapshot_dir: Option<PathBuf>,
    /// After a failed mint, none is tried again for this long.
    pub retry_after: Duration,
    /// [`Source::test`] asks for the account type again once the token is this old.
    pub recheck_after: Duration,
    /// IANA name and two-letter code, for Home's personal shelves.
    pub time_zone: String,
    pub country: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pathfinder: "https://api-partner.spotify.com/pathfinder/v2/query".into(),
            spclient: "https://spclient.wg.spotify.com".into(),
            image_upload: "https://image-upload.spotify.com".into(),
            snapshot_dir: None,
            retry_after: Duration::from_secs(5),
            recheck_after: Duration::from_secs(10),
            time_zone: "UTC".into(),
            country: "US".into(),
        }
    }
}

pub struct Spotify {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct TokenState {
    cached: Option<(Tokens, Instant)>,
    refused: bool,
    failed_at: Option<Instant>,
}

struct Inner {
    config: Config,
    /// The account's id, as playlist owners are named.
    username: Option<String>,
    http: ureq::Agent,
    mint: Mint,
    opts: Options,
    tokens: Mutex<TokenState>,
    // Spotifast's policy for Pathfinder: up to six requests at once with no spacing, and after a 429 nothing is sent
    // for Retry-After (1 s if absent, 30 s at most); older answers are shown meanwhile.
    in_flight: (Mutex<usize>, Condvar),
    blocked_until: Mutex<Option<Instant>>,
    answers: Mutex<HashMap<String, (SystemTime, Value)>>,
    refreshing: Mutex<HashSet<String>>,
    /// Counts playlist writes, so an answer asked before one isn't kept after it.
    writes: AtomicUsize,
    /// Track id to album cover id, from the rows seen: the lyrics service wants the cover named.
    covers: Mutex<HashMap<String, String>>,
}

impl Spotify {
    /// `config.secret` is the saved login (`{deviceId, credentials}` JSON); without one the source is signed out.
    pub fn new(config: Config, http: ureq::Agent, mint: Mint, opts: Options) -> Self {
        let login: Value = config.secret.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let username = string(&login["credentials"]["username"]).or_else(|| config.username.clone());
        Self {
            inner: Arc::new(Inner {
                config,
                username,
                http,
                mint,
                opts,
                tokens: Default::default(),
                in_flight: Default::default(),
                blocked_until: Default::default(),
                answers: Default::default(),
                refreshing: Default::default(),
                writes: Default::default(),
                covers: Default::default(),
            }),
        }
    }
}

fn md5_hex(s: &str) -> String {
    Md5::digest(s).iter().map(|b| format!("{b:02x}")).collect()
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.:".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Never keeps ureq's own message: it quotes the URL.
fn net(_: ureq::Error) -> Error {
    Error::Unreachable
}

/// The album cover's file id: a Spotify image URL ends in its 40 hexadecimal digits.
fn image_id(url: &str) -> Option<&str> {
    url.rsplit('/').next().filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Inner {
    fn signed_in(&self) -> bool {
        self.config.secret.is_some() && !self.tokens.held().refused
    }

    fn tokens(&self, recheck: bool) -> Result<Tokens> {
        if self.config.secret.is_none() {
            return Err(Error::Auth);
        }
        // Held while minting, so only one mint runs.
        let mut state = self.tokens.held();
        if state.refused {
            return Err(Error::Auth);
        }
        if let Some((t, minted)) = &state.cached {
            if minted.elapsed().as_secs() + 60 < t.expires_in && !(recheck && minted.elapsed() >= self.opts.recheck_after) {
                return Ok(t.clone());
            }
        }
        // Offline: don't start a mint again for every request that arrives meanwhile.
        if state.failed_at.is_some_and(|at| at.elapsed() < self.opts.retry_after) {
            return Err(Error::Unreachable);
        }
        match (self.mint)() {
            Ok(t) => {
                state.cached = Some((t.clone(), Instant::now()));
                Ok(t)
            }
            Err(MintError::Rejected) => {
                state.refused = true;
                Err(Error::Auth)
            }
            Err(MintError::Unavailable) => {
                state.failed_at = Some(Instant::now());
                Err(Error::Unreachable)
            }
        }
    }

    /// The headers every call carries, and the 429 bookkeeping.
    fn call(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<ureq::Response> {
        let t = self.tokens(false)?;
        let mut request = self
            .http
            .request(method, url)
            .timeout(Duration::from_secs(30))
            .set("Authorization", &format!("Bearer {}", t.bearer))
            .set("app-platform", "WebPlayer")
            .set("User-Agent", UA);
        if let Some(c) = &t.client_token {
            request = request.set("Client-Token", c);
        }
        for (k, v) in headers {
            request = request.set(k, v);
        }
        let response = match body {
            Some(b) => request.send_bytes(b),
            None => request.call(),
        };
        match response {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(code, r)) => {
                if code == 429 {
                    let secs = r.header("Retry-After").and_then(|s| s.parse().ok()).unwrap_or(1u64).min(30);
                    let until = Instant::now() + Duration::from_secs(secs);
                    let mut blocked = self.blocked_until.held();
                    *blocked = Some(blocked.map_or(until, |b| b.max(until)));
                }
                Ok(r)
            }
            Err(e) => Err(net(e)),
        }
    }

    fn ok(r: ureq::Response, what: &str) -> Result<ureq::Response> {
        match r.status() {
            200..=299 => Ok(r),
            code => Err(Error::Server(format!("Spotify {what} failed ({code})"))),
        }
    }

    fn json(r: ureq::Response) -> Result<Value> {
        // Not `into_json`: that stops at 10 MB.
        serde_json::from_reader(std::io::BufReader::new(r.into_reader())).map_err(|_| Error::Server("Spotify sent an unreadable reply".into()))
    }

    /// A fresh answer is reused; a stale one is returned at once and asked again behind it; nothing is sent while
    /// Spotify says to wait.
    fn gated(self: &Arc<Self>, key: String, keep: Duration, fetch: impl FnOnce(&Inner) -> Result<Value> + Send + 'static) -> Result<Value> {
        let old = self.answers.held().get(&key).cloned();
        let Some((at, value)) = old else { return self.fetch(key, fetch) };
        if at.elapsed().unwrap_or_default() >= keep && self.refreshing.held().insert(key.clone()) {
            let inner = self.clone();
            std::thread::spawn(move || {
                let _ = inner.fetch(key.clone(), fetch);
                inner.refreshing.held().remove(&key);
            });
        }
        Ok(value)
    }

    fn unblocked(&self) -> Result<()> {
        let wait = self.blocked_until.held().and_then(|b| b.checked_duration_since(Instant::now()));
        if let Some(wait) = wait.filter(|w| !w.is_zero()) {
            return Err(Error::Server(format!("Spotify asked Serafin to slow down. Try again in {} s.", wait.as_secs() + 1)));
        }
        Ok(())
    }

    fn fetch(&self, key: String, fetch: impl FnOnce(&Inner) -> Result<Value>) -> Result<Value> {
        self.unblocked()?;
        let writes = self.writes.load(Ordering::SeqCst);
        let (count, free) = &self.in_flight;
        *free.wait_while(count.held(), |n| *n >= 6).unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        let value = fetch(self);
        *count.held() -= 1;
        free.notify_one();
        let value = value?;
        let mut answers = self.answers.held();
        if writes != self.writes.load(Ordering::SeqCst) {
            return Ok(value);
        }
        if answers.len() > 200 {
            answers.clear();
        }
        answers.insert(key, (SystemTime::now(), value.clone()));
        Ok(value)
    }

    fn snapshot_file(&self, key: &str) -> Option<PathBuf> {
        let dir = self.opts.snapshot_dir.as_ref()?;
        // Named by operation so a write can find the ones it outdates.
        let operation = key.split(' ').next()?;
        Some(dir.join(md5_hex(self.username.as_deref()?)).join(format!("{operation}-{}.json", md5_hex(key))))
    }

    /// One pathfinder query; returns its `data`.
    fn query(self: &Arc<Self>, operation: &'static str, hash: &'static str, variables: Value) -> Result<Value> {
        let key = format!("{operation} {variables}");
        let file = self.snapshot_file(&key).filter(|_| SNAPSHOT.contains(&operation) && self.signed_in());
        // A snapshot counts as an answer from when it was written, so a restart shows it and asks again behind it.
        if let Some(f) = &file {
            let read = || Some((std::fs::metadata(f).ok()?.modified().ok()?, serde_json::from_slice(&std::fs::read(f).ok()?).ok()?));
            let mut answers = self.answers.held();
            if !answers.contains_key(&key) {
                if let Some(saved) = read() {
                    answers.insert(key.clone(), saved);
                }
            }
        }
        // The catalogue barely changes; a person's own library and playlists do.
        let keep = Duration::from_secs(60 * match operation {
            "getAlbum" => 360,
            "queryArtistOverview" | "queryArtistDiscographyAll" => 60,
            "homeSection" | "queryWhatsNewFeed" => 15,
            _ => 5,
        });
        self.gated(key, keep, move |inner| {
            let writes = inner.writes.load(Ordering::SeqCst);
            let data = inner.send(operation, hash, variables)?;
            if let Some(f) = file.filter(|_| writes == inner.writes.load(Ordering::SeqCst)) {
                save(&f, &data);
            }
            Ok(data)
        })
    }

    fn send(&self, operation: &str, hash: &str, variables: Value) -> Result<Value> {
        let payload = json!({ "variables": variables, "operationName": operation, "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } } });
        let headers = [("Origin", "https://open.spotify.com"), ("Content-Type", "application/json")];
        let r = self.call("POST", &self.opts.pathfinder, &headers, Some(payload.to_string().as_bytes()))?;
        let mut root = Self::json(Self::ok(r, operation)?)?;
        let data = root["data"].take();
        if !data.is_object() {
            return Err(Error::Server(format!("Spotify {operation}: no data")));
        }
        Ok(data)
    }

    /// Drops what a change to `playlist` outdates.
    fn forget(&self, playlist: &str) {
        let uri = format!("\"spotify:playlist:{playlist}\"");
        let mut answers = self.answers.held();
        self.writes.fetch_add(1, Ordering::SeqCst);
        answers.retain(|k, _| !(k.starts_with("libraryV3 ") || k.starts_with("fetchPlaylist ") && k.contains(&uri)));
        // ponytail: every playlist's snapshot goes, not just this one's; that only costs the next start a wait.
        let account = self.snapshot_file("x").and_then(|f| f.parent().map(PathBuf::from));
        for file in account.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let name = file.file_name();
            if name.to_str().is_some_and(|n| n.starts_with("libraryV3-") || n.starts_with("fetchPlaylist-")) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }

    fn post(&self, url: &str, content: &str, body: &[u8], what: &str) -> Result<ureq::Response> {
        self.unblocked()?;
        Self::ok(self.call("POST", url, &[("Content-Type", content), ("Accept", "application/json")], Some(body))?, what)
    }

    fn post_json(&self, url: &str, body: Value, what: &str) -> Result<Value> {
        Self::json(self.post(url, "application/json", body.to_string().as_bytes(), what)?)
    }

    /// One change to a playlist's songs or details.
    fn change(&self, id: &str, op: Value) -> Result<()> {
        if id == LIKED_ID {
            return Err(Error::Unsupported);
        }
        let mut body = deltas(op);
        body["wantSyncResult"] = true.into();
        let url = format!("{}/playlist/v2/playlist/{}/changes", self.opts.spclient, enc(id));
        let reply = self.post_json(&url, body, "playlist change");
        self.forget(id);
        text(&reply?["revision"]).map(drop).ok_or_else(|| Error::Server("Spotify didn't change the playlist".into()))
    }

    /// One change to the account's list of playlists.
    fn rootlist(&self, id: &str, op: Value) -> Result<()> {
        let user = self.username.as_deref().ok_or(Error::Auth)?;
        let url = format!("{}/playlist/v2/user/{}/rootlist/changes", self.opts.spclient, enc(user));
        let reply = self.post(&url, "application/json", deltas(op).to_string().as_bytes(), "library change");
        self.forget(id);
        reply.map(drop)
    }

    /// A GET against spclient whose 404 means "none".
    fn optional(&self, path: &str, what: &str) -> Result<Option<Value>> {
        let r = self.call("GET", &format!("{}{path}", self.opts.spclient), &[], None)?;
        if r.status() == 404 {
            return Ok(None);
        }
        Self::json(Self::ok(r, what)?).map(Some)
    }

    fn collection(&self, op: &str, payload: impl FnOnce(&str) -> Vec<u8>) -> Result<Vec<u8>> {
        let user = self.username.as_deref().ok_or(Error::Auth)?;
        let url = format!("{}/collection/v2/{op}", self.opts.spclient);
        let r = self.call("POST", &url, &[("Content-Type", PROTO), ("Accept", PROTO)], Some(&payload(user)))?;
        let mut out = vec![];
        Self::ok(r, &format!("collection {op}"))?.into_reader().read_to_end(&mut out).map_err(|_| Error::Unreachable)?;
        Ok(out)
    }

    fn contains(&self, set: &str, uri: &str) -> Result<bool> {
        let body = self.collection("contains", |user| collection_contains(user, set, uri))?;
        Ok(decode_contains(&body))
    }

    fn track(&self, e: &Value, album: Option<&Item>, uri: Option<&str>) -> Option<Track> {
        let id = id_of(e, "track").or_else(|| uri?.strip_prefix("spotify:track:").map(Into::into))?;
        let of = &e["albumOfTrack"];
        let duration = if e["trackDuration"].is_null() { &e["duration"] } else { &e["trackDuration"] };
        let thumbnail = image(&of["coverArt"]["sources"]).or_else(|| album?.thumbnail.clone());
        if let Some(cover) = thumbnail.as_deref().and_then(image_id) {
            self.covers.held().insert(id.clone(), cover.into());
        }
        Some(Track {
            id,
            title: text(&e["name"])?,
            artists: names(&e["artists"]),
            artist_ids: list(&e["artists"]["items"]).filter(|a| text(&a["profile"]["name"]).is_some()).map(|a| id_of(a, "artist").unwrap_or_default()).collect(),
            album: text(&of["name"]).or_else(|| album.map(|a| a.title.clone())),
            duration_sec: duration["totalMilliseconds"].as_u64().map(|ms| (ms / 1000) as u32),
            thumbnail,
            source: self.config.id.clone(),
            artist_id: id_of(&e["artists"]["items"][0], "artist"),
            album_id: id_of(of, "album").or_else(|| album.map(|a| a.id.clone())),
            explicit: e["contentRating"]["label"] == "EXPLICIT",
            // Only an album lists its songs by these; a playlist would show them as its own numbers.
            disc: album.and(e["discNumber"].as_u64()).map(|n| n as u32),
            track_no: album.and(e["trackNumber"].as_u64()).map(|n| n as u32),
            ..Default::default()
        })
    }

    /// A playlist row (`itemV2.data`) or a Liked Songs row (`track.data`, with the uri beside it).
    fn row(&self, e: &Value) -> Option<Track> {
        let data = if e["itemV2"]["data"].is_null() { &e["track"]["data"] } else { &e["itemV2"]["data"] };
        self.track(data, None, e["track"]["_uri"].as_str())
    }

    fn item(&self, kind: ItemKind, id: String, title: String) -> Item {
        Item { kind, id, title, source: Some(self.config.id.clone()), savable: kind == ItemKind::Album, ..Default::default() }
    }

    fn song(&self, t: Track) -> Item {
        let artists = t.artists.join(", ");
        Item {
            subtitle: (!artists.is_empty()).then_some(artists),
            thumbnail: t.thumbnail,
            duration_sec: t.duration_sec,
            artist_id: t.artist_id,
            artist_ids: t.artist_ids,
            album: t.album,
            album_id: t.album_id,
            explicit: t.explicit,
            ..self.item(ItemKind::Song, t.id, t.title)
        }
    }

    fn album(&self, e: &Value) -> Option<Item> {
        let id = id_of(e, "album")?;
        Some(Item {
            subtitle: line(&[Some(names(&e["artists"]).join(", ")), year(e)]),
            thumbnail: image(&e["coverArt"]["sources"]),
            artist_id: id_of(&e["artists"]["items"][0], "artist"),
            ..self.item(ItemKind::Album, id, text(&e["name"])?)
        })
    }

    fn artist_item(&self, e: &Value) -> Option<Item> {
        let id = id_of(e, "artist")?;
        let item = self.item(ItemKind::Artist, id, text(&e["profile"]["name"])?);
        Some(Item { thumbnail: image(&e["visuals"]["avatarImage"]["sources"]), ..item })
    }

    fn playlist(&self, e: &Value, known: Option<&str>) -> Option<Item> {
        let id = known.map(Into::into).or_else(|| id_of(e, "playlist"))?;
        let mine = self.owns(e["ownerV2"]["data"]["username"].as_str());
        Some(Item {
            mine,
            editable: mine,
            subtitle: text(&e["ownerV2"]["data"]["name"]),
            thumbnail: image(&e["images"]["items"][0]["sources"]),
            ..self.item(ItemKind::Playlist, id, text(&e["name"])?)
        })
    }

    fn saved(self: &Arc<Self>, filter: &str, max: usize) -> Result<Vec<Value>> {
        let mut out = vec![];
        while out.len() < max {
            let data = self.query(
                "libraryV3",
                LIBRARY_HASH,
                json!({
                    "filters": [filter], "order": null, "textFilter": "", "features": [], "limit": 50, "offset": out.len(),
                    "flatten": true, "expandedFolders": [], "folderUri": null, "includeFoldersWhenFlattening": false,
                }),
            )?;
            let page = &data["me"]["libraryV3"];
            let before = out.len();
            out.extend(list(&page["items"]).map(|r| r["item"].clone()));
            if out.len() == before || out.len() as u64 >= page["totalCount"].as_u64().unwrap_or(0) {
                break;
            }
        }
        Ok(out)
    }

    fn owns(&self, owner: Option<&str>) -> bool {
        owner.zip(self.username.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    /// Liked Songs, then saved playlists (up to `max` raw library entries).
    fn playlists_up_to(self: &Arc<Self>, max: usize) -> Result<Vec<Item>> {
        let mut out = vec![self.liked_item()];
        out.extend(self.saved("Playlists", max)?.iter().filter_map(|row| {
            let id = row["_uri"].as_str()?.strip_prefix("spotify:playlist:")?;
            self.playlist(&row["data"], Some(id))
        }));
        Ok(out)
    }

    /// Liked Songs, then every playlist.
    fn all_playlists(self: &Arc<Self>) -> Result<Vec<Item>> {
        self.playlists_up_to(1_000)
    }

    fn liked_item(&self) -> Item {
        Item { thumbnail: Some(LIKED_COVER.into()), ..self.item(ItemKind::Playlist, LIKED_ID.into(), "Liked Songs".into()) }
    }

    /// A playlist's songs, or Liked Songs'.
    fn tracks(self: &Arc<Self>, playlist: &str) -> Result<Vec<Track>> {
        let liked = playlist == LIKED_ID;
        let (mut out, mut offset) = (vec![], 0u64);
        // ponytail: 10,000 songs, a hundred a second; Spotify's own playlist limit.
        while offset < 10_000 {
            let data = if liked {
                self.query("fetchLibraryTracks", LIKED_HASH, json!({ "offset": offset, "limit": 100 }))?
            } else {
                let uri = format!("spotify:playlist:{playlist}");
                self.query("fetchPlaylist", PLAYLIST_HASH, json!({ "uri": uri, "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": false }))?
            };
            let page = if liked { &data["me"]["library"]["tracks"] } else { &data["playlistV2"]["content"] };
            let rows = page["items"].as_array().map_or(0, Vec::len) as u64;
            out.extend(list(&page["items"]).filter_map(|r| self.row(r)));
            offset += rows;
            if rows == 0 || offset >= page["totalCount"].as_u64().unwrap_or(0) {
                break;
            }
        }
        Ok(out)
    }

    fn album_page(self: &Arc<Self>, id: &str) -> Result<Page> {
        let page = |offset: usize| {
            self.query("getAlbum", ALBUM_HASH, json!({ "uri": format!("spotify:album:{id}"), "locale": "", "offset": offset, "limit": 50 }))
        };
        let first = page(0)?;
        let first = &first["albumUnion"];
        let total = first["tracksV2"]["totalCount"].as_u64().unwrap_or(0).min(500) as usize;
        let mut rows: Vec<Value> = list(&first["tracksV2"]["items"]).cloned().collect();
        // ponytail: 500 tracks is past any real album; raise the cap if a compilation is cut off.
        while rows.len() < total {
            let next = page(rows.len())?;
            let before = rows.len();
            rows.extend(list(&next["albumUnion"]["tracksV2"]["items"]).cloned());
            if rows.len() == before {
                break;
            }
        }
        let item = Item {
            subtitle: line(&[Some(names(&first["artists"]).join(", ")), year(first)]),
            thumbnail: image(&first["coverArt"]["sources"]),
            artist_id: id_of(&first["artists"]["items"][0], "artist"),
            ..self.item(ItemKind::Album, id.into(), text(&first["name"]).unwrap_or_else(|| "Album".into()))
        };
        let tracks = rows.iter().filter_map(|r| self.track(&r["track"], Some(&item), None)).collect();
        Ok(Page { item, tracks, ..Default::default() })
    }

    fn artist_page(self: &Arc<Self>, id: &str) -> Result<Page> {
        let uri = format!("spotify:artist:{id}");
        let (subscribed, overview) = std::thread::scope(|s| {
            let followed = self.signed_in().then(|| s.spawn(|| self.contains("artist", &uri).unwrap_or(false)));
            let overview = self.query("queryArtistOverview", ARTIST_HASH, json!({ "uri": uri, "locale": "", "includePrerelease": false }));
            (followed.is_some_and(|h| h.join().unwrap_or(false)), overview)
        });
        let overview = overview?;
        let e = &overview["artistUnion"];
        // The overview stops at ten releases of each kind; page through queryArtistDiscographyAll when truncated.
        let truncated = ["albums", "singles", "compilations"].iter().any(|k| {
            let d = &e["discography"][k];
            d["totalCount"].as_u64().unwrap_or(0) > list(&d["items"]).count() as u64
        });
        let mut all = vec![];
        if truncated {
            let mut offset = 0usize;
            while offset < 500 {
                let Ok(reply) = self.query("queryArtistDiscographyAll", DISCOGRAPHY_HASH, json!({ "uri": uri, "offset": offset, "limit": 50, "order": "DATE_DESC" })) else {
                    break;
                };
                let disc = &reply["artistUnion"]["discography"]["all"];
                let page: Vec<Value> = list(&disc["items"]).cloned().collect();
                let count = page.len();
                all.extend(page);
                offset += count;
                if count == 0 || offset as u64 >= disc["totalCount"].as_u64().unwrap_or(0) {
                    break;
                }
            }
        }
        Ok(self.parse_artist(id, e, &all, subscribed))
    }

    /// `all` is the full discography's rows, when the overview's lists were cut short.
    fn parse_artist(&self, id: &str, e: &Value, all: &[Value], subscribed: bool) -> Page {
        let name = text(&e["profile"]["name"]).unwrap_or_else(|| "Artist".into());
        let item = Item {
            thumbnail: image(&e["visuals"]["avatarImage"]["sources"]),
            banner: image(&e["visuals"]["headerImage"]["sources"]),
            ..self.item(ItemKind::Artist, id.into(), name.clone())
        };
        let release = |r: &Value, own: bool| -> Option<Item> {
            let album = id_of(r, "album")?;
            let by = if own { name.clone() } else { names(&r["artists"]).join(", ") };
            let release_kind = r["type"].as_str().and_then(|t| match t {
                "ALBUM" => Some("Album"),
                "SINGLE" => Some("Single"),
                "EP" => Some("EP"),
                "COMPILATION" => Some("Compilation"),
                _ => None,
            }).map(str::to_string);
            Some(Item {
                subtitle: line(&[Some(by), year(r)]),
                thumbnail: image(&r["coverArt"]["sources"]),
                artist_id: if own { Some(id.into()) } else { id_of(&r["artists"]["items"][0], "artist") },
                release_kind,
                ..self.item(ItemKind::Album, album, text(&r["name"])?)
            })
        };
        // Discography lists group a release's editions; the first stands for them.
        let own = |key: &str, types: &[&str]| {
            let rest = all.iter().map(|g| &g["releases"]["items"][0]).filter(|r| r["type"].as_str().is_some_and(|t| types.contains(&t)));
            let mut seen = HashSet::new();
            let mut dated: Vec<(String, Item)> = list(&e["discography"][key]["items"])
                .map(|g| &g["releases"]["items"][0])
                .chain(rest)
                .filter_map(|r| {
                    let item = release(r, true)?;
                    seen.insert(item.id.clone()).then(|| (date_key(r), item))
                })
                .collect();
            // Newest first once the two lists are joined, preserving exact date order within a year.
            if !all.is_empty() {
                dated.sort_by(|a, b| b.0.cmp(&a.0));
            }
            dated.into_iter().map(|(_, i)| i).collect::<Vec<_>>()
        };
        let playlists = |v: &Value| list(v).filter_map(|r| self.playlist(&r["data"], None)).collect::<Vec<_>>();
        let top = list(&e["discography"]["topTracks"]["items"]).filter_map(|r| self.track(&r["track"], None, None)).map(|t| self.song(t)).collect();
        let related = &e["relatedContent"];
        // Top songs are a section, not `tracks`: a page with tracks is drawn as one list and its shelves are dropped.
        let sections = [
            ("Top songs".to_string(), top),
            ("Popular releases".into(), list(&e["discography"]["popularReleasesAlbums"]["items"]).filter_map(|r| release(r, true)).collect()),
            ("Albums".into(), own("albums", &["ALBUM"])),
            ("Singles and EPs".into(), own("singles", &["SINGLE", "EP"])),
            ("Compilations".into(), own("compilations", &["COMPILATION"])),
            (format!("Featuring {name}"), playlists(&related["featuringV2"]["items"])),
            ("Artist playlists".into(), playlists(&e["profile"]["playlistsV2"]["items"])),
            ("Appears on".into(), list(&related["appearsOn"]["items"]).filter_map(|g| release(&g["releases"]["items"][0], false)).collect()),
            ("Fans also like".into(), list(&related["relatedArtists"]["items"]).filter_map(|a| self.artist_item(a)).collect()),
        ];
        Page {
            item,
            description: plain(e["profile"]["biography"]["text"].as_str()),
            sections: sections
                .into_iter()
                .filter(|(_, items)| !items.is_empty())
                .map(|(title, items)| Section { title, items, source: Some(self.config.id.clone()), ..Default::default() })
                .collect(),
            channel_id: Some(id.into()),
            subscribed: subscribed || e["saved"] == true,
            monthly_listeners: e["stats"]["monthlyListeners"].as_u64().map(|n| format!("{} monthly listeners", grouped(n))),
            ..Default::default()
        }
    }

    fn playlist_page(self: &Arc<Self>, id: &str) -> Result<Page> {
        if id == LIKED_ID {
            return Ok(Page { item: self.liked_item(), tracks: self.tracks(id)?, ..Default::default() });
        }
        let uri = format!("spotify:playlist:{id}");
        let first = self.query("fetchPlaylist", PLAYLIST_HASH, json!({ "uri": uri, "offset": 0, "limit": 100, "enableWatchFeedEntrypoint": false }))?;
        let header = &first["playlistV2"];
        let item = match self.playlist(header, Some(id)) {
            Some(p) => Item { author: p.subtitle.clone(), author_avatar: image(&header["ownerV2"]["data"]["avatar"]["sources"]), ..p },
            None => self.item(ItemKind::Playlist, id.into(), "Spotify playlist".into()),
        };
        let page = &header["content"];
        let mut tracks: Vec<Track> = list(&page["items"]).filter_map(|r| self.row(r)).collect();
        let mut offset = page["items"].as_array().map_or(0, Vec::len) as u64;
        let total = page["totalCount"].as_u64().unwrap_or(0);
        while offset > 0 && offset < total && offset < 10_000 {
            let data = self.query("fetchPlaylist", PLAYLIST_HASH, json!({ "uri": uri, "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": false }))?;
            let page = &data["playlistV2"]["content"];
            let rows = page["items"].as_array().map_or(0, Vec::len) as u64;
            tracks.extend(list(&page["items"]).filter_map(|r| self.row(r)));
            offset += rows;
            if rows == 0 || offset >= page["totalCount"].as_u64().unwrap_or(total) {
                break;
            }
        }
        Ok(Page { item, tracks, description: plain(header["description"].as_str()), ..Default::default() })
    }

    /// One of Home's personal sections: its playlists, under Spotify's own title.
    fn shelf(self: &Arc<Self>, uri: &str, fallback: &str) -> Result<Section> {
        let o = &self.opts;
        // `sp_t` is the web player's device cookie; Spotify answers without it.
        let vars = json!({ "uri": uri, "timeZone": o.time_zone, "sp_t": "", "country": o.country, "sectionItemsLimit": 20, "sectionItemsOffset": 0 });
        let data = self.query("homeSection", HOME_SECTION_HASH, vars)?;
        let sections = &data["homeSections"]["sections"];
        let mut seen = HashSet::new();
        let items = list(sections)
            .flat_map(|s| list(&s["sectionItems"]["items"]))
            .filter_map(|row| {
                let d = &row["content"]["data"];
                let p = self.playlist(d, None).filter(|p| p.id != DJ_ID && seen.insert(p.id.clone()))?;
                Some(Item { subtitle: plain(d["description"].as_str()).or(p.subtitle.clone()), ..p })
            })
            .collect();
        let title = text(&sections[0]["data"]["title"]["text"]).unwrap_or_else(|| fallback.into());
        Ok(Section { title, items, shelf: Some("mixes".into()), source: None })
    }

    fn new_releases(self: &Arc<Self>) -> Result<Section> {
        let vars = json!({ "offset": 0, "limit": 30, "onlyUnPlayedItems": false, "includedContentTypes": ["ALBUM"], "includeEpisodeContentRatingsV2": false });
        let data = self.query("queryWhatsNewFeed", NEW_HASH, vars)?;
        let mut seen = HashSet::new();
        let items = list(&data["whatsNewFeedItems"]["items"]).filter_map(|r| self.album(&r["content"]["data"])).filter(|i| seen.insert(i.id.clone())).collect();
        Ok(Section { title: "New releases".into(), items, shelf: Some("discover".into()), source: None })
    }
}

fn save(file: &std::path::Path, data: &Value) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(file.parent().expect("inside the snapshot dir"))?;
        let tmp = file.with_extension("tmp");
        std::fs::File::create(&tmp)?.write_all(data.to_string().as_bytes())?;
        std::fs::rename(tmp, file)
    };
    // Best effort: a snapshot only saves the next start a wait.
    let _ = write();
}

fn deltas(op: Value) -> Value {
    json!({ "deltas": [{ "ops": [op], "info": { "source": { "client": "WEBPLAYER" } } }] })
}

fn attributes(values: Value) -> Value {
    json!({ "kind": "UPDATE_LIST_ATTRIBUTES", "updateListAttributes": { "newAttributes": { "values": values, "noValue": [] } } })
}

fn add_op(uris: &[String], top: bool) -> Value {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().to_string();
    let items: Vec<Value> = uris.iter().map(|uri| json!({ "uri": uri, "attributes": { "timestamp": now } })).collect();
    let mut add = json!({ "items": items });
    add[if top { "addFirst" } else { "addLast" }] = true.into();
    json!({ "kind": "ADD", "add": add })
}

fn rem_op(uris: &[String]) -> Value {
    let items: Vec<Value> = uris.iter().map(|uri| json!({ "uri": uri })).collect();
    json!({ "kind": "REM", "rem": { "items": items, "itemsAsKey": true } })
}

fn mov_op((song, before): &crate::Move) -> Value {
    let item = |id: &str| json!({ "uri": format!("spotify:track:{id}") });
    let mut mov = json!({ "items": [item(song)] });
    match before {
        Some(b) => mov["addBeforeItem"] = item(b),
        None => mov["addLast"] = true.into(),
    }
    json!({ "kind": "MOV", "mov": mov })
}

fn track_uris(tracks: &[String]) -> Vec<String> {
    tracks.iter().map(|t| format!("spotify:track:{t}")).collect()
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn string(v: &Value) -> Option<String> {
    v.as_str().map(Into::into)
}
fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(Into::into)
}
fn id_of(e: &Value, kind: &str) -> Option<String> {
    let rest = e["uri"].as_str()?.strip_prefix("spotify:")?.strip_prefix(kind)?.strip_prefix(':')?;
    Some(rest.into())
}
/// The largest picture; sources without sizes keep their order.
fn image(sources: &Value) -> Option<String> {
    let width = |s: &&Value| s["width"].as_u64().or_else(|| s["maxWidth"].as_u64()).unwrap_or(0);
    text(&sources.as_array()?.iter().rev().max_by_key(width)?["url"])
}
fn names(artists: &Value) -> Vec<String> {
    list(&artists["items"]).filter_map(|a| text(&a["profile"]["name"])).collect()
}
fn year(e: &Value) -> Option<String> {
    e["date"]["year"].as_u64().map(|y| y.to_string()).or_else(|| Some(e["date"]["isoString"].as_str()?.chars().take(4).collect()))
}
fn date_key(e: &Value) -> String {
    if let Some(iso) = e["date"]["isoString"].as_str().filter(|s| s.len() >= 4) {
        return iso.chars().take(10).collect();
    }
    let y = e["date"]["year"].as_u64().unwrap_or(0);
    let m = e["date"]["month"].as_u64().unwrap_or(0);
    let d = e["date"]["day"].as_u64().unwrap_or(0);
    if y > 0 { format!("{y:04}-{m:02}-{d:02}") } else { String::new() }
}
fn line(parts: &[Option<String>]) -> Option<String> {
    let parts: Vec<&str> = parts.iter().flatten().map(String::as_str).filter(|s| !s.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
/// Descriptions and biographies carry links and HTML entities.
fn plain(s: Option<&str>) -> Option<String> {
    let mut rest = s?;
    let mut out = String::new();
    while let Some((before, tag)) = rest.split_once('<') {
        let Some((_, after)) = tag.split_once('>') else { break };
        out.push_str(before);
        rest = after;
    }
    out.push_str(rest);
    for (from, to) in [("&#x27;", "'"), ("&#39;", "'"), ("&#x2F;", "/"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        out = out.replace(from, to);
    }
    let out = out.trim();
    (!out.is_empty()).then(|| out.into())
}

/// Spotify's `color-lyrics` reply as LRC, timestamped when its lines are synced.
fn lrc(root: &Value) -> String {
    let lyrics = &root["lyrics"];
    let synced = lyrics["syncType"] == "LINE_SYNCED";
    let text: Vec<String> = list(&lyrics["lines"])
        .map(|l| {
            let words = l["words"].as_str().unwrap_or_default().replace('\u{266a}', "");
            match l["startTimeMs"].as_str().and_then(|s| s.parse::<u64>().ok()) {
                Some(ms) if synced => format!("[{:02}:{:02}.{:02}]{words}", ms / 60_000, ms / 1000 % 60, ms / 10 % 100),
                _ => words,
            }
        })
        .collect();
    let text = text.join("\n");
    if text.trim().is_empty() {
        String::new()
    } else {
        text
    }
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v > 0x7F {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn bytes_field(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.push(tag);
    varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// `collection2v2.WriteRequest`.
fn collection_write(user: &str, set: &str, uri: &str, on: bool, now: u64) -> Vec<u8> {
    let mut item = vec![];
    bytes_field(&mut item, 0x0A, uri.as_bytes());
    // added_at, or is_removed.
    item.push(if on { 0x10 } else { 0x18 });
    varint(&mut item, if on { now } else { 1 });
    let mut out = vec![];
    bytes_field(&mut out, 0x0A, user.as_bytes());
    bytes_field(&mut out, 0x12, set.as_bytes());
    bytes_field(&mut out, 0x1A, &item);
    out
}

/// `collection2v2.ContainsRequest`.
fn collection_contains(user: &str, set: &str, uri: &str) -> Vec<u8> {
    let mut out = vec![];
    bytes_field(&mut out, 0x0A, user.as_bytes());
    bytes_field(&mut out, 0x12, set.as_bytes());
    bytes_field(&mut out, 0x1A, uri.as_bytes());
    out
}

/// Field 1 (`found`, repeated bool) of `collection2v2.ContainsResponse`, packed or not.
fn decode_contains(mut b: &[u8]) -> bool {
    fn read(b: &mut &[u8]) -> Option<u64> {
        let mut out = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = b.split_first()?;
            *b = rest;
            out |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(out);
            }
        }
        None
    }
    fn take<'a>(b: &mut &'a [u8], n: u64) -> Option<&'a [u8]> {
        let n = usize::try_from(n).ok().filter(|&n| n <= b.len())?;
        let (head, rest) = b.split_at(n);
        *b = rest;
        Some(head)
    }
    let mut found = || -> Option<bool> {
        while !b.is_empty() {
            let tag = read(&mut b)?;
            let hit = match tag & 7 {
                0 => read(&mut b)? != 0,
                1 => take(&mut b, 8).map(|_| false)?,
                2 => {
                    let len = read(&mut b)?;
                    take(&mut b, len)?.first().is_some_and(|&v| v != 0)
                }
                5 => take(&mut b, 4).map(|_| false)?,
                _ => return None,
            };
            if hit && tag >> 3 == 1 {
                return Some(true);
            }
        }
        Some(false)
    };
    found().unwrap_or(false)
}

impl Source for Spotify {
    fn is_catalog(&self) -> bool {
        true
    }

    fn test(&self) -> Result<Account> {
        let premium = self.inner.tokens(true)?.premium;
        let data = self.inner.query("profileAttributes", PROFILE_HASH, json!({}))?;
        let profile = &data["me"]["profile"];
        let name = string(&profile["name"]).or_else(|| string(&profile["username"])).unwrap_or_else(|| "Spotify".into());
        Ok(Account { detail: format!("Signed in as {name}"), avatar: image(&profile["avatar"]["sources"]), premium })
    }

    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let inner = &self.inner;
        let field = match kind {
            ItemKind::Song => "tracksV2",
            ItemKind::Album => "albumsV2",
            ItemKind::Artist => "artists",
            ItemKind::Playlist => "playlists",
            _ => return Ok(vec![]),
        };
        let data = inner.query(
            "searchDesktop",
            SEARCH_HASH,
            json!({
                "searchTerm": query, "offset": page * 30, "limit": 30, "numberOfTopResults": 5, "includeAudiobooks": false,
                "includeArtistHasConcertsField": false, "includePreReleases": false, "includeLocalConcertsField": false, "includeAuthors": false,
            }),
        )?;
        Ok(list(&data["searchV2"][field]["items"])
            .filter_map(|e| match kind {
                ItemKind::Song => inner.track(&e["item"]["data"], None, None).map(|t| inner.song(t)),
                ItemKind::Album => inner.album(&e["data"]),
                ItemKind::Artist => inner.artist_item(&e["data"]),
                _ => inner.playlist(&e["data"], None),
            })
            .collect())
    }

    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        match kind {
            ItemKind::Album => self.inner.album_page(id),
            ItemKind::Artist => self.inner.artist_page(id),
            ItemKind::Playlist => self.inner.playlist_page(id),
            _ => Err(Error::Unsupported),
        }
    }

    fn stream(&self, id: &str) -> Result<Playback> {
        Ok(Playback::Spotify { track: id.into() })
    }

    /// The saved playlists, Spotify's own personal mixes and the new releases feed. One failing leaves the others.
    fn home(&self) -> Result<Vec<Section>> {
        let inner = &self.inner;
        if !inner.signed_in() {
            return Ok(vec![]);
        }
        let shelves: Vec<Result<Section>> = std::thread::scope(|s| {
            let jobs = [
                s.spawn(|| {
                    let items = inner.playlists_up_to(20)?.into_iter().take(20).collect();
                    Ok(Section { title: "Jump back in".into(), items, shelf: Some("continue".into()), source: None })
                }),
                s.spawn(|| inner.shelf(MADE_FOR_YOU, "Made for you")),
                s.spawn(|| inner.shelf(TOP_MIXES, "Your top mixes")),
                s.spawn(|| inner.new_releases()),
            ];
            jobs.into_iter().map(|j| j.join().unwrap_or(Err(Error::Server("Spotify Home failed".into())))).collect()
        });
        let mut out = vec![];
        let mut failed = None;
        for shelf in shelves {
            match shelf {
                Ok(s) if !s.items.is_empty() => out.push(Section { source: Some(inner.config.id.clone()), ..s }),
                Ok(_) => {}
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        match failed {
            Some(e) if out.is_empty() => Err(e),
            _ => Ok(out),
        }
    }

    fn library(&self) -> Option<&dyn Library> {
        self.inner.signed_in().then_some(self as &dyn Library)
    }

    fn favorites(&self) -> Option<&dyn Favorites> {
        self.inner.signed_in().then_some(self as &dyn Favorites)
    }
    fn playlists(&self) -> Option<&dyn Playlists> {
        self.inner.signed_in().then_some(self as &dyn Playlists)
    }
    fn images(&self) -> Option<&dyn Images> {
        self.inner.signed_in().then_some(self as &dyn Images)
    }
    fn radio(&self) -> Option<&dyn Radio> {
        Some(self)
    }
    fn lyrics(&self) -> Option<&dyn Lyrics> {
        Some(self)
    }
}

impl Library for Spotify {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>> {
        let inner = &self.inner;
        Ok(match kind {
            ItemKind::Song => inner.tracks(LIKED_ID)?.into_iter().map(|t| inner.song(t)).collect(),
            ItemKind::Playlist => inner.all_playlists()?,
            ItemKind::Album => inner.saved("Albums", 1_000)?.iter().filter_map(|r| inner.album(&r["data"])).collect(),
            ItemKind::Artist => inner.saved("Artists", 1_000)?.iter().filter_map(|r| inner.artist_item(&r["data"])).collect(),
            _ => vec![],
        })
    }
}

impl Favorites for Spotify {
    fn liked_id(&self) -> &str {
        LIKED_ID
    }

    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()> {
        let (set, what) = match kind {
            ItemKind::Song => ("collection", "track"),
            ItemKind::Album => ("collection", "album"),
            ItemKind::Artist => ("artist", "artist"),
            _ => return Err(Error::Unsupported),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let uri = format!("spotify:{what}:{id}");
        self.inner.collection("write", |user| collection_write(user, set, &uri, on, now)).map(drop)
    }
}

impl Playlists for Spotify {
    fn create(&self, title: &str, description: &str, tracks: &[String]) -> Result<String> {
        let inner = &self.inner;
        inner.username.as_deref().ok_or(Error::Auth)?;
        let mut values = json!({ "name": title, "formatAttributes": [], "pictureSize": [] });
        if !description.is_empty() {
            values["description"] = description.into();
        }
        let url = format!("{}/playlist/v2/playlist", inner.opts.spclient);
        let reply = inner.post_json(&url, json!({ "ops": [attributes(values)] }), "playlist creation")?;
        let uri = reply["uri"].as_str().unwrap_or_default().to_string();
        let id = uri.strip_prefix("spotify:playlist:").ok_or_else(|| Error::Server("Spotify returned no playlist id".into()))?;
        inner.rootlist(id, add_op(std::slice::from_ref(&uri), true))?;
        if let Err(e) = self.add(id, tracks, false) {
            // The caller tries again without the songs; don't leave this one behind.
            let _ = self.delete(id);
            return Err(e);
        }
        Ok(id.into())
    }

    fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.inner.change(id, attributes(json!({ "name": title })))
    }

    fn delete(&self, id: &str) -> Result<()> {
        if id == LIKED_ID {
            return Err(Error::Unsupported);
        }
        self.inner.rootlist(id, rem_op(&[format!("spotify:playlist:{id}")]))
    }

    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()> {
        if id == LIKED_ID {
            return Err(Error::Unsupported);
        }
        let uris = track_uris(tracks);
        let mut chunks: Vec<_> = uris.chunks(100).collect();
        // Each goes before the last one sent, so the last goes first.
        if top {
            chunks.reverse();
        }
        chunks.into_iter().try_for_each(|c| self.inner.change(id, add_op(c, top)))
    }

    fn remove(&self, id: &str, tracks: &[String]) -> Result<()> {
        if id == LIKED_ID {
            return Err(Error::Unsupported);
        }
        track_uris(tracks).chunks(100).try_for_each(|c| self.inner.change(id, rem_op(c)))
    }

    fn describe(&self, id: &str, text: &str) -> Result<()> {
        self.inner.change(id, attributes(json!({ "description": text })))
    }

    fn reorder(&self, id: &str, moves: &[crate::Move]) -> Result<()> {
        moves.iter().try_for_each(|m| self.inner.change(id, mov_op(m)))
    }
}

impl Images for Spotify {
    /// Upload the picture, register it to the playlist, then point the playlist at it.
    fn set_image(&self, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()> {
        if kind != ItemKind::Playlist || mime != "image/jpeg" || id == LIKED_ID {
            return Err(Error::Unsupported);
        }
        let inner = &self.inner;
        let url = format!("{}/v4/playlist", inner.opts.image_upload);
        let upload = Inner::json(inner.post(&url, mime, bytes, "cover upload")?)?;
        let token = text(&upload["uploadToken"]).ok_or_else(|| Error::Server("Spotify didn't take the picture".into()))?;
        let url = format!("{}/playlist/v2/playlist/{}/register-image", inner.opts.spclient, enc(id));
        let registered = inner.post_json(&url, json!({ "uploadToken": token }), "cover registration")?;
        let picture = text(&registered["picture"]).ok_or_else(|| Error::Server("Spotify didn't take the picture".into()))?;
        inner.change(id, attributes(json!({ "picture": picture, "formatAttributes": [], "pictureSize": [] })))
    }
}

impl Radio for Spotify {
    // An album gets its artist's radio, as in Spotify. Playlists give a station nothing here reads, so they are mixed.
    fn seeded(&self, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
        let what = match kind {
            ItemKind::Song => "track",
            ItemKind::Album => "album",
            ItemKind::Artist => "artist",
            _ => return Ok(None),
        };
        let path = format!("/inspiredby-mix/v2/seed_to_playlist/spotify:{what}:{}?response-format=json", enc(id));
        let station = self.inner.gated(format!("radio {what}:{id}"), Duration::from_secs(3600), move |inner| {
            let root = inner.optional(&path, "radio")?.unwrap_or_default();
            let id = list(&root["mediaItems"]).find_map(|m| m["uri"].as_str()?.strip_prefix("spotify:playlist:"));
            Ok(id.unwrap_or_default().into())
        })?;
        match station.as_str() {
            Some(s) if !s.is_empty() => self.inner.tracks(s).map(Some),
            _ => Ok(None),
        }
    }
}

impl Lyrics for Spotify {
    /// Kept a day. The album cover must be named or Spotify answers 404.
    fn lyrics(&self, id: &str, cover: Option<&str>) -> Option<String> {
        if !self.inner.signed_in() {
            return None;
        }
        // A row read this run remembers its cover; a restored queue only has the thumbnail, whose last segment is the image id.
        let known = self.inner.covers.held().get(id).cloned();
        let cover = known.or_else(|| cover?.rsplit('/').next().filter(|c| !c.is_empty()).map(enc));
        let image = cover.map(|c| format!("/image/spotify:image:{c}")).unwrap_or_default();
        let path = format!("/color-lyrics/v2/track/{}{image}?format=json&vocalRemoval=false&market=from_token", enc(id));
        let reply = self.inner.gated(format!("lyrics2 {id} {image}"), Duration::from_secs(24 * 3600), move |inner| {
            Ok(inner.optional(&path, "lyrics")?.map(|v| lrc(&v)).unwrap_or_default().into())
        });
        reply.ok()?.as_str().filter(|s| !s.is_empty()).map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protobuf_matches_spotifys_messages() {
        let item = |tail: &[u8]| {
            let mut out = b"\x0a\x10spotify:track:t1".to_vec();
            out.extend_from_slice(tail);
            out
        };
        let request = |item: Vec<u8>| {
            let mut out = b"\x0a\x05alice\x12\x0acollection\x1a".to_vec();
            out.push(item.len() as u8);
            out.extend(item);
            out
        };
        let add = item(&[0x10, 0x80, 0xE2, 0xCF, 0xAA, 0x06]);
        assert_eq!(collection_write("alice", "collection", "spotify:track:t1", true, 1_700_000_000), request(add));
        assert_eq!(collection_write("alice", "collection", "spotify:track:t1", false, 1_700_000_000), request(item(&[0x18, 0x01])));
        assert_eq!(collection_contains("a", "artist", "u"), b"\x0a\x01a\x12\x06artist\x1a\x01u");

        for (bytes, found) in [
            (&[0x08, 0x01][..], true),
            (&[0x08, 0x00], false),
            (&[0x0A, 0x01, 0x01], true),
            (&[0x0A, 0x01, 0x00], false),
            (&[], false),
            (&[0x0A, 0x00], false),
            (&[0x12, 0x02, 0x61, 0x62, 0x08, 0x01], true),
        ] {
            assert_eq!(decode_contains(bytes), found, "{bytes:?}");
        }
    }
}
