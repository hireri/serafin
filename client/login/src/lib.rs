//! Spotify through librespot, for the `serafin-login` helper and, on iOS where an app can't start one, for the app itself.

pub mod spotify;
mod spotify_connect;
mod spotify_offline;
pub mod spotify_play;

use std::path::PathBuf;
use std::sync::Mutex;

/// The data folder and audio cache limit (MB), where an app that runs this in its own process sets them.
static HOST: Mutex<Option<(PathBuf, u64)>> = Mutex::new(None);

pub fn set_host(data: PathBuf, cache_mb: u64) {
    *HOST.lock().unwrap() = Some((data, cache_mb));
}

/// The helper gets both from its environment instead.
fn data() -> Option<PathBuf> {
    HOST.lock().unwrap().as_ref().map(|h| h.0.clone()).or_else(|| std::env::var_os("METROLIST_DATA").map(Into::into))
}

fn cache_mb() -> Option<u64> {
    HOST.lock().unwrap().as_ref().map(|h| h.1).or_else(|| std::env::var("SERAFIN_CACHE_MB").ok()?.parse().ok())
}
