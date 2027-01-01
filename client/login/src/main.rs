//! Sign-in helper: credentials go straight to the daemon (they never pass through the UI). YouTube and SoundCloud open the
//! service's own page in a wry webview; so does Spotify, around the approval in `spotify.rs`.
//! Usage: serafin-login <youtube|spotify|soundcloud>   env: METROLIST_URL, METROLIST_TOKEN, METROLIST_DATA
//! Also, for the daemon: serafin-login spotify-token   env: SPOTIFY_LOGIN
//! Also, for the app: serafin-login spotify-play   env: METROLIST_DATA (see `spotify_play.rs`)
//! Also, for the daemon: serafin-login lastfm-avatar <user>   env: METROLIST_DATA (prints the profile picture URL)
//! Also, for the daemon: serafin-login soundcloud-like <on|off> <user id> <track id>   env: SC_TOKEN, SC_CLIENT_ID, METROLIST_DATA
//! and serafin-login soundcloud-run   env: SC_SCRIPT, METROLIST_DATA
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod helper;


#[cfg(feature = "desktop")]
mod webview;

use std::path::PathBuf;

fn post(path: &str, body: serde_json::Value) -> Result<(), String> {
    let base = std::env::var("METROLIST_URL").map_err(|_| "METROLIST_URL unset")?;
    let token = std::env::var("METROLIST_TOKEN").map_err(|_| "METROLIST_TOKEN unset")?;
    ureq::post(&format!("{base}{path}"))
        .set("X-Metrolist-Token", &token)
        .send_json(body)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Where the webview keeps its cookies; the app deletes this directory on sign-out.
fn data_dir(service: &str) -> PathBuf {
    let base = std::env::var("METROLIST_DATA").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()).join(".config/serafin")
    });
    base.join("webview").join(service)
}

fn main() {
    let service = std::env::args().nth(1).unwrap_or_default();
    match service.as_str() {
        #[cfg(not(feature = "desktop"))]
        "spotify" => helper::sign_in(),
        #[cfg(feature = "desktop")]
        "spotify" => webview::spotify(),
        // The half without a window, which `webview::spotify` runs.
        #[cfg(feature = "desktop")]
        "spotify-approve" => helper::sign_in(),
        "spotify-token" => helper::token(),
        "spotify-play" => helper::play(),
        _ => {}
    }
    #[cfg(feature = "desktop")]
    webview::run(service);
    #[cfg(not(feature = "desktop"))]
    {
        eprintln!("usage: serafin-login <spotify|spotify-token|spotify-play>");
        std::process::exit(2);
    }
}
