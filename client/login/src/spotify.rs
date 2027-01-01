//! Spotify through librespot: one approval on Spotify's own page, then short-lived web-player tokens minted from the
//! saved login. No developer app.

use librespot_core::{authentication::Credentials, config::SessionConfig, error::ErrorKind, session::Session};
use librespot_protocol::authentication::AuthenticationType;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// Spotify's own desktop client identity, the one librespot streams with.
pub const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
pub const REDIRECT_ADDR: &str = "127.0.0.1:8898";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    /// Kept so Spotify sees the same device every time.
    pub device_id: String,
    pub credentials: Credentials,
}

/// The session settings every Spotify session here uses. Credentials are obtained with the Keymaster client id (CLIENT_ID), and
/// login5 asks for a token under the session's client id, so the two must match. librespot's default is the Keymaster id on
/// desktop but Spotify's Android app id on Android, which Spotify answers with a generic INVALID_CREDENTIALS.
pub fn session_config(device_id: Option<String>) -> SessionConfig {
    let mut config = SessionConfig { client_id: CLIENT_ID.into(), ..SessionConfig::default() };
    if let Some(id) = device_id {
        config.device_id = id;
    }
    config
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

/// Trades the approval's access token for the login that is kept.
pub fn stored_login(access_token: String) -> Result<Login, librespot_core::Error> {
    runtime().block_on(async {
        let config = session_config(None);
        let device_id = config.device_id.clone();
        let session = Session::new(config, None);
        session.connect(Credentials::with_access_token(access_token), false).await?;
        let credentials = Credentials {
            username: Some(session.username()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: session.auth_data(),
        };
        Ok(Login { device_id, credentials })
    })
}

/// The whole approval, for an app without the helper: `open` shows Spotify's page, which comes back to [`REDIRECT_ADDR`].
/// The same PKCE flow as librespot-oauth, which only prints the page's address and waits without a way to stop it.
pub fn authorize(cancelled: impl Fn() -> bool, open: impl FnOnce(&str) -> Result<(), String>) -> Result<Login, String> {
    let listener = TcpListener::bind(REDIRECT_ADDR).map_err(|_| "Port 8898 is in use. Close other Spotify apps and try again.")?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (verifier, state) = (random()?, random()?);
    let redirect = format!("http://{REDIRECT_ADDR}/login");
    open(&format!(
        "https://accounts.spotify.com/authorize?response_type=code&client_id={CLIENT_ID}&scope=streaming&redirect_uri=http%3A%2F%2F127.0.0.1%3A8898%2Flogin&code_challenge_method=S256&code_challenge={}&state={state}",
        challenge(&verifier)
    ))?;
    let end = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if cancelled() || Instant::now() > end {
            return Err("sign-in cancelled".into());
        }
        let Ok((mut conn, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let mut line = String::new();
        let _ = conn.set_nonblocking(false);
        let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = BufReader::new((&conn).take(4096)).read_line(&mut line);
        // Anything without our state is not this approval coming back.
        if query(&line, "state") != Some(&state) {
            continue;
        }
        let page = "<html><body>Signed in. Going back to Serafin.</body></html>";
        let _ = write!(conn, "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{page}", page.len());
        break query(&line, "code").ok_or("sign-in cancelled")?.to_string();
    };
    let reply: serde_json::Value = ureq::post("https://accounts.spotify.com/api/token")
        .send_form(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("client_id", CLIENT_ID), ("code_verifier", &verifier)])
        .map_err(|e| format!("Spotify sign-in failed: {e}"))?
        .into_json()
        .map_err(|e| format!("Spotify sign-in failed: {e}"))?;
    let token = reply["access_token"].as_str().ok_or("Spotify sign-in failed")?;
    stored_login(token.into()).map_err(|e| format!("Spotify sign-in failed: {e}"))
}

fn random() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

/// A parameter of the request line `GET /login?a=b&c=d HTTP/1.1`.
fn query<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (_, query) = line.split_whitespace().nth(1)?.split_once('?')?;
    query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// Spotify reports the account type shortly after connecting; None if it has not within 3 s.
pub async fn premium(session: &Session) -> Option<bool> {
    for _ in 0..30 {
        if let Some(kind) = session.get_user_attribute("type") {
            return Some(kind == "premium");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// Fresh `{bearer, clientToken, expiresIn, premium}` from the saved `{deviceId, credentials}`. The error says whether
/// Spotify refused the login.
pub fn mint(login: &str) -> Result<serde_json::Value, bool> {
    let login: Login = serde_json::from_str(login).map_err(|_| true)?;
    let minted = runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(20), async {
            let session = Session::new(session_config(Some(login.device_id)), None);
            session.connect(login.credentials, false).await?;
            let token = session.login5().auth_token().await?;
            let client_token = session.spclient().client_token().await?;
            Ok::<_, librespot_core::Error>(serde_json::json!({
                "bearer": token.access_token, "clientToken": client_token, "expiresIn": token.expires_in.as_secs(),
                "premium": premium(&session).await,
            }))
        })
        .await
    });
    match minted {
        Ok(Ok(json)) => Ok(json),
        Ok(Err(e)) => {
            eprintln!("spotify token: {e}");
            // Only a refused login asks the user to sign in again; anything else is retried later. login5 reports a refused stored
            // login as an invalid-state error ("Login request was denied: INVALID_CREDENTIALS"), not as PermissionDenied.
            let refused = e.kind == ErrorKind::PermissionDenied || e.to_string().contains("INVALID_CREDENTIALS");
            Err(refused)
        }
        Err(_) => {
            eprintln!("spotify token: timed out");
            Err(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_the_callback() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let line = "GET /login?code=ab-_1&state=xy HTTP/1.1";
        assert_eq!((query(line, "code"), query(line, "state"), query(line, "cod")), (Some("ab-_1"), Some("xy"), None));
        assert_eq!(query("GET /favicon.ico HTTP/1.1", "state"), None);
    }
}
