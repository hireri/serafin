// Discord presence without the desktop client: OAuth2 (PKCE, no secret) sign-in and a gateway connection that carries the activity.
// Ported from Metrolist's Android app. Discord doesn't document `sdk.social_layer_presence` outside its own SDK, so this can stop working.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

const SCOPES: &str = "openid sdk.social_layer_presence";
const TOKEN_URL: &str = "https://discord.com/api/v10/oauth2/token";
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

    pub fn exchange(&self, app_id: &str, redirect: &str, code: &str) -> Result<Token, String> {
        token(&[("client_id", app_id), ("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect), ("code_verifier", &self.verifier)])
    }
}

pub fn refresh(app_id: &str, refresh: &str) -> Result<Token, String> {
    token(&[("client_id", app_id), ("grant_type", "refresh_token"), ("refresh_token", refresh)])
}

fn token(form: &[(&str, &str)]) -> Result<Token, String> {
    let v: Value = match ureq::post(TOKEN_URL).send_form(form) {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(code, r)) => return Err(format!("Discord refused the sign-in ({code}): {}", r.into_string().unwrap_or_default())),
        Err(e) => return Err(e.to_string()),
    };
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    if s("access_token").is_empty() {
        return Err("Discord sent no token".into());
    }
    Ok(Token { access: s("access_token"), refresh: s("refresh_token"), expires_in: v["expires_in"].as_u64().unwrap_or(0) })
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
    /// Connects and identifies. `presence` goes in the identify itself, so the session is never briefly online.
    // ponytail: no RESUME, a dropped connection identifies again; add resume if reconnects ever hit the identify limit.
    pub fn connect(access: &str, presence: Value) -> Result<Self, String> {
        let (ws, _) = tungstenite::connect(GATEWAY_URL).map_err(|e| e.to_string())?;
        match ws.get_ref() {
            MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(Duration::from_millis(200))),
            MaybeTlsStream::Rustls(s) => s.get_ref().set_read_timeout(Some(Duration::from_millis(200))),
            _ => Ok(()),
        }
        .map_err(|e| e.to_string())?;
        let mut g = Gateway { ws, beat_every: Duration::from_secs(41), next_beat: Instant::now() + Duration::from_secs(10), acked: true, seq: None };
        g.send(2, json!({
            "token": format!("Bearer {access}"),
            "intents": 0,
            "properties": { "os": "android", "browser": "Serafin", "device": "Serafin" },
            "presence": presence,
        }))?;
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
    fn login_url_carries_pkce_and_escapes_redirect() {
        let l = Login::new("1", "serafin://discord").unwrap();
        assert!(l.url.contains("redirect_uri=serafin%3A%2F%2Fdiscord&scope=openid%20sdk.social_layer_presence"), "{}", l.url);
        assert!(l.url.contains(&format!("code_challenge={}", B64.encode(Sha256::digest(l.verifier.as_bytes())))));
        assert_eq!(l.verifier.len(), 43);
    }
}
