//! Cover downloads for egui's image loaders, in place of `egui_extras`' HTTP loader, which opens a new connection for every
//! picture and forgets them all on exit. Connections here are kept and reused, and pictures from the music services' image
//! servers are kept on disk, so one seen before needs no network.

use eframe::egui::{self, load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError}};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::{Duration, SystemTime};

/// Downloads at once; also how many idle connections are kept, so a burst doesn't open one per picture.
const WORKERS: usize = 12;
const MAX_FILE: u64 = 20 << 20;
/// Servers whose picture URLs never change content. A user's own server may put a new picture behind the same URL (and its
/// URLs carry a sign-in), so those stay in memory only.
const KEPT: [&str; 7] = ["googleusercontent.com", "ggpht.com", "ytimg.com", "scdn.co", "spotifycdn.com", "sndcdn.com", "bcbits.com"];

fn root() -> PathBuf {
    crate::backend::data_dir().join("cache").join("covers")
}

/// Where the picture at `url` is kept, or none if it shouldn't be.
pub(crate) fn file(url: &str) -> Option<PathBuf> {
    let host = url.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    let known = KEPT.iter().any(|k| host.strip_suffix(k).is_some_and(|sub| sub.is_empty() || sub.ends_with('.')));
    let fnv = |seed: u64| url.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    known.then(|| root().join(format!("{:016x}{:016x}", fnv(0xcbf2_9ce4_8422_2325), fnv(0x9e37_79b9_7f4a_7c15))))
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .max_idle_connections(2 * WORKERS)
            .max_idle_connections_per_host(WORKERS)
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .try_proxy_from_env(true)
            .build()
    })
}

/// Blocking: the picture at `url`, from disk if it has been seen before.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let kept = file(url);
    if let Some(f) = &kept {
        if let Ok(bytes) = std::fs::read(f) {
            // The cache drops what was unused the longest.
            let _ = std::fs::File::options().write(true).open(f).and_then(|h| h.set_modified(SystemTime::now()));
            return Ok(bytes);
        }
    }
    let mut bytes = vec![];
    let answer = match agent().get(url).call() {
        Ok(a) => a,
        // Offline, the largest copy may still be here from before lists asked for small ones.
        Err(e) => return file(&crate::gfx::sized_url(url, 800)).and_then(|f| std::fs::read(f).ok()).ok_or_else(|| e.to_string()),
    };
    answer.into_reader().take(MAX_FILE).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    // Only pictures: a captive portal's page must not be kept in a cover's place.
    if let Some(f) = kept.filter(|_| !crate::cache::full() && image::guess_format(&bytes).is_ok()) {
        write(&f, &bytes);
    }
    Ok(bytes)
}

fn write(f: &Path, bytes: &[u8]) {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let part = f.with_extension(format!("{}.part", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let done = std::fs::create_dir_all(root()).and_then(|()| std::fs::write(&part, bytes)).and_then(|()| std::fs::rename(&part, f));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    } else {
        crate::cache::added(bytes.len());
    }
}

pub fn clear_disk() {
    let cache = crate::backend::data_dir().join("cache");
    for d in ["covers", "radio", "now-playing"] {
        let _ = std::fs::remove_dir_all(cache.join(d));
    }
    crate::cache::invalidate_breakdown();
}

type Entry = Poll<Result<Arc<[u8]>, String>>;

#[derive(Default)]
struct Shared {
    entries: Mutex<HashMap<String, Entry>>,
    /// Waiting URLs and how many workers run. The newest goes first: it is what is on screen now.
    queue: Mutex<(Vec<String>, usize)>,
}

#[derive(Default)]
struct Loader(Arc<Shared>);

pub fn install(ctx: &egui::Context) {
    ctx.add_bytes_loader(Arc::new(Loader::default()));
}

fn work(shared: &Shared, ctx: &egui::Context) {
    loop {
        let url = {
            let mut q = shared.queue.lock().unwrap();
            let Some(url) = q.0.pop() else {
                q.1 -= 1;
                return;
            };
            url
        };
        // Scrolled past and forgotten while it waited.
        if !shared.entries.lock().unwrap().contains_key(&url) {
            continue;
        }
        let got: Result<Arc<[u8]>, String> = fetch(&url).map(Into::into);
        if let Err(e) = &got {
            // Without the query, which may carry a sign-in.
            eprintln!("cover {}: {}", url.split('?').next().unwrap_or_default(), e.split('?').next().unwrap_or_default());
        }
        if let Some(e) = shared.entries.lock().unwrap().get_mut(&url) {
            *e = Poll::Ready(got);
        }
        ctx.request_repaint();
    }
}

impl BytesLoader for Loader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Loader)
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        // A phone's keyboard capitalises a typed server address, and the covers' addresses start with it.
        let scheme = uri.split_once("://").map_or("", |(s, _)| s);
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
            return Err(LoadError::NotSupported);
        }
        let mut entries = self.0.entries.lock().unwrap();
        match entries.get(uri) {
            Some(Poll::Ready(Ok(b))) => return Ok(BytesPoll::Ready { size: None, bytes: Bytes::Shared(b.clone()), mime: None }),
            Some(Poll::Ready(Err(e))) => return Err(LoadError::Loading(e.clone())),
            Some(Poll::Pending) => return Ok(BytesPoll::Pending { size: None }),
            None => drop(entries.insert(uri.to_owned(), Poll::Pending)),
        }
        drop(entries);
        let mut q = self.0.queue.lock().unwrap();
        q.0.push(uri.to_owned());
        if q.1 < WORKERS {
            q.1 += 1;
            let (shared, ctx) = (self.0.clone(), ctx.clone());
            std::thread::spawn(move || work(&shared, &ctx));
        }
        Ok(BytesPoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.0.entries.lock().unwrap().remove(uri);
    }

    fn forget_all(&self) {
        self.0.entries.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.0.entries.lock().unwrap().values().map(|e| if let Poll::Ready(Ok(b)) = e { b.len() } else { 0 }).sum()
    }

    fn has_pending(&self) -> bool {
        self.0.entries.lock().unwrap().values().any(|e| e.is_pending())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_services_own_pictures_are_kept() {
        assert!(file("https://lh3.googleusercontent.com/a=w64-h64").is_some());
        assert_ne!(file("https://i.scdn.co/image/a"), file("https://i.scdn.co/image/b"));
        for url in ["https://music.example.com/rest/getCoverArt?u=me&t=secret", "http://127.0.0.1:4000/cover", "https://evilscdn.co/x", "https://example.com/i.scdn.co/x"] {
            assert_eq!(file(url), None, "{url}");
        }
    }
}
