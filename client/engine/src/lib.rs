//! Everything between the app and the music services: which sources are set up, their logins and settings, and the
//! views that merge them. Every call blocks, so run them on a worker thread.
//!
//! Only YouTube's streams and video (InnerTubeX) are left to the Kotlin daemon, see [`Java`].

pub mod hls;
pub mod links;
pub mod locales;
pub mod lyrics;
pub mod matching;
pub mod mix;
pub mod namespace;
pub mod rekey;
pub mod own;
mod playlog;
pub mod radio;
pub mod registry;
pub mod resolver;
pub mod routes;
pub mod scrobble;
pub mod server;
pub mod settings;
pub mod store;
pub mod syncplay;
pub mod wrapped;

use serafin_sources::Held;
use serafin_sources::{ItemKind, Track, Web};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The error is shown to the user, so it must never carry a URL or a secret.
pub type Result<T> = std::result::Result<T, String>;

/// A sentence for the user out of any error.
pub fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Percent-encodes a query value.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

type Call = dyn Fn(&str, &str, Option<&Value>) -> Result<Value> + Send + Sync;

/// The Kotlin daemon.
pub struct Java {
    /// Method, path and JSON body. Starts the daemon if need be, which takes a second and a lot of memory.
    pub call: Box<Call>,
    pub running: Box<dyn Fn() -> bool + Send + Sync>,
    /// The host's web view, for the pages that turn away anything but a browser (Android).
    pub web: Option<Arc<Web>>,
}

impl Java {
    /// Passes on a change if the daemon is up; it reads everything anew when it starts.
    pub fn tell(&self, method: &str, path: &str, body: Option<&Value>) {
        if (self.running)() {
            if let Err(e) = (self.call)(method, path, body) {
                eprintln!("daemon: {method} {path} failed: {e}");
            }
        }
    }
}

pub struct Engine {
    pub store: Arc<store::Store>,
    pub registry: registry::Registry,
    java: Arc<Java>,
    http: ureq::Agent,
    lastfm: scrobble::LastFm,
    listenbrainz: Arc<scrobble::ListenBrainz>,
    hls: hls::Hls,
    plays: playlog::PlayLog,
    own: own::Own,
    matches: Arc<matching::Matches>,
    match_gate: Gate,
    /// The YouTube Music tracks of albums whose songs were matched; `None` for an album asked about once, not yet fetched.
    match_albums: Mutex<HashMap<String, Vec<Track>>>,
    address: OnceLock<Result<server::Address>>,
}

impl Engine {
    /// `helper` is the sign-in program, `serafin-login`.
    pub fn new(dir: PathBuf, helper: PathBuf, java: Java) -> Arc<Self> {
        let store = Arc::new(store::Store::new(dir.clone()));
        let (http, java) = (registry::agent().build(), Arc::new(java));
        Arc::new(Self {
            registry: registry::Registry::new(store.clone(), http.clone(), java.clone(), helper.clone()),
            lastfm: scrobble::LastFm::new(store.clone(), http.clone(), helper, java.web.clone()),
            listenbrainz: Arc::new(scrobble::ListenBrainz::new(store.clone(), http.clone())),
            hls: hls::Hls::new(dir.join("cache/streams")),
            plays: playlog::PlayLog::new(dir.join("plays.jsonl")),
            own: own::Own::new(dir.join("playlists")),
            matches: matching::Matches::load(dir.join("spotify-matches.json")),
            match_gate: Gate::default(),
            match_albums: Mutex::default(),
            address: OnceLock::new(),
            store,
            java,
            http,
        })
    }

    pub fn address(self: &Arc<Self>) -> Result<server::Address> {
        self.address.get_or_init(|| server::start(self)).clone()
    }
}

/// Item kinds as the app names them, in the singular or the plural.
fn kind_of(name: &str) -> Result<ItemKind> {
    Ok(match name.trim_end_matches('s') {
        "song" => ItemKind::Song,
        "album" => ItemKind::Album,
        "artist" => ItemKind::Artist,
        "playlist" => ItemKind::Playlist,
        "video" => ItemKind::Video,
        "podcast" => ItemKind::Podcast,
        "top" => ItemKind::Top,
        _ => return Err(format!("Unknown kind: {name}")),
    })
}

/// Turns a crash inside `job` into an ordinary error, so the app says so and keeps playing.
fn guard<T>(job: impl FnOnce() -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|_| Err("Something went wrong inside Serafin. The log has the details.".into()))
}

/// Runs `job` for every item at once. One that isn't done within `limit` is `None`, and is left to finish on its own.
fn fan<A: Send + 'static, T: Send + 'static>(items: Vec<A>, limit: Duration, job: impl Fn(A) -> T + Send + Sync + 'static) -> Vec<Option<T>> {
    let (job, deadline) = (Arc::new(job), Instant::now() + limit);
    let running: Vec<_> = items
        .into_iter()
        .map(|item| {
            let (job, (tx, rx)) = (job.clone(), mpsc::channel());
            std::thread::spawn(move || tx.send(job(item)));
            rx
        })
        .collect();
    running.into_iter().map(|rx| rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()).collect()
}

fn within<T: Send + 'static>(limit: Duration, job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(job()));
    rx.recv_timeout(limit).ok()
}

/// Spaces out the searches that look for matches, more so after YouTube refuses one.
#[derive(Default)]
struct Gate(Mutex<(Option<Instant>, u32)>);

impl Gate {
    fn run<T>(&self, job: impl FnOnce() -> serafin_sources::Result<T>) -> serafin_sources::Result<T> {
        let start = {
            let mut g = self.0.held();
            let start = g.0.map_or_else(Instant::now, |next| next.max(Instant::now()));
            g.0 = Some(start + Duration::from_millis(350));
            start
        };
        std::thread::sleep(start.saturating_duration_since(Instant::now()));
        let r = job();
        let mut g = self.0.held();
        match &r {
            Ok(_) => g.1 = 0,
            // No network is not a request to slow down.
            Err(serafin_sources::Error::Unreachable) => {}
            Err(_) => {
                g.1 += 1;
                let wait = Duration::from_millis(1500 << g.1.min(5)).min(Duration::from_secs(60));
                g.0 = g.0.max(Some(Instant::now() + wait));
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_an_error_and_its_lock_still_opens() {
        let lock = Mutex::new(1);
        let got: std::result::Result<(), String> = guard(|| {
            let _held = lock.held();
            panic!("boom")
        });
        assert!(got.unwrap_err().starts_with("Something went wrong"));
        assert_eq!(*lock.held(), 1);
    }
}
