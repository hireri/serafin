//! YouTube Music's pages, through the web client's API (`youtubei`). Audio is not resolved here: that stays with
//! InnerTubeX, handed in as [`Resolve`].
//!
//! `config.secret` is the saved sign-in, `{cookie, visitorData, dataSyncId}` JSON; without it only public pages work.

mod account;
mod feeds;
mod pages;
pub mod parse;
mod search;
pub use search::Suggestions;

use crate::*;
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io::BufReader;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ORIGIN: &str = "https://music.youtube.com";
const CLIENT_VERSION: &str = "1.20260707.12.00";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";

/// Turns a video id into something playable.
pub type Resolve = Box<dyn Fn(&str) -> Result<Playback> + Send + Sync>;

pub struct Options {
    pub api: String,
    pub language: String,
    pub country: String,
}

impl Default for Options {
    fn default() -> Self {
        Self { api: format!("{ORIGIN}/youtubei/v1"), language: "en".into(), country: "US".into() }
    }
}

#[derive(Default)]
struct Login {
    cookie: Option<String>,
    sapisid: Option<String>,
    visitor_data: Option<String>,
    data_sync_id: Option<String>,
}

impl Login {
    fn parse(secret: Option<&str>) -> Self {
        let saved: Value = secret.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let get = |k: &str| saved[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let cookie = get("cookie");
        let sapisid = cookie.as_deref().and_then(|c| {
            let find = |name: &str| c.split(';').find_map(|p| p.trim().split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v.to_string()));
            find("SAPISID").or_else(|| find("__Secure-3PAPISID"))
        });
        Self { cookie, sapisid, visitor_data: get("visitorData"), data_sync_id: get("dataSyncId").map(|id| channel_id(&id)) }
    }
}

/// The channel a `DATASYNC_ID` acts as: `channel||account` for a secondary channel, `account||` for the main one.
fn channel_id(data_sync_id: &str) -> String {
    data_sync_id.split("||").next().unwrap_or_default().to_string()
}

#[cfg(test)]
mod channel_tests {
    #[test]
    fn the_first_half_is_the_channel() {
        assert_eq!(super::channel_id("brand||user"), "brand");
        assert_eq!(super::channel_id("user||"), "user");
        assert_eq!(super::channel_id("plain"), "plain");
    }
}

pub struct YouTube {
    pub(crate) config: Config,
    http: ureq::Agent,
    opts: Options,
    login: Login,
    resolve: Resolve,
    /// Continuation tokens, so that page numbers can be turned back into them.
    pub(crate) continuations: Mutex<HashMap<String, String>>,
    /// The visitor data fetched when none is saved.
    visitor: OnceLock<Option<String>>,
    /// The player's signatureTimestamp and when it was read.
    pub(crate) sts: Mutex<Option<(Instant, u32)>>,
    /// Channel id to avatar URL.
    pub(crate) avatars: Mutex<HashMap<String, String>>,
    /// When the last write started; held while one runs.
    pub(crate) last_write: Mutex<Option<Instant>>,
}

impl YouTube {
    pub fn new(config: Config, http: ureq::Agent, resolve: Resolve, opts: Options) -> Self {
        let login = Login::parse(config.secret.as_deref());
        Self {
            config,
            http,
            opts,
            login,
            resolve,
            continuations: Default::default(),
            visitor: Default::default(),
            sts: Default::default(),
            avatars: Default::default(),
            last_write: Default::default(),
        }
    }

    /// The saved visitor data, else a fresh one, asked for once. Only YouTube itself is asked.
    fn visitor_data(&self) -> Option<&str> {
        let fetch = || self.opts.api.starts_with(ORIGIN).then(|| self.fetch_visitor_data()).flatten();
        self.login.visitor_data.as_deref().or_else(|| self.visitor.get_or_init(fetch).as_deref())
    }

    fn fetch_visitor_data(&self) -> Option<String> {
        let get = |url: String| self.http.get(&url).timeout(Duration::from_secs(4)).set("User-Agent", USER_AGENT).call().ok()?.into_string().ok();
        get(format!("{}/sw.js_data", self.web()))
            .and_then(|s| parse::sw_visitor_data(&s))
            .or_else(|| parse::page_visitor_data(&get(ORIGIN.into())?))
            // It goes into a header, so anything else would break every request.
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic()))
    }

    /// youtube.com's origin, beside YouTube Music's.
    pub(crate) fn web(&self) -> String {
        let api = self.opts.api.replace("//music.youtube.com", "//www.youtube.com");
        api.strip_suffix("/youtubei/v1").map(str::to_string).unwrap_or(api)
    }

    /// Asks youtube.com itself, signed out.
    pub(crate) fn post_web(&self, endpoint: &str, mut body: Value) -> Option<Value> {
        body["context"] = json!({ "client": { "clientName": "WEB", "clientVersion": "2.20250101.00.00", "hl": "en", "gl": "US" } });
        let request = self.http.post(&format!("{}/youtubei/v1/{endpoint}?prettyPrint=false", self.web()));
        let reply = request.timeout(std::time::Duration::from_secs(10)).set("Content-Type", "application/json").send_string(&body.to_string()).ok()?;
        serde_json::from_reader(reply.into_reader()).ok()
    }

    pub fn signed_in(&self) -> bool {
        self.login.sapisid.is_some()
    }

    /// POSTs `body` plus the client context to `endpoint` (`browse`, `search`, `next`, `like/like`, ...). With
    /// `login`, the request is made as the account, if there is one.
    pub(crate) fn post(&self, endpoint: &str, body: Value, login: bool) -> Result<Value> {
        let login = login && self.signed_in();
        let mut client = json!({ "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "gl": self.opts.country, "hl": self.opts.language });
        if let Some(v) = self.visitor_data() {
            client["visitorData"] = v.into();
        }
        let mut user = Map::new();
        if let Some(id) = self.login.data_sync_id.as_ref().filter(|_| login) {
            user.insert("onBehalfOfUser".into(), id.as_str().into());
        }
        let mut body = body;
        body["context"] = json!({ "client": client, "user": user });

        let request = self.request(&format!("{}/{endpoint}?prettyPrint=false", self.opts.api), login).set("Content-Type", "application/json");
        match request.send_string(&body.to_string()) {
            Ok(r) => serde_json::from_reader(BufReader::new(r.into_reader())).map_err(|_| Error::Server("YouTube Music sent an unreadable reply".into())),
            Err(ureq::Error::Status(401 | 403, _)) => Err(Error::Auth),
            Err(ureq::Error::Status(code, _)) => Err(Error::Server(format!("YouTube Music HTTP {code}"))),
            Err(_) => Err(Error::Unreachable),
        }
    }

    /// A POST to `url` with the web client's headers and, with `login`, the account's.
    pub(crate) fn request(&self, url: &str, login: bool) -> ureq::Request {
        let mut request = self
            .http
            .post(url)
            .timeout(Duration::from_secs(30))
            .set("User-Agent", USER_AGENT)
            .set("X-Goog-Api-Format-Version", "1")
            .set("X-YouTube-Client-Name", "67")
            .set("X-YouTube-Client-Version", CLIENT_VERSION)
            .set("Origin", ORIGIN)
            .set("X-Origin", ORIGIN)
            .set("Referer", "https://music.youtube.com/");
        if let Some(v) = self.visitor_data() {
            request = request.set("X-Goog-Visitor-Id", v);
        }
        if login {
            request = self.signed(request);
        }
        request
    }

    /// The account's headers, when there is one.
    pub(crate) fn signed(&self, request: ureq::Request) -> ureq::Request {
        let (Some(cookie), Some(sapisid)) = (&self.login.cookie, &self.login.sapisid) else { return request };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let hash: String = Sha1::digest(format!("{now} {sapisid} {ORIGIN}")).iter().map(|b| format!("{b:02x}")).collect();
        request.set("Cookie", cookie).set("X-Goog-AuthUser", "0").set("Authorization", &format!("SAPISIDHASH {now}_{hash}"))
    }

    pub(crate) fn browse(&self, browse_id: &str, params: Option<&str>) -> Result<Value> {
        let mut body = json!({ "browseId": browse_id });
        if let Some(p) = params {
            body["params"] = p.into();
        }
        self.post("browse", body, true)
    }
}

impl Source for YouTube {
    fn is_catalog(&self) -> bool {
        true
    }
    fn test(&self) -> Result<Account> {
        account::test(self)
    }
    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        search::search(self, query, kind, page)
    }
    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        pages::page(self, kind, id)
    }
    fn releases(&self, artist: &str) -> Result<Vec<Page>> {
        pages::releases(self, artist)
    }
    fn stream(&self, id: &str) -> Result<Playback> {
        (self.resolve)(id)
    }
    fn home(&self) -> Result<Vec<Section>> {
        feeds::home(self)
    }
    fn library(&self) -> Option<&dyn Library> {
        self.signed_in().then_some(self as &dyn Library)
    }
    fn favorites(&self) -> Option<&dyn Favorites> {
        self.signed_in().then_some(self as &dyn Favorites)
    }
    fn playlists(&self) -> Option<&dyn Playlists> {
        self.signed_in().then_some(self as &dyn Playlists)
    }
    fn images(&self) -> Option<&dyn Images> {
        self.signed_in().then_some(self as &dyn Images)
    }
    fn reporter(&self) -> Option<&dyn Reporter> {
        self.signed_in().then_some(self as &dyn Reporter)
    }
    fn radio(&self) -> Option<&dyn Radio> {
        Some(self)
    }
}

impl Library for YouTube {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>> {
        account::saved(self, kind)
    }
}
impl Favorites for YouTube {
    fn liked_id(&self) -> &str {
        "LM"
    }

    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()> {
        account::set_favorite(self, kind, id, on)
    }
}
impl Playlists for YouTube {
    fn create(&self, title: &str, description: &str, tracks: &[String]) -> Result<String> {
        account::create_playlist(self, title, description, tracks)
    }
    fn rename(&self, id: &str, title: &str) -> Result<()> {
        account::rename_playlist(self, id, title)
    }
    fn delete(&self, id: &str) -> Result<()> {
        account::delete_playlist(self, id)
    }
    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()> {
        account::add_to_playlist(self, id, tracks, top)
    }
    fn remove(&self, id: &str, tracks: &[String]) -> Result<()> {
        account::remove_from_playlist(self, id, tracks)
    }
    fn describe(&self, id: &str, text: &str) -> Result<()> {
        account::describe_playlist(self, id, text)
    }
    fn reorder(&self, id: &str, moves: &[crate::Move]) -> Result<()> {
        account::reorder_playlist(self, id, moves)
    }
}
impl Images for YouTube {
    fn set_image(&self, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()> {
        account::set_image(self, kind, id, bytes, mime)
    }
}
impl Radio for YouTube {
    fn seeded(&self, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
        feeds::radio(self, kind, id)
    }
}
impl Reporter for YouTube {
    fn report(&self, id: &str, event: Play) -> Result<()> {
        match event {
            Play::Finish { .. } => account::register_playback(self, id),
            _ => Ok(()),
        }
    }
}
