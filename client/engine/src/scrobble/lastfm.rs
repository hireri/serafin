use super::Play;
use serafin_sources::Web;
use crate::store::{self, AppKey, Pref, Store};
use crate::{enc, say, Result};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const API: &str = "https://ws.audioscrobbler.com/2.0/";
const AGENT: &str = "Metrolist (https://github.com/MetrolistGroup/Metrolist)";
const NO_KEY: &str = "No Last.fm API key: set LASTFM_API_KEY and LASTFM_SECRET (see lastfm.properties in the data folder)";
const ENABLED: &str = "lastfmScrobblingEnable";
const NOW_PLAYING: &str = "lastfmUseNowPlaying";
const SEND_LIKES: &str = "lastfmUseSendLikes";
const DELAY_PERCENT: &str = "scrobbleDelayPercent";
const MIN_DURATION: &str = "scrobbleMinSongDuration";
const DELAY_SECONDS: &str = "scrobbleDelaySeconds";

pub struct LastFm {
    store: Arc<Store>,
    http: ureq::Agent,
    /// `serafin-login`, whose webview can read the profile picture; the API no longer has it.
    helper: PathBuf,
    /// The host's own browser (Android), used instead of the helper.
    web: Option<Arc<Web>>,
    #[doc(hidden)]
    pub api: String,
    /// The request token of the running sign-in.
    pending: Mutex<Option<String>>,
    avatar_tried: AtomicBool,
}

/// A service's own error message, if it is fit to show: short and without addresses.
pub(super) fn shown(message: Option<&str>) -> Option<String> {
    message.filter(|m| !m.is_empty() && m.len() <= 200 && !m.contains("://")).map(str::to_string)
}

/// Every method but `start` and the three that send returns the same object as `get`.
impl LastFm {
    pub fn new(store: Arc<Store>, http: ureq::Agent, helper: PathBuf, web: Option<Arc<Web>>) -> Self {
        Self { store, http, helper, web, api: API.into(), pending: Mutex::new(None), avatar_tried: AtomicBool::new(false) }
    }

    /// The user's own key wins over the environment, which wins over `lastfm.properties`, which wins over the built-in one.
    fn keys(&self) -> Result<(String, String)> {
        if let Some(k) = self.store.creds()?.lastfm_app {
            return Ok((k.api_key, k.secret));
        }
        let bundled = format!(
            "LASTFM_API_KEY={}\nLASTFM_SECRET={}",
            option_env!("LASTFM_API_KEY").unwrap_or_default(),
            option_env!("LASTFM_SECRET").unwrap_or_default()
        );
        let key = |name| self.store.key(name, "lastfm.properties", Some(&bundled));
        Ok((key("LASTFM_API_KEY"), key("LASTFM_SECRET")))
    }

    /// The HTTP status and the reply.
    fn call(&self, method: &str, extra: &[(&str, String)]) -> Result<(u16, Value)> {
        let (key, secret) = self.keys()?;
        let mut params = vec![("method", method.to_string()), ("api_key", key)];
        params.extend_from_slice(extra);
        params.sort_by(|a, b| a.0.cmp(b.0));
        let plain: String = params.iter().flat_map(|(k, v)| [*k, v.as_str()]).collect();
        let sig: String = Md5::digest(plain + &secret).iter().map(|b| format!("{b:02x}")).collect();
        params.push(("api_sig", sig));
        params.push(("format", "json".into()));
        let form: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let request = self.http.post(&self.api).set("User-Agent", AGENT).timeout(Duration::from_secs(15));
        let reply = match request.send_form(&form) {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(_) => return Err("Last.fm is unreachable".into()),
        };
        let status = reply.status();
        Ok((status, reply.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()))
    }

    pub fn get(&self) -> Result<Value> {
        let creds = self.store.creds()?;
        if let Some(c) = creds.lastfm.as_ref().filter(|c| c.avatar.is_none()) {
            self.refresh_avatar(&c.username);
        }
        let (key, secret) = self.keys()?;
        let p = self.store.prefs();
        let c = creds.lastfm.as_ref();
        Ok(json!({
            "configured": !key.is_empty() && !secret.is_empty(),
            "customKey": creds.lastfm_app.is_some(),
            "loggedIn": c.is_some(),
            "username": c.map(|c| &c.username),
            "avatarUrl": c.and_then(|c| c.avatar.as_ref()),
            "enabled": p.bool(ENABLED).unwrap_or(false),
            "nowPlaying": p.bool(NOW_PLAYING).unwrap_or(true),
            "sendLikes": p.bool(SEND_LIKES).unwrap_or(false),
            "delayPercent": p.float(DELAY_PERCENT).unwrap_or(0.5),
            "minDuration": p.int(MIN_DURATION).unwrap_or(30),
            "delaySeconds": p.int(DELAY_SECONDS).unwrap_or(180),
        }))
    }

    /// The profile page sits behind a browser challenge, so a webview (the host's, or the login helper's) reads the picture;
    /// once per sign-in.
    fn refresh_avatar(&self, user: &str) {
        if (self.web.is_none() && !self.helper.is_file()) || self.avatar_tried.swap(true, Ordering::SeqCst) {
            return;
        }
        let (store, helper, web, user) = (self.store.clone(), self.helper.clone(), self.web.clone(), user.to_string());
        std::thread::spawn(move || {
            let url = match web {
                Some(web) => {
                    let name: String = user.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect();
                    let script = r#"(()=>{const m=document.querySelector('meta[property="og:image"]');if(m&&m.content)W.done(m.content)})()"#;
                    web(&format!("https://www.last.fm/user/{name}"), script, 1000, 30_000)
                }
                None => std::process::Command::new(helper)
                    .args(["lastfm-avatar", &user])
                    .env("METROLIST_DATA", &store.dir)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
            };
            let Some(url) = url else { return eprintln!("last.fm avatar: no picture came") };
            if url.starts_with("https://") {
                let saved = store.update(|c| {
                    if let Some(l) = c.lastfm.as_mut().filter(|l| l.username == user) {
                        l.avatar = Some(url);
                    }
                });
                if let Err(e) = saved {
                    eprintln!("last.fm avatar: {e}");
                }
            }
        });
    }

    fn forget(&self) {
        *self.pending.lock().unwrap() = None;
        self.avatar_tried.store(false, Ordering::SeqCst);
    }

    /// `{apiKey, secret}`; both empty goes back to the built-in key.
    pub fn set_key(&self, body: &Value) -> Result<Value> {
        let part = |name: &str| body[name].as_str().unwrap_or_default().trim().to_string();
        let (api_key, secret) = (part("apiKey"), part("secret"));
        if api_key.is_empty() != secret.is_empty() {
            return Err("Enter both the API key and the secret".into());
        }
        // A session belongs to the key that made it.
        self.store.update(|c| {
            c.lastfm_app = (!api_key.is_empty()).then_some(AppKey { api_key, secret });
            c.lastfm = None;
        })?;
        self.forget();
        self.get()
    }

    pub fn update(&self, body: &Value) -> Result<Value> {
        let percent = body["delayPercent"].as_f64().map(|v| v as f32);
        if percent.is_some_and(|v| !(0.3..=0.95).contains(&v)) {
            return Err("delayPercent must be between 0.3 and 0.95".into());
        }
        let int = |name: &str, min: i64, max: i64| match body[name].as_i64() {
            Some(v) if v < min || v > max => Err(format!("{name} must be between {min} and {max}")),
            v => Ok(v.map(|v| Pref::Int(v as i32))),
        };
        let (min, secs) = (int("minDuration", 0, 600)?, int("delaySeconds", 30, 600)?);
        let flag = |name: &str| body[name].as_bool().map(Pref::Bool);
        self.store.update_prefs(|p| {
            p.set(ENABLED, flag("enabled"));
            p.set(NOW_PLAYING, flag("nowPlaying"));
            p.set(SEND_LIKES, flag("sendLikes"));
            p.set(DELAY_PERCENT, percent.map(Pref::Float));
            p.set(MIN_DURATION, min);
            p.set(DELAY_SECONDS, secs);
        })?;
        self.get()
    }

    /// `{url}` of the page where the user approves the app.
    pub fn start(&self) -> Result<Value> {
        let (key, secret) = self.keys()?;
        if key.is_empty() || secret.is_empty() {
            return Err(NO_KEY.into());
        }
        let (_, reply) = self.call("auth.getToken", &[])?;
        let token = reply["token"].as_str().ok_or_else(|| shown(reply["message"].as_str()).unwrap_or_else(|| say("Last.fm is unreachable")))?;
        *self.pending.lock().unwrap() = Some(token.to_string());
        Ok(json!({ "url": format!("https://www.last.fm/api/auth/?api_key={}&token={}", enc(&key), enc(token)) }))
    }

    pub fn finish(&self) -> Result<Value> {
        let token = self.pending.lock().unwrap().clone().ok_or("Start the sign-in first")?;
        let unconfirmed = "Last.fm has not confirmed the sign-in yet: approve it in your browser, then try again";
        let (_, reply) = self.call("auth.getSession", &[("token", token)]).map_err(|_| say(unconfirmed))?;
        let (Some(session), Some(username)) = (reply["session"]["key"].as_str(), reply["session"]["name"].as_str()) else {
            return Err(unconfirmed.into());
        };
        self.store.update(|c| c.lastfm = Some(store::LastFm { session: session.into(), username: username.into(), avatar: None }))?;
        self.forget();
        self.get()
    }

    pub fn logout(&self) -> Result<Value> {
        self.store.update(|c| c.lastfm = None)?;
        self.avatar_tried.store(false, Ordering::SeqCst);
        self.get()
    }

    /// False when a setting or the missing login says to skip.
    fn send(&self, gate: Option<(&str, bool)>, method: &str, mut extra: Vec<(&str, String)>) -> Result<bool> {
        let p = self.store.prefs();
        let Some(login) = self.store.creds()?.lastfm else { return Ok(false) };
        if !p.bool(ENABLED).unwrap_or(false) || gate.is_some_and(|(key, default)| !p.bool(key).unwrap_or(default)) {
            return Ok(false);
        }
        extra.push(("sk", login.session));
        match self.call(method, &extra)?.0 {
            200..=299 => Ok(true),
            status => Err(format!("Last.fm answered {status}")),
        }
    }

    /// These three say whether it was sent, as opposed to skipped by a setting or for want of a login.
    pub fn now_playing(&self, play: &Play) -> Result<bool> {
        let mut extra = vec![("artist", play.artist.clone()), ("track", play.track.clone())];
        extra.extend(play.album.clone().map(|a| ("album", a)));
        extra.extend(play.duration.map(|d| ("duration", d.to_string())));
        self.send(Some((NOW_PLAYING, true)), "track.updateNowPlaying", extra)
    }

    pub fn scrobble(&self, play: &Play) -> Result<bool> {
        let at = play.timestamp.unwrap_or_else(|| store::now_ms() / 1000);
        let mut extra = vec![("artist[0]", play.artist.clone()), ("track[0]", play.track.clone()), ("timestamp[0]", at.to_string())];
        extra.extend(play.album.clone().map(|a| ("album[0]", a)));
        extra.extend(play.duration.map(|d| ("duration[0]", d.to_string())));
        self.send(None, "track.scrobble", extra)
    }

    pub fn love(&self, play: &Play) -> Result<bool> {
        let method = if play.love.unwrap_or(true) { "track.love" } else { "track.unlove" };
        self.send(Some((SEND_LIKES, false)), method, vec![("artist", play.artist.clone()), ("track", play.track.clone())])
    }
}
