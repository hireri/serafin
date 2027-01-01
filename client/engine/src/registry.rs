//! The configured sources: their order (also which copy of a duplicate wins), and turning configs into live ones.

use serafin_sources::Held;
use crate::resolver::Resolver;
use crate::store::{Creds, SourceConfig, Store};
use crate::syncplay::SyncPlay;
use crate::{say, Java, Result};
use serafin_sources::youtube::{Options, YouTube};
use serafin_sources::{bandcamp::Bandcamp, jellyfin::Jellyfin, navidrome::Navidrome, soundcloud::SoundCloud, spotify, Config, Error, HttpStream, Id, Playback, Source};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const TYPES: [&str; 5] = ["navidrome", "jellyfin", "soundcloud", "bandcamp", "spotify"];
/// Exactly one each: listed from the start, turned off, and never added or removed.
const BUILT_IN: [(&str, &str); 3] = [("soundcloud", "SoundCloud"), ("bandcamp", "Bandcamp"), ("spotify", "Spotify")];

fn built_in(kind: &str) -> bool {
    BUILT_IN.iter().any(|(t, _)| *t == kind)
}

pub struct Live {
    pub id: String,
    pub name: String,
    pub source: Arc<dyn Source>,
    /// What only these two can do.
    pub youtube: Option<Arc<YouTube>>,
    jellyfin: Option<Arc<Jellyfin>>,
    syncplay: OnceLock<SyncPlay>,
}

impl Live {
    #[cfg(test)]
    pub fn fake(id: &str, source: impl Source + 'static) -> Arc<Self> {
        Arc::new(Self { id: id.into(), name: id.into(), source: Arc::new(source), youtube: None, jellyfin: None, syncplay: OnceLock::new() })
    }

    pub fn jellyfin(&self) -> Result<&Arc<Jellyfin>> {
        self.jellyfin.as_ref().ok_or_else(|| say(Error::Unsupported))
    }

    pub fn syncplay(&self) -> Result<&SyncPlay> {
        let server = self.jellyfin()?;
        Ok(self.syncplay.get_or_init(|| SyncPlay::new(server.clone())))
    }

    fn caps(&self) -> Vec<&'static str> {
        let s = &self.source;
        let yt = self.youtube.is_some();
        let mut caps = vec!["search", "home"];
        caps.extend(
            [
                ("library", s.library().is_some()),
                ("like", s.favorites().is_some()),
                ("playlist_write", s.playlists().is_some()),
                // Jellyfin only lets administrators edit one.
                ("playlist_describe", s.playlists().is_some() && self.jellyfin.is_none()),
                ("radio", s.radio().is_some()),
                ("image", s.images().is_some()),
                ("scrobble", s.reporter().is_some()),
                ("random", !s.is_catalog()),
                ("syncplay", self.jellyfin.is_some()),
                ("video", yt),
                ("history", yt),
            ]
            .iter()
            .filter(|(_, can)| *can)
            .map(|(cap, _)| *cap),
        );
        caps.sort();
        caps
    }
}

#[derive(Clone, Default)]
struct Tested {
    ok: bool,
    error: Option<String>,
    detail: Option<String>,
    avatar: Option<String>,
}

impl Tested {
    fn json(&self) -> Value {
        json!({ "ok": self.ok, "error": self.error, "detail": self.detail, "avatar": self.avatar })
    }
}

fn test(source: &dyn Source) -> Tested {
    match source.test() {
        Ok(a) => Tested { ok: true, detail: Some(a.detail), avatar: a.avatar, error: None },
        Err(e) => Tested { error: Some(say(e)), ..Default::default() },
    }
}

/// A new source or a change to one; only what is present changes.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Change {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub name: Option<String>,
    pub url: Option<String>,
    pub username: Option<String>,
    pub secret: Option<String>,
    pub enabled: Option<bool>,
    pub scrobble_via: Option<String>,
    pub home: Option<bool>,
    pub search: Option<bool>,
    pub shuffle: Option<bool>,
    pub likes_read_only: Option<bool>,
}

fn filled(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|s| !s.trim().is_empty()).cloned()
}

fn address(s: &str) -> String {
    s.trim().trim_end_matches('/').into()
}

pub struct Registry {
    store: Arc<Store>,
    http: ureq::Agent,
    java: Arc<Java>,
    helper: PathBuf,
    resolver: Option<Arc<Resolver>>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    tested: Mutex<HashMap<String, Tested>>,
}

impl Registry {
    pub fn new(store: Arc<Store>, http: ureq::Agent, java: Arc<Java>, helper: PathBuf) -> Self {
        let resolver = Resolver::find(&helper).map(Arc::new);
        Self { store, http, java, resolver, helper, live: Default::default(), tested: Default::default() }
    }

    /// Every source in order; YouTube Music is always among them.
    pub fn configs(&self) -> Result<Vec<SourceConfig>> {
        Ok(configs(&self.store.creds()?))
    }

    pub fn config(&self, id: &str) -> Result<SourceConfig> {
        self.configs()?.into_iter().find(|c| c.id == id).ok_or_else(|| "This source was removed".into())
    }

    pub fn enabled(&self) -> Result<Vec<(SourceConfig, Arc<Live>)>> {
        self.configs()?.into_iter().filter(|c| c.enabled).map(|c| Ok((c.clone(), self.live(&c)?))).collect()
    }

    /// The source for a request. Refuses one that is off, so nothing reaches its service.
    pub fn get(&self, id: &str) -> Result<Arc<Live>> {
        let c = self.config(id)?;
        if !c.enabled {
            return Err(format!("{} is turned off", c.name));
        }
        self.live(&c)
    }

    /// The source an item belongs to, and its id there.
    pub fn of(&self, full: &str) -> Result<(Arc<Live>, String)> {
        let configs = self.configs()?;
        let known = |s: &str| configs.iter().any(|c| c.id == s);
        if let Some((s, _)) = full.split_once(':').filter(|(s, _)| !known(s) && TYPES.contains(&s.split('-').next().unwrap_or(s))) {
            // Taken for a bare id it would be sent to YouTube.
            return Err(format!("The source of this item ({}) was removed", s.split('-').next().unwrap_or(s)));
        }
        let id = Id::parse(full, known);
        Ok((self.get(&id.source)?, id.raw))
    }

    /// Also for a source that is off, which only the settings and sign-in pages may ask for.
    pub fn live(&self, c: &SourceConfig) -> Result<Arc<Live>> {
        if let Some(l) = self.live.held().get(&c.id) {
            return Ok(l.clone());
        }
        let l = Arc::new(self.build(c)?);
        // Another thread may have built it meanwhile; everyone must share one, as it holds the session.
        Ok(self.live.held().entry(c.id.clone()).or_insert(l).clone())
    }

    /// The proxy is for YouTube only: a server at home must stay reachable.
    pub fn youtube_http(&self) -> Result<ureq::Agent> {
        match crate::settings::proxy(&self.store.prefs()) {
            Some(url) => Ok(agent().proxy(ureq::Proxy::new(url).map_err(|_| "The proxy address in Settings isn't valid")?).build()),
            None => Ok(self.http.clone()),
        }
    }

    fn build(&self, c: &SourceConfig) -> Result<Live> {
        let mut config = Config { id: c.id.clone(), name: c.name.clone(), url: c.url.clone(), username: c.username.clone(), secret: c.secret.clone() };
        let (mut youtube, mut jellyfin) = (None, None);
        let http = self.http.clone();
        let source: Arc<dyn Source> = match c.kind.as_str() {
            "youtube" => {
                config.secret = self.store.creds()?.youtube.map(|y| y.to_string());
                let (language, country) = crate::settings::locale(&self.store.prefs());
                let java = self.java.clone();
                let resolver = self.resolver.clone();
                let (store, via) = (self.store.clone(), self.youtube_http()?);
                let proxy = crate::settings::proxy(&self.store.prefs());
                let resolve = Box::new(move |id: &str| {
                    let s = match &resolver {
                        Some(r) => r.resolve(stream_request(&store, id, proxy.as_deref()).map_err(Error::Server)?, &via),
                        None => (java.call)("GET", &format!("/stream/{}", crate::enc(id)), None),
                    }
                    .map_err(Error::Server)?;
                    Ok(Playback::Http(http_stream(&s)))
                });
                let yt = Arc::new(YouTube::new(config, self.youtube_http()?, resolve, Options { language, country, ..Default::default() }));
                youtube = Some(yt.clone());
                yt
            }
            "spotify" => {
                let login = self.store.creds()?.spotify.map(|s| s["login"].clone()).filter(Value::is_object).map(|l| l.to_string());
                config.secret = login.clone();
                let login = login.unwrap_or_default();
                #[cfg(not(target_os = "ios"))]
                let mint = spotify::helper_mint(self.helper.clone(), login);
                #[cfg(target_os = "ios")]
                let mint: spotify::Mint = Box::new(move || match serafin_login::spotify::mint(&login) {
                    Ok(v) => spotify::tokens(&v),
                    Err(true) => Err(spotify::MintError::Rejected),
                    Err(false) => Err(spotify::MintError::Unavailable),
                });
                let options = spotify::Options {
                    snapshot_dir: Some(self.store.dir.join("cache/spotify")),
                    time_zone: iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into()),
                    country: crate::settings::system_locale().1.unwrap_or_else(|| "US".into()),
                    ..Default::default()
                };
                Arc::new(spotify::Spotify::new(config, http, mint, options))
            }
            "jellyfin" => {
                let j = Arc::new(Jellyfin::new(config, http));
                jellyfin = Some(j.clone());
                j
            }
            "navidrome" => Arc::new(Navidrome::new(config, http)),
            "bandcamp" => Arc::new(Bandcamp::new(config, http)),
            "soundcloud" => {
                let (store, id) = (self.store.clone(), c.id.clone());
                // Only over a sign-in that is there: one signed out meanwhile stays out.
                let sc = SoundCloud::new(config, http).with_keep(move |token| {
                    let saved = store.update(|creds| {
                        if let Some(secret) = creds.sources.iter_mut().find(|s| s.id == id).and_then(|s| s.secret.as_mut()) {
                            *secret = token.to_string();
                        }
                    });
                    if let Err(e) = saved {
                        eprintln!("soundcloud: couldn't save the renewed sign-in: {e}");
                    }
                });
                Arc::new(match &self.java.web {
                    Some(web) => sc.with_web(web.clone()),
                    None if self.helper.is_file() => sc.with_browser(self.helper.clone()),
                    None => sc,
                })
            }
            _ => return Err("Unknown kind of source".into()),
        };
        Ok(Live { id: c.id.clone(), name: c.name.clone(), source, youtube, jellyfin, syncplay: OnceLock::new() })
    }

    /// Forgets the live source, to be built again from its config.
    pub fn drop(&self, id: &str) {
        let old = self.live.held().remove(id);
        self.tested.held().remove(id);
        drop(old);
    }

    pub fn status(&self, c: &SourceConfig) -> Value {
        let live = self.live(c).ok();
        let tested = self.tested.held().get(&c.id).cloned();
        let status = tested.as_ref().map_or("unchecked", |t| if t.ok { "ok" } else { "error" });
        let t = tested.unwrap_or_default();
        json!({
            "id": c.id, "type": c.kind, "name": c.name,
            "kind": if live.as_ref().is_some_and(|l| l.source.is_catalog()) { "catalog" } else { "library" },
            "caps": live.map(|l| l.caps()).unwrap_or_default(),
            "enabled": c.enabled, "builtin": c.id == "yt", "singleton": built_in(&c.kind),
            "status": status, "error": t.error, "detail": t.detail, "avatarUrl": t.avatar,
            "url": c.url, "username": c.username, "secretSet": c.secret.as_ref().is_some_and(|s| !s.is_empty()),
            "scrobbleVia": c.scrobble_via, "home": c.home, "search": c.search, "shuffle": c.shuffle,
            "likesReadOnly": c.likes_read_only,
        })
    }

    pub fn list(&self) -> Result<Value> {
        Ok(self.configs()?.iter().map(|c| self.status(c)).collect())
    }

    pub fn test(&self, id: &str) -> Result<Value> {
        let live = self.live(&self.config(id)?)?;
        let t = test(&*live.source);
        // Kept for `rekey`, which renames the source at the next launch.
        if let Some(account) = live.jellyfin.as_ref().and_then(|j| j.user_id().ok()) {
            if self.config(id)?.account.as_deref() != Some(account.as_str()) {
                self.store.update(|c| c.sources.iter_mut().filter(|s| s.id == id).for_each(|s| s.account = Some(account.clone())))?;
            }
        }
        self.tested.held().insert(id.into(), t.clone());
        Ok(t.json())
    }

    /// For the form that adds a source: nothing is saved.
    pub fn try_out(&self, new: Change) -> Result<Value> {
        let kind = new.kind.unwrap_or_default().to_lowercase();
        let c = SourceConfig { url: new.url.as_deref().map(address), username: new.username, secret: new.secret, ..SourceConfig::new("test", &kind, &kind) };
        Ok(test(&*self.build(&c)?.source).json())
    }

    pub fn add(&self, new: Change) -> Result<Value> {
        let kind = new.kind.as_deref().unwrap_or_default().to_lowercase();
        if !TYPES.contains(&kind.as_str()) || built_in(&kind) {
            return Err("Only a Navidrome or Jellyfin server can be added; the other sources are built in".into());
        }
        let mut tag = [0; 2];
        getrandom::fill(&mut tag).map_err(say)?;
        let name = filled(&new.name).unwrap_or_else(|| format!("{}{}", kind[..1].to_uppercase(), &kind[1..]));
        let mut c = SourceConfig {
            url: filled(&new.url).map(|u| address(&u)),
            username: filled(&new.username),
            secret: new.secret.filter(|s| !s.is_empty()),
            enabled: new.enabled.unwrap_or(true),
            scrobble_via: new.scrobble_via.unwrap_or_else(|| "serafin".into()),
            ..SourceConfig::new(&format!("{kind}-{:02x}{:02x}", tag[0], tag[1]), &kind, &name)
        };
        // A server that can't be reached now keeps the random id until a later sign-in names the user.
        if kind == "jellyfin" {
            c.account = self.build(&c)?.jellyfin.and_then(|j| j.user_id().ok());
        }
        if let Some(id) = crate::rekey::id_for(&c).filter(|id| self.config(id).is_err()) {
            c.id = id;
        }
        self.store.update(|creds| {
            if creds.source_order.is_empty() {
                creds.source_order.push("yt".into());
            }
            creds.source_order.push(c.id.clone());
            creds.sources.push(c.clone());
        })?;
        self.test(&c.id)?;
        Ok(self.status(&c))
    }

    pub fn change(&self, id: &str, new: Change) -> Result<Value> {
        let current = self.config(id)?;
        if new.scrobble_via.as_deref().is_some_and(|v| v != "serafin" && v != "server") {
            return Err("scrobbleVia must be serafin or server".into());
        }
        // Only a different connection makes the live source and its last test out of date.
        let reconnect = new.url.is_some() || new.username.is_some() || new.secret.is_some();
        self.store.update(|creds| {
            if id == "yt" {
                creds.youtube_enabled = new.enabled.unwrap_or(creds.youtube_enabled);
                creds.youtube_home = new.home.unwrap_or(creds.youtube_home);
                creds.youtube_search = new.search.unwrap_or(creds.youtube_search);
                creds.youtube_shuffle = new.shuffle.unwrap_or(creds.youtube_shuffle);
                creds.youtube_likes_read_only = new.likes_read_only.unwrap_or(creds.youtube_likes_read_only);
                return;
            }
            // A built-in source is saved the first time it is changed.
            if !creds.sources.iter().any(|s| s.id == id) {
                creds.sources.push(current);
            }
            let Some(s) = creds.sources.iter_mut().find(|s| s.id == id) else { return };
            if new.url.is_some() || new.username.is_some() {
                s.account = None;
            }
            s.name = filled(&new.name).unwrap_or(std::mem::take(&mut s.name));
            s.url = new.url.as_deref().map(address).or(s.url.take());
            s.username = new.username.or(s.username.take());
            s.secret = match new.secret {
                Some(e) if e.is_empty() && built_in(&s.kind) => None,
                Some(new) if !new.is_empty() => Some(new),
                _ => s.secret.take(),
            };
            s.enabled = new.enabled.unwrap_or(s.enabled);
            s.scrobble_via = new.scrobble_via.unwrap_or(std::mem::take(&mut s.scrobble_via));
            s.home = new.home.unwrap_or(s.home);
            s.search = new.search.unwrap_or(s.search);
            s.shuffle = new.shuffle.unwrap_or(s.shuffle);
            s.likes_read_only = new.likes_read_only.unwrap_or(s.likes_read_only);
        })?;
        if reconnect {
            self.drop(id);
        }
        Ok(self.status(&self.config(id)?))
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        if id == "yt" || built_in(&self.config(id)?.kind) {
            return Err("This source is built in and can only be turned off".into());
        }
        self.store.update(|c| {
            c.sources.retain(|s| s.id != id);
            c.source_order.retain(|s| s != id);
        })?;
        self.drop(id);
        Ok(())
    }

    pub fn reorder(&self, order: Vec<String>) -> Result<Value> {
        self.store.update(|c| {
            let known: Vec<String> = configs(c).into_iter().map(|c| c.id).collect();
            let mut ids: Vec<String> = order.into_iter().filter(|id| known.contains(id)).collect();
            ids.extend(known);
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| seen.insert(id.clone()));
            c.source_order = ids;
        })?;
        self.list()
    }
}

fn configs(c: &Creds) -> Vec<SourceConfig> {
    let yt = SourceConfig { enabled: c.youtube_enabled, home: c.youtube_home, search: c.youtube_search, shuffle: c.youtube_shuffle, likes_read_only: c.youtube_likes_read_only, ..SourceConfig::new("yt", "youtube", "YouTube Music") };
    let missing = BUILT_IN.iter().filter(|(t, _)| !c.sources.iter().any(|s| s.kind == *t));
    let mut all: Vec<SourceConfig> = std::iter::once(yt)
        .chain(c.sources.iter().cloned())
        .chain(missing.map(|(t, name)| SourceConfig { enabled: false, ..SourceConfig::new(t, t, name) }))
        .collect();
    all.sort_by_key(|s| c.source_order.iter().position(|id| *id == s.id).unwrap_or(usize::MAX));
    all
}

pub fn agent() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(30)).timeout_write(Duration::from_secs(30))
}

/// The daemon's answer to `/stream`.
/// What `serafin-resolver` needs for one song, read now so a sign-in or setting change applies to the next one.
fn stream_request(store: &Store, id: &str, proxy: Option<&str>) -> crate::Result<Value> {
    let prefs = store.prefs();
    let (language, country) = crate::settings::locale(&prefs);
    let mut r = store.creds()?.youtube.filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    r["videoId"] = id.into();
    r["quality"] = prefs.str("audioQuality").unwrap_or("AUTO").into();
    r["language"] = language.into();
    r["country"] = country.into();
    r["proxy"] = proxy.into();
    Ok(r)
}

fn http_stream(s: &Value) -> HttpStream {
    let num = |k: &str| s[k].as_u64().and_then(|n| u32::try_from(n).ok());
    HttpStream {
        url: s["url"].as_str().unwrap_or_default().into(),
        headers: s["headers"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.into()))).collect(),
        mime: s["mimeType"].as_str().unwrap_or_default().into(),
        expires_in_secs: num("expiresInSeconds"),
        range_chunk: s["rangeChunkSizeBytes"].as_u64().filter(|n| *n > 0),
        duration_sec: num("durationSec"),
        bitrate: num("bitrate"),
        loudness_lufs: s["loudnessLufs"].as_f64(),
    }
}
