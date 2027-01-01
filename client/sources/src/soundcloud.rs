//! SoundCloud through the unofficial api-v2 the web player uses. `config.secret` is the optional `oauth_token` cookie
//! value: without it search, streaming and public pages work; with it likes, library and feed too.

use crate::navidrome::{list, net, str_of};
use crate::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The sidebar's "Liked songs", a virtual playlist.
const FAVORITES: &str = "favorites";
/// Prefix of the id of a track opened as a one-song album.
const SINGLE: &str = "t-";
/// How long a renewal that got nothing is left alone.
const RENEW_RETRY: Duration = Duration::from_secs(600);
const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

pub struct SoundCloud {
    config: Config,
    http: ureq::Agent,
    pub api: String,
    pub web: String,
    /// The login helper. It sends likes and follows from a real browser session, because DataDome (SoundCloud's bot
    /// protection) answers plain HTTP clients with a captcha on every mutation.
    pub helper: Option<PathBuf>,
    /// The host's own browser (Android), used instead of the helper.
    browser: Option<Arc<Web>>,
    client_id: Mutex<Option<String>>,
    /// The token in use, which outlives `config.secret`'s day, and when a renewal was last tried.
    session: Mutex<(String, Option<Instant>)>,
    keep: Option<Box<dyn Fn(&str) + Send + Sync>>,
    me: OnceLock<String>,
    /// One helper at a time: parallel ones each raise their own captcha and look like a bot.
    like_lock: Mutex<()>,
}

fn bad(what: &str) -> Error {
    Error::Server(what.into())
}

fn id_of(o: &Value) -> Option<String> {
    match &o["id"] {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        _ => str_of(o, "urn"),
    }
}

fn seconds(o: &Value) -> Option<u32> {
    o["duration"].as_u64().and_then(|ms| u32::try_from(ms / 1000).ok())
}

/// `aac_160k` -> 160.
fn kbps(preset: &Value) -> u32 {
    preset.as_str().and_then(|p| p.split('_').find_map(|w| w.strip_suffix('k')?.parse().ok())).unwrap_or(0)
}

fn large(url: &str) -> String {
    url.replace("-large", "-t300x300")
}

fn thumb(e: &Value) -> Option<String> {
    str_of(e, "artwork_url").or_else(|| str_of(&e["user"], "avatar_url")).or_else(|| str_of(e, "avatar_url")).map(|u| large(&u))
}

fn collection(v: &Value) -> impl Iterator<Item = &Value> {
    list(&v["collection"])
}

fn track(i: Item) -> Option<Track> {
    (i.kind == ItemKind::Song).then(|| Track {
        id: i.id,
        title: i.title,
        artists: i.subtitle.into_iter().collect(),
        duration_sec: i.duration_sec,
        thumbnail: i.thumbnail,
        source: i.source.unwrap_or_default(),
        artist_id: i.artist_id,
        ..Default::default()
    })
}

fn favorites_item() -> Item {
    Item { kind: ItemKind::Playlist, id: FAVORITES.into(), title: "Liked songs".into(), ..Default::default() }
}

fn year(p: &Page) -> u16 {
    p.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()?.parse().ok()).unwrap_or(0)
}

/// The script bundles the web player's page loads.
fn bundles(page: &str) -> impl DoubleEndedIterator<Item = &str> {
    page.split(|c: char| c == '"' || c == '\'' || c.is_whitespace()).filter(|u| u.starts_with("http") && u.contains("/assets/") && u.ends_with(".js"))
}

/// Whether a JWT's time is up, or within a minute. A token that says no time is left for SoundCloud to judge.
fn expired(token: &str) -> bool {
    use base64::Engine;
    let claims = token.split('.').nth(1).and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p).ok());
    let exp = claims.and_then(|c| serde_json::from_slice::<Value>(&c).ok()).and_then(|c| c["exp"].as_u64());
    exp.is_some_and(|exp| exp < SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 60)
}

/// Run on soundcloud.com: answers a token other than `old`, or nothing. The page may have renewed it by itself already.
fn renew_script(old: &str) -> String {
    let old = Value::from(old);
    format!("(async()=>{{const t=()=>(document.cookie.match(/(?:^|; )oauth_token=([^;]+)/)||[])[1]||'';try{{await new Promise(r=>setTimeout(r,2000));if(!t()||t()==={old})await fetch('/n/api/refresh-token',{{method:'POST',credentials:'include'}})}}catch(e){{}}W.done(t()==={old}?'':t())}})()")
}

/// `client_id:"..."` in a script.
fn find_client_id(script: &str) -> Option<String> {
    script.match_indices("client_id").find_map(|(at, key)| {
        let v = script[at + key.len()..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        let (id, _) = v.split_once('"')?;
        (id.len() >= 16 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| id.to_string())
    })
}

impl SoundCloud {
    pub fn new(config: Config, http: ureq::Agent) -> Self {
        Self {
            session: Mutex::new((config.secret.clone().unwrap_or_default(), None)),
            keep: None,
            config,
            http,
            api: "https://api-v2.soundcloud.com".into(),
            web: "https://soundcloud.com".into(),
            helper: std::env::var_os("SERAFIN_LOGIN_HELPER").map(PathBuf::from).filter(|p| p.is_file()),
            browser: None,
            client_id: Mutex::new(None),
            me: OnceLock::new(),
            like_lock: Mutex::new(()),
        }
    }

    /// Sends likes, follows and saves through this login helper.
    pub fn with_browser(mut self, helper: PathBuf) -> Self {
        self.helper = Some(helper);
        self
    }

    pub fn with_web(mut self, web: Arc<Web>) -> Self {
        self.browser = Some(web);
        self
    }

    /// Where a renewed token is saved.
    pub fn with_keep(mut self, keep: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.keep = Some(Box::new(keep));
        self
    }

    /// The mutation as a `fetch` from soundcloud.com in the host's browser, which shares the sign-in's cookies. A captcha is
    /// reported, not shown.
    fn in_page(&self, web: &Web, method: &str, path: &str, body: Option<&Value>, label: &str) -> Result<Option<String>> {
        let quote = |s: String| Value::from(s).to_string();
        let url = quote(format!("{}{path}?client_id={}", self.api, self.client_id()?));
        let auth = quote(format!("OAuth {}", self.token().unwrap_or_default()));
        let (kind, data) = body.map_or_else(Default::default, |b| (",'Content-Type':'application/json'", format!(",body:{}", quote(b.to_string()))));
        // Answers "200 <id of what it made>".
        let script = format!("(async()=>{{try{{await new Promise(r=>setTimeout(r,1500));const r=await fetch({url},{{method:'{method}',headers:{{Authorization:{auth}{kind}}},credentials:'include'{data}}});let i='';try{{i=(await r.json()).id||''}}catch(e){{}}W.done(r.status+' '+i)}}catch(e){{W.done('0 ')}}}})()");
        let _one = self.like_lock.lock().unwrap_or_else(|e| e.into_inner());
        let answer = web("https://soundcloud.com/", &script, 0, 30_000).unwrap_or_default();
        let (status, id) = answer.split_once(' ').unwrap_or((&answer, ""));
        match status.parse::<u16>().ok() {
            Some(200..=299) => Ok(Some(id.to_string()).filter(|i| !i.is_empty())),
            status => Err(Error::Server(format!("SoundCloud {label} failed: {}", status.map_or("no answer".into(), |s| format!("HTTP {s}"))))),
        }
    }

    fn signed_in(&self) -> bool {
        self.config.secret.as_deref().is_some_and(|t| !t.trim().is_empty())
    }

    /// The token to send, renewed first if its day is up.
    fn token(&self) -> Option<String> {
        if !self.signed_in() {
            return None;
        }
        let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if expired(&s.0) && s.1.is_none_or(|tried| tried.elapsed() > RENEW_RETRY) {
            s.1 = Some(Instant::now());
            if let Some(new) = self.renew(&s.0) {
                if let Some(keep) = &self.keep {
                    keep(&new);
                }
                s.0 = new;
            }
        }
        Some(s.0.clone())
    }

    /// Has the saved sign-in session get a new token, the way SoundCloud's own player does: its longer-lived cookie never
    /// leaves the browser. `None` on a host without one, or once that cookie is gone too.
    fn renew(&self, old: &str) -> Option<String> {
        let script = renew_script(old);
        let answer = match (&self.browser, &self.helper) {
            (Some(web), _) => web("https://soundcloud.com/", &script, 0, 30_000)?,
            (None, Some(helper)) => {
                let done = std::process::Command::new(helper).arg("soundcloud-run").env("SC_SCRIPT", script).output().ok()?;
                String::from_utf8(done.stdout).ok()?
            }
            _ => return None,
        };
        Some(answer.trim().to_string()).filter(|t| !t.is_empty())
    }

    fn fetch_text(&self, url: &str) -> Result<String> {
        match self.http.get(url).set("User-Agent", AGENT).timeout(Duration::from_secs(30)).call() {
            Ok(r) => r.into_string().map_err(|_| Error::Unreachable),
            Err(ureq::Error::Status(code, _)) => Err(Error::Server(format!("SoundCloud HTTP {code}"))),
            Err(e) => Err(net(e)),
        }
    }

    // ponytail: the fragile part. SoundCloud has no public API for new apps, so this scrapes the client_id out of the web
    // player's script bundles. If it stops working, fix `bundles` or `find_client_id` and nothing else.
    fn client_id(&self) -> Result<String> {
        let mut slot = self.client_id.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = &*slot {
            return Ok(id.clone());
        }
        let page = self.fetch_text(&self.web)?;
        let id = bundles(&page)
            .rev()
            .find_map(|b| self.fetch_text(b).map(|js| find_client_id(&js)).transpose())
            .unwrap_or_else(|| Err(bad("Could not find a SoundCloud client id")))?;
        *slot = Some(id.clone());
        Ok(id)
    }

    /// Adds client_id and the token; on 401/403 re-discovers the client_id once and retries. `path` may be a full URL
    /// from a reply, which must stay on the API so the token goes nowhere else.
    fn call(&self, method: &str, path: &str, params: &[(&str, &str)]) -> Result<ureq::Response> {
        self.call_with(method, path, params, None)
    }

    fn call_with(&self, method: &str, path: &str, params: &[(&str, &str)], body: Option<&Value>) -> Result<ureq::Response> {
        let url = match path.strip_prefix('/') {
            Some(_) => format!("{}{path}", self.api),
            None if path.strip_prefix(&self.api).is_some_and(|rest| rest.starts_with('/')) => path.to_string(),
            None => return Err(bad("SoundCloud sent an unexpected address")),
        };
        let once = |id: &str| {
            let mut r = self.http.request(method, &url).set("User-Agent", AGENT).timeout(Duration::from_secs(30)).query("client_id", id);
            for (k, v) in params {
                r = r.query(k, v);
            }
            if let Some(t) = self.token() {
                r = r.set("Authorization", &format!("OAuth {t}"));
            }
            let sent = match body {
                Some(b) => r.set("Content-Type", "application/json").send_string(&b.to_string()),
                None => r.call(),
            };
            match sent {
                Ok(r) | Err(ureq::Error::Status(_, r)) => Ok(r),
                Err(e) => Err(net(e)),
            }
        };
        let id = self.client_id()?;
        let r = once(&id)?;
        if !matches!(r.status(), 401 | 403) {
            return Ok(r);
        }
        {
            let mut slot = self.client_id.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref() == Some(&id) {
                *slot = None;
            }
        }
        once(&self.client_id()?)
    }

    fn get_with(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let r = self.call("GET", path, params)?;
        match r.status() {
            200..=299 => serde_json::from_reader(std::io::BufReader::new(r.into_reader())).map_err(|_| bad("SoundCloud sent an unexpected reply")),
            401 if self.signed_in() => Err(bad("SoundCloud rejected the token")),
            code => Err(Error::Server(format!("SoundCloud HTTP {code}"))),
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.get_with(path, &[])
    }

    fn me(&self) -> Result<String> {
        if !self.signed_in() {
            return Err(Error::Unsupported);
        }
        if let Some(id) = self.me.get() {
            return Ok(id.clone());
        }
        let id = id_of(&self.get("/me")?).ok_or_else(|| bad("SoundCloud returned no user"))?;
        Ok(self.me.get_or_init(|| id).clone())
    }

    /// Maps a track, set or user, unwrapping the `{track|playlist: ...}` envelopes of feeds and likes.
    fn item(&self, o: &Value) -> Option<Item> {
        let e = [&o["track"], &o["playlist"]].into_iter().find(|v| v.is_object()).unwrap_or(o);
        let user = &e["user"];
        let base = Item { id: id_of(e)?, thumbnail: thumb(e), source: Some(self.config.id.clone()), ..Default::default() };
        Some(match e["kind"].as_str()? {
            "track" => {
                Item { title: str_of(e, "title")?, subtitle: str_of(user, "username"), duration_sec: seconds(e), artist_id: id_of(user), ..base }
            }
            "user" => Item { kind: ItemKind::Artist, title: str_of(e, "username")?, ..base },
            kind @ ("playlist" | "system-playlist") => Item {
                kind: if e["is_album"] == true { ItemKind::Album } else { ItemKind::Playlist },
                title: str_of(e, "title")?,
                subtitle: str_of(user, "username"),
                thumbnail: base.thumbnail.clone().or_else(|| list(&e["tracks"]).find_map(thumb)),
                artist_id: id_of(user),
                savable: self.signed_in() && kind == "playlist",
                ..base
            },
            _ => return None,
        })
    }

    fn items(&self, v: &Value) -> Vec<Item> {
        collection(v).filter_map(|o| self.item(o)).collect()
    }

    /// A set with its tracks; past the first few SoundCloud returns id-only stubs, filled in via /tracks?ids=.
    fn set(&self, id: &str) -> Result<Page> {
        let system = id.contains(':');
        let p = self.get(&format!("/{}/{id}", if system { "system-playlists" } else { "playlists" }))?;
        let stubs: Vec<String> = list(&p["tracks"]).filter(|t| !t["title"].is_string()).filter_map(id_of).collect();
        let mut full = HashMap::new();
        for ids in stubs.chunks(50) {
            let reply = self.get_with("/tracks", &[("ids", &ids.join(","))])?;
            full.extend(list(&reply).filter_map(|o| Some((id_of(o)?, o.clone()))));
        }
        let tracks = list(&p["tracks"]).filter_map(|t| self.item(id_of(t).and_then(|i| full.get(&i)).unwrap_or(t))).filter_map(track).collect();
        let user = &p["user"];
        let mut item = self.item(&p).ok_or_else(|| bad("SoundCloud returned no playlist"))?;
        let owned = !system && self.signed_in() && item.kind == ItemKind::Playlist && id_of(user) == Some(self.me()?);
        item.author = str_of(user, "username");
        item.author_avatar = str_of(user, "avatar_url").map(|u| large(&u));
        item.mine = owned;
        item.editable = owned;
        item.savable &= !system && !owned;
        Ok(Page { item, description: str_of(&p, "description"), tracks, ..Default::default() })
    }

    /// A track released on its own, as a one-song album.
    fn single(&self, o: &Value) -> Option<Page> {
        let i = self.item(o)?;
        let item = Item {
            kind: ItemKind::Album,
            id: format!("{SINGLE}{}", i.id),
            savable: self.signed_in(),
            release_kind: Some("Single".into()),
            ..i.clone()
        };
        Some(Page { item, tracks: track(i).into_iter().collect(), ..Default::default() })
    }

    fn liked_songs(&self) -> Result<Page> {
        let raw = self.pages(&format!("/users/{}/track_likes", self.me()?))?;
        let tracks = raw.iter().filter_map(|o| self.item(o)).filter_map(track).collect();
        Ok(Page { item: favorites_item(), tracks, ..Default::default() })
    }

    fn artist(&self, id: &str) -> Result<Page> {
        let token = self.signed_in();
        let (u, top, albums, playlists, subscribed) = std::thread::scope(|s| {
            let u = s.spawn(|| self.get(&format!("/users/{id}")));
            let top = s.spawn(|| {
                let first = self.get_with(&format!("/users/{id}/toptracks"), &[("limit", "10")]).map(|r| self.items(&r));
                match first {
                    Ok(t) if !t.is_empty() => Ok(t),
                    _ => self.get_with(&format!("/users/{id}/tracks"), &[("limit", "10")]).map(|r| self.items(&r)),
                }
            });
            let albums = s.spawn(|| self.pages(&format!("/users/{id}/albums")).map(|v| v.iter().filter_map(|o| self.item(o)).collect::<Vec<_>>()));
            let playlists = s.spawn(|| {
                self.pages(&format!("/users/{id}/playlists_without_albums")).map(|v| v.iter().filter_map(|o| self.item(o)).collect::<Vec<_>>())
            });
            let subscribed = token && self.call("GET", &format!("/me/followings/{id}"), &[]).is_ok_and(|r| (200..300).contains(&r.status()));
            (
                u.join().unwrap_or(Err(Error::Unreachable)),
                top.join().unwrap_or(Err(Error::Unreachable)),
                albums.join().unwrap_or(Err(Error::Unreachable)),
                playlists.join().unwrap_or(Err(Error::Unreachable)),
                subscribed,
            )
        });
        let u = u?;
        let sections = [("Top songs", top?), ("Albums", albums?), ("Playlists", playlists?)];
        Ok(Page {
            item: self.item(&u).ok_or_else(|| bad("SoundCloud returned no user"))?,
            description: str_of(&u, "description"),
            sections: sections
                .into_iter()
                .filter(|(_, items)| !items.is_empty())
                .map(|(title, items)| Section { title: title.into(), items, ..Default::default() })
                .collect(),
            channel_id: token.then(|| id.to_string()),
            subscribed,
            ..Default::default()
        })
    }

    /// Follows `next_href` so long catalogues are complete. ponytail: capped at 20 pages of 50.
    fn pages(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = vec![];
        let mut r = self.get_with(path, &[("limit", "50")])?;
        for _ in 0..20 {
            out.extend(collection(&r).cloned());
            match str_of(&r, "next_href") {
                Some(next) => r = self.get(&next)?,
                None => break,
            }
        }
        Ok(out)
    }

    fn mutate(&self, path: &str, on: bool, label: &str) -> Result<()> {
        self.write(if on { "PUT" } else { "DELETE" }, path, None, label).map(drop)
    }

    /// Sends a change, and returns the id of what it made or changed if SoundCloud names it.
    fn write(&self, method: &str, path: &str, body: Option<&Value>, label: &str) -> Result<Option<String>> {
        let failed = |why: String| Error::Server(format!("SoundCloud {label} failed{why}"));
        if let Some(web) = &self.browser {
            return self.in_page(&**web, method, path, body, label);
        }
        let Some(helper) = &self.helper else {
            let r = self.call_with(method, path, &[], body)?;
            return match r.status() {
                200..=299 => Ok(r.into_json::<Value>().ok().and_then(|v| id_of(&v))),
                status => Err(failed(format!(": HTTP {status}"))),
            };
        };
        let client_id = self.client_id()?;
        let _one = self.like_lock.lock().unwrap_or_else(|e| e.into_inner());
        // The helper's output can quote URLs, so only the id in it is passed on.
        let done = std::process::Command::new(helper)
            .args(["soundcloud-req", method, path])
            .env("SC_TOKEN", self.token().unwrap_or_default())
            .env("SC_CLIENT_ID", client_id)
            .env("SC_BODY", body.map(Value::to_string).unwrap_or_default())
            .output()
            .map_err(|_| failed(": the login helper did not start".into()))?;
        if done.status.success() {
            Ok(String::from_utf8_lossy(&done.stdout).lines().find_map(|l| l.strip_prefix("id ").map(String::from)))
        } else {
            Err(failed(String::new()))
        }
    }

    fn edit(&self, id: &str, what: Value) -> Result<()> {
        if id == FAVORITES || id.contains(':') {
            return Err(Error::Unsupported);
        }
        self.write("PUT", &format!("/playlists/{id}"), Some(&json!({ "playlist": what })), "playlist change").map(drop)
    }

    /// Changes the list of songs, which SoundCloud only takes whole.
    fn songs(&self, id: &str, change: impl FnOnce(&mut Vec<String>)) -> Result<()> {
        let p = self.get(&format!("/playlists/{id}"))?;
        let old: Vec<String> = list(&p["tracks"]).filter_map(id_of).collect();
        // Writing the list back without them would take them off.
        if p["track_count"].as_u64().is_some_and(|n| n as usize > old.len()) {
            return Err(bad("Some songs on this playlist can't be read from SoundCloud, so changing it here would remove them"));
        }
        let mut new = old.clone();
        change(&mut new);
        if new == old {
            return Ok(());
        }
        self.edit(id, json!({ "tracks": numbers(&new) }))
    }
}

/// Song ids as the numbers they are there.
fn numbers(ids: &[String]) -> Vec<u64> {
    ids.iter().filter_map(|i| i.parse().ok()).collect()
}

impl Playlists for SoundCloud {
    fn create(&self, title: &str, description: &str, tracks: &[String]) -> Result<String> {
        let new = json!({ "playlist": { "title": title, "description": description, "sharing": "private", "tracks": numbers(tracks) } });
        self.write("POST", "/playlists", Some(&new), "playlist creation")?.ok_or_else(|| bad("SoundCloud returned no playlist id"))
    }

    fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.edit(id, json!({ "title": title }))
    }

    fn delete(&self, id: &str) -> Result<()> {
        if id == FAVORITES || id.contains(':') {
            return Err(Error::Unsupported);
        }
        self.write("DELETE", &format!("/playlists/{id}"), None, "playlist deletion").map(drop)
    }

    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()> {
        self.songs(id, |all| {
            let new: Vec<String> = tracks.iter().filter(|t| !all.contains(t)).cloned().collect();
            let at = if top { 0 } else { all.len() };
            all.splice(at..at, new);
        })
    }

    fn remove(&self, id: &str, tracks: &[String]) -> Result<()> {
        self.songs(id, |all| all.retain(|t| !tracks.contains(t)))
    }

    fn describe(&self, id: &str, text: &str) -> Result<()> {
        self.edit(id, json!({ "description": text }))
    }

    fn reorder(&self, id: &str, moves: &[crate::Move]) -> Result<()> {
        self.songs(id, |all| moves.iter().for_each(|m| { crate::shift(all, m, |t, id| t == id); }))
    }
}

impl Source for SoundCloud {
    fn is_catalog(&self) -> bool {
        true
    }

    fn test(&self) -> Result<Account> {
        if self.signed_in() {
            let me = self.get("/me")?;
            Ok(Account {
                avatar: str_of(&me, "avatar_url").map(|u| large(&u)),
                ..Account::new(format!("Signed in as {}", me["username"].as_str().unwrap_or("?")))
            })
        } else {
            self.get_with("/search/tracks", &[("q", "a"), ("limit", "1")])?;
            Ok(Account::new("Not signed in (search and streaming only)"))
        }
    }

    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let path = match kind {
            ItemKind::Song => "/search/tracks",
            ItemKind::Album => "/search/albums",
            ItemKind::Playlist => "/search/playlists_without_albums",
            ItemKind::Artist => "/search/users",
            _ => return Ok(vec![]),
        };
        let r = self.get_with(path, &[("q", query), ("limit", "30"), ("offset", &(page * 30).to_string())])?;
        Ok(self.items(&r))
    }

    fn page(&self, kind: ItemKind, id: &str) -> Result<Page> {
        match kind {
            ItemKind::Album => match id.strip_prefix(SINGLE) {
                Some(t) => self.single(&self.get(&format!("/tracks/{t}"))?).ok_or_else(|| bad("SoundCloud returned no track")),
                None => self.set(id),
            },
            ItemKind::Playlist if id == FAVORITES => self.liked_songs(),
            ItemKind::Playlist => self.set(id),
            ItemKind::Artist => self.artist(id),
            _ => Err(Error::Unsupported),
        }
    }

    fn stream(&self, id: &str) -> Result<Playback> {
        let t = self.get(&format!("/tracks/{id}"))?;
        let of = |protocol: &'static str| list(&t["media"]["transcodings"]).filter(move |c| c["format"]["protocol"] == protocol);
        let mime = |c: &Value| c["format"]["mime_type"].as_str().unwrap_or("audio/mpeg").to_string();
        let progressive = of("progressive").next();
        // Most tracks are HLS-only fMP4 AAC. Encrypted variants have other protocol names, so they never match.
        let best = || of("hls").filter(|c| mime(c).starts_with("audio/mp4")).min_by_key(|c| std::cmp::Reverse(kbps(&c["preset"])));
        let chosen = progressive.or_else(best).ok_or_else(|| bad("This track is not playable (DRM-protected or no supported format)"))?;
        let resolve = str_of(chosen, "url").ok_or_else(|| bad("SoundCloud returned no media url"))?;
        let media = self.get_with(&resolve, &[("track_authorization", t["track_authorization"].as_str().unwrap_or_default())])?;
        let stream = HttpStream {
            url: str_of(&media, "url").ok_or_else(|| bad("SoundCloud returned no media url"))?,
            headers: vec![("User-Agent".into(), AGENT.into())],
            mime: mime(chosen),
            expires_in_secs: Some(1800),
            duration_sec: seconds(&t),
            bitrate: Some(kbps(&chosen["preset"]) * 1000).filter(|b| *b > 0),
            ..Default::default()
        };
        Ok(if progressive.is_some() { Playback::Http(stream) } else { Playback::Hls(HttpStream { mime: "audio/mp4".into(), ..stream }) })
    }

    fn home(&self) -> Result<Vec<Section>> {
        let section = |title: &str, shelf: &str, items: Vec<Item>| {
            (!items.is_empty()).then(|| Section { title: title.into(), items, shelf: Some(shelf.into()), source: Some(self.config.id.clone()) })
        };
        let shelf = |title, path: &str, limit| section(title, "recent", self.items(&self.get_with(path, &[("limit", limit)]).ok()?));
        let mut out = vec![];
        if self.signed_in() {
            out.extend(shelf("Your feed", "/stream", "30"));
            out.extend(self.me().ok().and_then(|me| shelf("Your likes", &format!("/users/{me}/track_likes"), "20")));
        }
        // ponytail: api-v2 /charts answers {} without a browser session, so curated selections are the only anonymous home.
        if let Ok(r) = self.get_with("/mixed-selections", &[("limit", "10")]) {
            out.extend(
                collection(&r).take(8).filter_map(|s| section(s["title"].as_str().unwrap_or("Selection"), "discover", self.items(&s["items"]))),
            );
        }
        Ok(out)
    }

    fn library(&self) -> Option<&dyn Library> {
        self.signed_in().then_some(()).map(|_| self as &dyn Library)
    }

    fn favorites(&self) -> Option<&dyn Favorites> {
        self.signed_in().then_some(()).map(|_| self as &dyn Favorites)
    }

    fn playlists(&self) -> Option<&dyn Playlists> {
        self.signed_in().then_some(()).map(|_| self as &dyn Playlists)
    }

    fn radio(&self) -> Option<&dyn Radio> {
        Some(self)
    }

    /// Fast release list: albums & artist playlists without N+1 set fetches, plus loose tracks already populated as singles.
    fn releases(&self, artist: &str) -> Result<Vec<Page>> {
        let (user, albums, playlists, tracks) = std::thread::scope(|s| {
            let user = s.spawn(|| self.get(&format!("/users/{artist}")));
            let albums = s.spawn(|| self.pages(&format!("/users/{artist}/albums")));
            let playlists = s.spawn(|| self.pages(&format!("/users/{artist}/playlists_without_albums")));
            let tracks = s.spawn(|| self.pages(&format!("/users/{artist}/tracks")));
            (
                user.join().unwrap_or(Err(Error::Unreachable)),
                albums.join().unwrap_or(Err(Error::Unreachable)),
                playlists.join().unwrap_or(Err(Error::Unreachable)),
                tracks.join().unwrap_or(Err(Error::Unreachable)),
            )
        });
        let name = str_of(&user?, "username");
        let dated = |o: &Value| {
            let year = str_of(o, "release_date").or_else(|| str_of(o, "created_at")).map(|d| d.chars().take(4).collect());
            let parts: Vec<String> = name.clone().into_iter().chain(year).collect();
            Some(parts.join(" · "))
        };
        let mut seen = HashSet::new();
        let mut listed = albums?;
        listed.extend(playlists?);
        listed.retain(|s| id_of(s).is_some_and(|id| seen.insert(id)));
        let mut in_sets = HashSet::new();
        let mut out = vec![];
        for s in &listed {
            for t in list(&s["tracks"]) {
                if let Some(tid) = id_of(t) {
                    in_sets.insert(tid);
                }
            }
            if let Some(mut item) = self.item(s) {
                item.kind = ItemKind::Album;
                item.subtitle = dated(s);
                item.release_kind = Some("Album".into());
                out.push(Page { item, ..Default::default() });
            }
        }
        for t in tracks? {
            if id_of(&t).is_some_and(|id| !in_sets.contains(&id)) {
                if let Some(mut p) = self.single(&t) {
                    p.item.subtitle = dated(&t);
                    out.push(p);
                }
            }
        }
        out.sort_by_key(|p| std::cmp::Reverse(year(p)));
        Ok(out)
    }

    /// Every album, the artist's own playlists and every upload that is in neither (shown as one-track "singles"),
    /// newest first.
    fn discography(&self, artist: &str) -> Result<Vec<Page>> {
        let name = str_of(&self.get(&format!("/users/{artist}"))?, "username");
        let dated = |o: &Value| {
            let year = str_of(o, "release_date").or_else(|| str_of(o, "created_at")).map(|d| d.chars().take(4).collect());
            let parts: Vec<String> = name.clone().into_iter().chain(year).collect();
            Some(parts.join(" · "))
        };
        let mut seen = HashSet::new();
        let mut listed = self.pages(&format!("/users/{artist}/albums"))?;
        listed.extend(self.pages(&format!("/users/{artist}/playlists_without_albums"))?);
        listed.retain(|s| id_of(s).is_some_and(|id| seen.insert(id)));
        let mut out: Vec<Page> = vec![];
        // Four at a time, so a long discography doesn't flood the server.
        for chunk in listed.chunks(4) {
            std::thread::scope(|scope| {
                let jobs: Vec<_> = chunk.iter().map(|s| scope.spawn(move || self.set(&id_of(s)?).ok())).collect();
                for (job, s) in jobs.into_iter().zip(chunk) {
                    if let Ok(Some(mut p)) = job.join() {
                        p.item.subtitle = dated(s);
                        out.push(p);
                    }
                }
            });
        }
        out.retain(|p| p.item.kind == ItemKind::Album || p.tracks.iter().all(|t| t.artist_id.as_deref() == Some(artist)));
        let in_sets: HashSet<String> = out.iter().flat_map(|p| p.tracks.iter().map(|t| t.id.clone())).collect();
        for t in self.pages(&format!("/users/{artist}/tracks"))? {
            if id_of(&t).is_some_and(|id| !in_sets.contains(&id)) {
                if let Some(mut p) = self.single(&t) {
                    p.item.subtitle = dated(&t);
                    out.push(p);
                }
            }
        }
        out.sort_by_key(|p| std::cmp::Reverse(year(p)));
        Ok(out)
    }
}

impl Library for SoundCloud {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>> {
        let me = self.me()?;
        let page = |path: &str| Ok::<_, Error>(self.pages(&format!("/users/{me}/{path}"))?.iter().filter_map(|o| self.item(o)).collect::<Vec<_>>());
        let liked_sets = |of: ItemKind| Ok::<_, Error>(page("playlist_likes")?.into_iter().filter(move |i| i.kind == of));
        let mut all = match kind {
            ItemKind::Song => page("track_likes")?,
            ItemKind::Artist => page("followings")?,
            ItemKind::Playlist => {
                let mut all = vec![favorites_item()];
                all.extend(page("playlists_without_albums")?.into_iter().map(|i| Item { mine: true, editable: true, savable: false, ..i }));
                all.extend(liked_sets(kind)?);
                all
            }
            ItemKind::Album => {
                let mut all = page("albums")?;
                all.extend(liked_sets(kind)?);
                all
            }
            _ => vec![],
        };
        let mut seen = HashSet::new();
        all.retain(|i| seen.insert(i.id.clone()));
        Ok(all)
    }
}

impl Favorites for SoundCloud {
    fn liked_id(&self) -> &str {
        FAVORITES
    }

    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()> {
        let like = |track: &str| self.mutate(&format!("/users/{}/track_likes/{track}", self.me()?), on, "like");
        match kind {
            ItemKind::Song => like(id),
            ItemKind::Artist => {
                self.me()?;
                self.mutate(&format!("/me/followings/{id}"), on, "follow")
            }
            ItemKind::Album if id.starts_with(SINGLE) => like(&id[SINGLE.len()..]),
            ItemKind::Album | ItemKind::Playlist if id != FAVORITES && !id.contains(':') => {
                self.mutate(&format!("/users/{}/playlist_likes/{id}", self.me()?), on, "save")
            }
            _ => Err(Error::Unsupported),
        }
    }
}

impl Radio for SoundCloud {
    /// Songs and artists have stations; albums and playlists have none.
    fn seeded(&self, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>> {
        let station = |of: &str| Ok::<_, Error>(self.set(&format!("soundcloud:system-playlists:{of}-stations:{id}"))?.tracks);
        Ok(match kind {
            ItemKind::Song => Some(match station("track") {
                Ok(t) => t,
                Err(_) => {
                    let r = self.get_with(&format!("/tracks/{id}/related"), &[("limit", "30")])?;
                    self.items(&r).into_iter().filter_map(track).collect()
                }
            }),
            ItemKind::Artist => Some(station("artist")?),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_token_past_its_time_is_expired() {
        // {"exp":1}, {"exp":99999999999}, and one that isn't a JWT.
        assert!(super::expired("x.eyJleHAiOjF9.y"));
        assert!(!super::expired("x.eyJleHAiOjk5OTk5OTk5OTk5fQ.y"));
        assert!(!super::expired("2-123456-789-abcdef"));
    }
}
