use super::lastfm::shown;
use super::Play;
use crate::store::{self, now_ms, Pref, Store};
use crate::{enc, say, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const API: &str = "https://api.listenbrainz.org/1";
const OAUTH: &str = "https://metabrainz.org/oauth2";
/// The registered redirect must match exactly, so the port is fixed.
const PORT: u16 = 43821;
const SCOPE: &str = "profile listenbrainz:submit-listens";
const NO_CLIENT: &str =
    "No ListenBrainz client id: set LISTENBRAINZ_CLIENT_ID and LISTENBRAINZ_CLIENT_SECRET (see listenbrainz.properties in the data folder)";
const ENABLED: &str = "listenbrainzScrobblingEnable";
const NOW_PLAYING: &str = "listenbrainzUseNowPlaying";
const UNEXPECTED: &str = "MetaBrainz sent an unexpected reply";

pub struct ListenBrainz {
    store: Arc<Store>,
    http: ureq::Agent,
    #[doc(hidden)]
    pub api: String,
    #[doc(hidden)]
    pub oauth: String,
    #[doc(hidden)]
    pub port: u16,
    /// The running sign-in's state and PKCE verifier.
    pending: Mutex<Option<(String, String)>>,
    /// The reply listener, numbered by sign-in; emptying the slot closes the port at once.
    listener: Mutex<Option<(u64, TcpListener)>>,
    starts: Mutex<u64>,
    error: Mutex<Option<String>>,
    refresh: Mutex<()>,
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(say)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&")
}

fn decode(s: &str) -> String {
    let mut out = vec![];
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut rest = bytes.clone();
                let hex = [rest.next(), rest.next()];
                match hex.map(|h| h.and_then(|h| (h as char).to_digit(16))) {
                    [Some(high), Some(low)] => {
                        bytes = rest;
                        (high * 16 + low) as u8
                    }
                    _ => b'%',
                }
            }
            b => b,
        });
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn expiry(token: &Value) -> u64 {
    now_ms().saturating_add(token["expires_in"].as_u64().unwrap_or(3600).saturating_mul(1000))
}

impl ListenBrainz {
    pub fn new(store: Arc<Store>, http: ureq::Agent) -> Self {
        Self {
            store,
            http,
            api: API.into(),
            oauth: OAUTH.into(),
            port: PORT,
            pending: Mutex::new(None),
            listener: Mutex::new(None),
            starts: Mutex::new(0),
            error: Mutex::new(None),
            refresh: Mutex::new(()),
        }
    }

    /// The client id and secret.
    fn client(&self) -> (String, String) {
        let bundled = format!(
            "LISTENBRAINZ_CLIENT_ID={}\nLISTENBRAINZ_CLIENT_SECRET={}",
            option_env!("LISTENBRAINZ_CLIENT_ID").unwrap_or_default(),
            option_env!("LISTENBRAINZ_CLIENT_SECRET").unwrap_or_default()
        );
        let key = |name| self.store.key(name, "listenbrainz.properties", Some(&bundled));
        (key("LISTENBRAINZ_CLIENT_ID"), key("LISTENBRAINZ_CLIENT_SECRET"))
    }

    fn redirect(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    /// GET without a body, POST with one. MetaBrainz's servers drop many new TLS connections during the handshake, before
    /// anything is sent, so connection failures (only) are safe to retry.
    fn send(&self, url: &str, headers: &[(&str, &str)], body: Option<&str>) -> Result<(u16, String)> {
        let mut request = self.http.request(if body.is_some() { "POST" } else { "GET" }, url).timeout(Duration::from_secs(15));
        for (k, v) in headers {
            request = request.set(k, v);
        }
        for attempt in 0.. {
            let sent = match body {
                Some(b) => request.clone().send_string(b),
                None => request.clone().call(),
            };
            match sent {
                Ok(r) | Err(ureq::Error::Status(_, r)) => return Ok((r.status(), r.into_string().unwrap_or_default())),
                Err(e) if e.kind() == ureq::ErrorKind::ConnectionFailed && attempt < 4 => std::thread::sleep(Duration::from_millis(300)),
                Err(_) => break,
            }
        }
        Err("Couldn't reach ListenBrainz".into())
    }

    fn token_request(&self, grant: &[(&str, &str)]) -> Result<(u16, Value)> {
        let (id, secret) = self.client();
        let mut pairs = vec![("client_id", id.as_str()), ("client_secret", secret.as_str())];
        pairs.extend_from_slice(grant);
        let headers = [("Content-Type", "application/x-www-form-urlencoded")];
        let (status, text) = self.send(&format!("{}/token", self.oauth), &headers, Some(&form(&pairs)))?;
        Ok((status, serde_json::from_str(&text).unwrap_or_default()))
    }

    pub fn get(&self) -> Result<Value> {
        let (id, secret) = self.client();
        let login = self.store.creds()?.listenbrainz;
        let p = self.store.prefs();
        Ok(json!({
            "configured": !id.is_empty() && !secret.is_empty(),
            "loggedIn": login.is_some(),
            "username": login.map(|l| l.username),
            "enabled": p.bool(ENABLED).unwrap_or(false),
            "nowPlaying": p.bool(NOW_PLAYING).unwrap_or(true),
            "error": *self.error.lock().unwrap(),
        }))
    }

    pub fn update(&self, body: &Value) -> Result<Value> {
        let flag = |name: &str| body[name].as_bool().map(Pref::Bool);
        self.store.update_prefs(|p| {
            p.set(ENABLED, flag("enabled"));
            p.set(NOW_PLAYING, flag("nowPlaying"));
        })?;
        self.get()
    }

    /// `{url}` of the page where the user approves the app; the reply arrives on a local port, or through `reply`.
    pub fn start(self: &Arc<Self>) -> Result<Value> {
        let (id, secret) = self.client();
        if id.is_empty() || secret.is_empty() {
            return Err(NO_CLIENT.into());
        }
        let (state, verifier) = (random()?, random()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &id),
            ("redirect_uri", &self.redirect()),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        self.listen()?;
        *self.error.lock().unwrap() = None;
        *self.pending.lock().unwrap() = Some((state, verifier));
        Ok(json!({ "url": format!("{}/authorize?{query}", self.oauth) }))
    }

    /// Answers one `/callback`, then closes; gives up after 5 minutes, or when a new sign-in or a logout takes the slot.
    fn listen(self: &Arc<Self>) -> Result<()> {
        let mut slot = self.listener.lock().unwrap();
        *slot = None;
        let busy = |_| format!("Port {} is in use, so ListenBrainz sign-in can't listen for the reply", self.port);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)).map_err(busy)?;
        listener.set_nonblocking(true).map_err(say)?;
        let mut starts = self.starts.lock().unwrap();
        *starts += 1;
        let number = *starts;
        *slot = Some((number, listener));
        let this = self.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                let accepted = {
                    let mut slot = this.listener.lock().unwrap();
                    let Some((_, listener)) = slot.as_ref().filter(|s| s.0 == number) else { return };
                    if Instant::now() > deadline {
                        *slot = None;
                        return;
                    }
                    listener.accept()
                };
                match accepted {
                    Ok((stream, _)) => {
                        if this.answer(stream, number) {
                            return;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Ok(())
    }

    /// True once the callback has been answered.
    fn answer(&self, stream: TcpStream, number: u64) -> bool {
        // Some systems hand the listener's non-blocking mode on to the connection.
        let ready = stream.set_nonblocking(false).and_then(|_| stream.set_read_timeout(Some(Duration::from_secs(5))));
        if ready.is_err() {
            return false;
        }
        let mut reader = BufReader::new(stream).take(16 * 1024);
        let mut first = String::new();
        if reader.read_line(&mut first).is_err() {
            return false;
        }
        // The headers must be read, or closing resets the connection before the browser has the page.
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
            line.clear();
        }
        let mut stream = reader.into_inner().into_inner();
        let target = first.split(' ').nth(1).unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != "/callback" {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return false;
        }
        {
            let mut slot = self.listener.lock().unwrap();
            if slot.as_ref().is_some_and(|s| s.0 == number) {
                *slot = None;
            }
        }
        let message = match self.reply(query) {
            Ok(()) => "Signed in. You can close this tab.".into(),
            Err(e) => format!("Sign-in failed: {e}"),
        };
        let message = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let body =
            format!("<!doctype html><meta charset=utf-8><title>Serafin</title><body style=\"font:16px sans-serif;padding:2em\">{message}</body>");
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        true
    }

    /// Completes the sign-in from the query on the redirect. Android catches the redirect itself and calls this.
    pub fn reply(&self, query: &str) -> Result<()> {
        let result = self.finish(query);
        if let Err(e) = &result {
            *self.error.lock().unwrap() = Some(e.clone());
        }
        result
    }

    fn finish(&self, query: &str) -> Result<()> {
        let get = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).map(|p| decode(p.1));
        let (code, verifier) = {
            let mut pending = self.pending.lock().unwrap();
            let Some((state, _)) = pending.as_ref() else { return Err("The sign-in took too long; start again".into()) };
            if get("state").as_ref() != Some(state) {
                return Err("The sign-in reply didn't match; start again".into());
            }
            let Some(code) = get("code") else {
                let why = get("error_description").or_else(|| get("error"));
                return Err(shown(why.as_deref()).unwrap_or_else(|| say("ListenBrainz sign-in was cancelled")));
            };
            (code, pending.take().map(|p| p.1).unwrap_or_default())
        };
        let redirect = self.redirect();
        let grant = [("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("code_verifier", &verifier)];
        let (status, token) = self.token_request(&grant)?;
        if !(200..300).contains(&status) {
            return Err(shown(token["error_description"].as_str()).unwrap_or_else(|| format!("MetaBrainz answered {status}")));
        }
        let (Some(access), Some(refresh)) = (token["access_token"].as_str(), token["refresh_token"].as_str()) else {
            return Err(UNEXPECTED.into());
        };
        let bearer = format!("Bearer {access}");
        let (status, text) = self.send(&format!("{}/userinfo", self.oauth), &[("Authorization", &bearer)], None)?;
        if !(200..300).contains(&status) {
            return Err(format!("Couldn't read your MetaBrainz profile ({status})"));
        }
        let info: Value = serde_json::from_str(&text).unwrap_or_default();
        let username = info["username"].as_str().ok_or(UNEXPECTED)?;
        let login = store::ListenBrainz { access: access.into(), refresh: refresh.into(), expires_at: expiry(&token), username: username.into() };
        self.store.update(|c| c.listenbrainz = Some(login))
    }

    /// The access token, refreshed first when it is about to expire. Refresh tokens rotate, so the new one is saved at once.
    fn token(&self) -> Result<Option<String>> {
        let _one = self.refresh.lock().unwrap();
        let Some(mut login) = self.store.creds()?.listenbrainz else { return Ok(None) };
        if login.expires_at.saturating_sub(now_ms()) > 60_000 {
            return Ok(Some(login.access));
        }
        let (status, token) = self.token_request(&[("grant_type", "refresh_token"), ("refresh_token", &login.refresh)])?;
        // A refused refresh token means the grant is gone; signing out lets the user sign in again. A server fault does not.
        if matches!(status, 400 | 401) {
            self.store.update(|c| c.listenbrainz = None)?;
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(format!("MetaBrainz answered {status}"));
        }
        login.access = token["access_token"].as_str().ok_or(UNEXPECTED)?.into();
        if let Some(rotated) = token["refresh_token"].as_str() {
            login.refresh = rotated.into();
        }
        login.expires_at = expiry(&token);
        let access = login.access.clone();
        // Not if the user signed out meanwhile.
        self.store.update(|c| {
            if let Some(current) = &mut c.listenbrainz {
                *current = login;
            }
        })?;
        Ok(Some(access))
    }

    pub fn logout(&self) -> Result<Value> {
        *self.listener.lock().unwrap() = None;
        *self.pending.lock().unwrap() = None;
        *self.error.lock().unwrap() = None;
        self.store.update(|c| c.listenbrainz = None)?;
        self.get()
    }

    fn submit(&self, kind: &str, play: &Play) -> Result<bool> {
        let p = self.store.prefs();
        if !p.bool(ENABLED).unwrap_or(false) || (kind == "playing_now" && !p.bool(NOW_PLAYING).unwrap_or(true)) {
            return Ok(false);
        }
        let Some(token) = self.token()? else { return Ok(false) };
        let mut info = json!({ "media_player": "Serafin", "submission_client": "Serafin" });
        if let Some(duration) = play.duration {
            info["duration"] = duration.into();
        }
        let mut track = json!({ "artist_name": play.artist, "track_name": play.track, "additional_info": info });
        if let Some(album) = &play.album {
            track["release_name"] = album.as_str().into();
        }
        let mut listen = json!({ "track_metadata": track });
        // playing_now must not carry listened_at.
        if kind == "single" {
            listen["listened_at"] = play.timestamp.unwrap_or_else(|| now_ms() / 1000).into();
        }
        let body = json!({ "listen_type": kind, "payload": [listen] }).to_string();
        let bearer = format!("Bearer {token}");
        let headers = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
        match self.send(&format!("{}/submit-listens", self.api), &headers, Some(&body))?.0 {
            200..=299 => Ok(true),
            status => Err(format!("ListenBrainz answered {status}")),
        }
    }

    /// Both say whether it was sent, as opposed to skipped by a setting or for want of a login.
    pub fn now_playing(&self, play: &Play) -> Result<bool> {
        self.submit("playing_now", play)
    }

    pub fn scrobble(&self, play: &Play) -> Result<bool> {
        self.submit("single", play)
    }
}
