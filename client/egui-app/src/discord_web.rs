// Discord presence without the desktop client: OAuth2 (PKCE, no secret) sign-in, then the activity as a "headless session", plain
// requests that carry no online/idle status. The gateway below (Metrolist's way) always carries one; only the probe example uses it.
// Discord doesn't document `sdk.social_layer_presence` or either route outside its own SDK, so this can stop working.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

const SCOPES: &str = "openid sdk.social_layer_presence";
const API: &str = "https://discord.com/api/v10";
const GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";

/// One sign-in attempt: open `url`, then hand the redirect's `code` and `state` to [`Login::exchange`].
pub struct Login {
    pub url: String,
    pub state: String,
    verifier: String,
}

#[derive(Clone)]
pub struct Token {
    pub access: String,
    pub refresh: String,
    /// Seconds the access token was issued for.
    pub expires_in: u64,
}

fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(B64.encode(b))
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Login {
    pub fn new(app_id: &str, redirect: &str) -> Result<Self, String> {
        let (verifier, state) = (random()?, random()?);
        let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
        let url = format!(
            "https://discord.com/oauth2/authorize?client_id={app_id}&response_type=code&redirect_uri={}&scope={}&state={state}&code_challenge_method=S256&code_challenge={challenge}",
            enc(redirect),
            enc(SCOPES),
        );
        Ok(Login { url, state, verifier })
    }

    pub fn exchange(&self, app_id: &str, redirect: &str, code: &str) -> Result<Token, Fail> {
        token(&[("client_id", app_id), ("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect), ("code_verifier", &self.verifier)])
    }
}

/// Why Discord didn't take a request.
#[derive(Debug, PartialEq)]
pub enum Fail {
    /// The token isn't accepted (any more).
    Auth,
    /// The request itself was refused: bad sign-in, expired session or a field it doesn't like.
    Bad(String),
    /// Asked to slow down for this long.
    Wait(Duration),
    /// No connection or trouble at Discord.
    Other(String),
}

fn fail(code: u16, retry_after: Option<&str>, body: String) -> Fail {
    match code {
        401 => Fail::Auth,
        429 => Fail::Wait(Duration::from_secs_f32(retry_after.and_then(|s| s.parse::<f32>().ok()).filter(|s| s.is_finite()).unwrap_or(5.).clamp(1., 600.))),
        400 | 404 => Fail::Bad(body),
        _ => Fail::Other(format!("Discord answered {code}: {body}")),
    }
}

fn call(method: &str, path: &str, access: Option<&str>, send: impl FnOnce(ureq::Request) -> Result<ureq::Response, ureq::Error>) -> Result<Value, Fail> {
    let mut r = ureq::request(method, &format!("{API}{path}")).timeout(Duration::from_secs(10)).set("User-Agent", "Serafin");
    if let Some(t) = access {
        r = r.set("Authorization", &format!("Bearer {t}"));
    }
    match send(r) {
        // Deleting and revoking answer with nothing.
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(code, r)) => {
            let wait = r.header("Retry-After").map(str::to_owned);
            Err(fail(code, wait.as_deref(), r.into_string().unwrap_or_default()))
        }
        Err(e) => Err(Fail::Other(e.to_string())),
    }
}

pub fn refresh(app_id: &str, refresh: &str) -> Result<Token, Fail> {
    token(&[("client_id", app_id), ("grant_type", "refresh_token"), ("refresh_token", refresh)])
}

pub fn revoke(app_id: &str, refresh: &str) -> Result<(), Fail> {
    call("POST", "/oauth2/token/revoke", None, |r| r.send_form(&[("client_id", app_id), ("token", refresh), ("token_type_hint", "refresh_token")])).map(drop)
}

fn token(form: &[(&str, &str)]) -> Result<Token, Fail> {
    let v = call("POST", "/oauth2/token", None, |r| r.send_form(form))?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    if s("access_token").is_empty() {
        return Err(Fail::Other("Discord sent no token".into()));
    }
    Ok(Token { access: s("access_token"), refresh: s("refresh_token"), expires_in: v["expires_in"].as_u64().unwrap_or(0) })
}

/// The signed-in user, as Discord's API describes one.
pub fn me(access: &str) -> Result<Value, Fail> {
    call("GET", "/users/@me", Some(access), |r| r.call())
}

/// Shows `activity`, in place of what `session` showed. Returns the session, which Discord drops by itself after 20 minutes.
pub fn show(access: &str, session: Option<&str>, activity: &Value) -> Result<String, Fail> {
    let mut body = json!({ "activities": [activity] });
    if let Some(s) = session {
        body["token"] = json!(s);
    }
    let v = call("POST", "/users/@me/headless-sessions", Some(access), |r| r.send_json(body))?;
    v["token"].as_str().or(session).map(str::to_owned).ok_or_else(|| Fail::Other("Discord sent no session".into()))
}

pub fn hide(access: &str, session: &str) -> Result<(), Fail> {
    call("POST", "/users/@me/headless-sessions/delete", Some(access), |r| r.send_json(json!({ "token": session }))).map(drop)
}

/// The `d` of a presence update. Never "online": that would show the user as there when only their phone's music is.
pub fn presence(status: &str, activities: Vec<Value>) -> Value {
    json!({ "since": 0, "afk": true, "status": status, "activities": activities })
}

/// A live connection. Closing it (or dropping after `close`) ends the session, and the activity with it.
pub struct Gateway {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    beat_every: Duration,
    next_beat: Instant,
    acked: bool,
    seq: Option<u64>,
}

impl Gateway {
    /// Connects and identifies with `identify`, which is the identify `d` without the token.
    // ponytail: no RESUME, a dropped connection identifies again; add resume if reconnects ever hit the identify limit.
    pub fn connect(access: &str, mut identify: Value) -> Result<Self, String> {
        let (ws, _) = tungstenite::connect(GATEWAY_URL).map_err(|e| e.to_string())?;
        match ws.get_ref() {
            MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(Duration::from_millis(200))),
            MaybeTlsStream::Rustls(s) => s.get_ref().set_read_timeout(Some(Duration::from_millis(200))),
            _ => Ok(()),
        }
        .map_err(|e| e.to_string())?;
        let mut g = Gateway { ws, beat_every: Duration::from_secs(41), next_beat: Instant::now() + Duration::from_secs(10), acked: true, seq: None };
        identify["token"] = json!(format!("Bearer {access}"));
        g.send(2, identify)?;
        Ok(g)
    }

    fn send(&mut self, op: u8, d: Value) -> Result<(), String> {
        self.ws.send(Message::text(json!({ "op": op, "d": d }).to_string())).map_err(|e| e.to_string())
    }

    pub fn set_presence(&mut self, presence: Value) -> Result<(), String> {
        self.send(3, presence)
    }

    /// Keeps the heartbeat going and returns the next dispatch as `(name, data)`, if one is waiting. Call in a loop.
    /// An error means the connection is gone.
    pub fn poll(&mut self) -> Result<Option<(String, Value)>, String> {
        if Instant::now() >= self.next_beat {
            if !std::mem::replace(&mut self.acked, false) {
                return Err("Discord stopped answering".into());
            }
            self.send(1, json!(self.seq))?;
            self.next_beat = Instant::now() + self.beat_every;
        }
        let text = match self.ws.read() {
            Ok(Message::Text(t)) => t,
            Ok(Message::Close(f)) => return Err(f.map_or("Discord closed the connection".into(), |f| format!("Discord closed the connection: {} {}", u16::from(f.code), f.reason))),
            Ok(_) => return Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let mut v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if let Some(s) = v["s"].as_u64() {
            self.seq = Some(s);
        }
        match v["op"].as_u64() {
            Some(0) => return Ok(Some((v["t"].as_str().unwrap_or_default().to_owned(), v["d"].take()))),
            Some(1) => self.send(1, json!(self.seq))?,
            Some(7 | 9) => return Err("Discord asked to reconnect".into()),
            Some(10) => {
                self.beat_every = Duration::from_millis(v["d"]["heartbeat_interval"].as_u64().unwrap_or(41_000));
                self.next_beat = Instant::now() + self.beat_every / 2;
                self.acked = true;
            }
            Some(11) => self.acked = true,
            _ => {}
        }
        Ok(None)
    }

    /// A clean 1000 close, which Discord documents as ending the session at once instead of after a timeout.
    pub fn close(mut self) {
        use tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};
        let _ = self.ws.close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() }));
        // Drive the closing handshake so the frame actually leaves.
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            match self.ws.read() {
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_say_what_to_do_next() {
        assert_eq!(fail(401, None, String::new()), Fail::Auth);
        assert_eq!(fail(400, None, "x".into()), Fail::Bad("x".into()));
        assert_eq!(fail(429, Some("2.5"), String::new()), Fail::Wait(Duration::from_millis(2500)));
        assert_eq!(fail(429, Some("inf"), String::new()), Fail::Wait(Duration::from_secs(5)));
    }

    #[test]
    fn login_url_carries_pkce_and_escapes_redirect() {
        let l = Login::new("1", "serafin://discord").unwrap();
        assert!(l.url.contains("redirect_uri=serafin%3A%2F%2Fdiscord&scope=openid%20sdk.social_layer_presence"), "{}", l.url);
        assert!(l.url.contains(&format!("code_challenge={}", B64.encode(Sha256::digest(l.verifier.as_bytes())))));
        assert_eq!(l.verifier.len(), 43);
    }
}
