//! The disk cache and its one limit. Everything under `<data>/cache` counts towards it. As it grows past the limit, new audio,
//! covers and lyrics take the place of those unused the longest. When it is far over (the limit was lowered), nothing is dropped
//! by itself: nothing new is kept either, until the user prunes it, clears it or raises the limit.
//! The daemon only hands out stream URLs and the engine fetches the bytes itself, so audio sits under the engine's range
//! requests: `<data>/cache/audio/<song-format>/<chunk>`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

static LIMIT: AtomicU64 = AtomicU64::new(0);
/// Whether played audio is kept.
static AUDIO: AtomicBool = AtomicBool::new(false);
/// Bytes left under the limit: as of the last trim, less what was written since.
static ROOM: AtomicI64 = AtomicI64::new(0);
static TRIM_LOCK: Mutex<()> = Mutex::new(());
/// Too far over the limit to make room quietly: nothing new is kept.
static FULL: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
enum Fit {
    /// Only measures.
    Measure,
    /// Makes room for new files, unless far over.
    Rotate,
    /// The user asked: down to the limit from however far.
    Prune,
}

/// Never deletes anything.
pub fn set_limit(mb: u16, audio: bool) {
    LIMIT.store((mb as u64) << 20, Relaxed);
    AUDIO.store(audio, Relaxed);
    remeasure();
}

/// After the limit changed or something was cleared.
pub fn remeasure() {
    std::thread::spawn(|| fit(LIMIT.load(Relaxed), Fit::Measure));
}

/// Makes room now, for files written by others (the Spotify helper).
pub fn check() {
    fit(LIMIT.load(Relaxed), Fit::Rotate);
}

/// Drops what was unused the longest until the cache is back under its limit.
pub fn prune() {
    std::thread::spawn(|| fit(LIMIT.load(Relaxed), Fit::Prune));
}

/// Whether nothing new is kept because the cache is far over its limit.
pub fn full() -> bool {
    FULL.load(Relaxed)
}

/// Call after writing `n` bytes under the cache folder.
pub fn added(n: usize) {
    if ROOM.fetch_sub(n as i64, Relaxed) < n as i64 {
        check();
    }
}

fn cache_dir() -> PathBuf {
    crate::backend::data_dir().join("cache")
}

fn root() -> PathBuf {
    cache_dir().join("audio")
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

fn is_chunk_file(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Stable directory for one stream key and chunk size.
fn dir(key: &str, chunk: u64) -> Option<PathBuf> {
    if key.is_empty() {
        return None;
    }
    let safe = if key.len() <= 80 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        key.to_string()
    } else {
        format!("k{:016x}", fnv1a(key.as_bytes()))
    };
    Some(root().join(format!("{safe}-{chunk}")))
}

fn expected(idx: u64, chunk: u64, total: u64) -> u64 {
    let (s, e) = crate::audio::chunk_range(idx * chunk, chunk, Some(total));
    e + 1 - s
}

/// The cached chunk `idx` and the stream's total length, if both are on disk and the chunk is whole.
pub fn read(key: &str, chunk: u64, idx: u64) -> Option<(Vec<u8>, u64)> {
    if !AUDIO.load(Relaxed) {
        return None;
    }
    let d = dir(key, chunk)?;
    let total: u64 = fs::read_to_string(d.join("total")).ok()?.trim().parse().ok()?;
    let f = d.join(idx.to_string());
    let body = fs::read(&f).ok().filter(|b| b.len() as u64 == expected(idx, chunk, total))?;
    if let Ok(h) = fs::File::options().write(true).open(&f) {
        let _ = h.set_modified(SystemTime::now());
    }
    Some((body, total))
}

pub fn write(key: &str, chunk: u64, idx: u64, total: Option<u64>, body: &[u8]) {
    let (Some(total), Some(d)) = (total, dir(key, chunk)) else { return };
    if !AUDIO.load(Relaxed) || full() || body.len() as u64 != expected(idx, chunk, total) || fs::create_dir_all(&d).is_err() {
        return;
    }
    let total_path = d.join("total");
    if !total_path.exists() {
        let tmp_total = d.join("total.part");
        let ok = fs::write(&tmp_total, total.to_string()).is_ok()
            && (fs::rename(&tmp_total, &total_path).is_ok() || total_path.exists());
        let _ = fs::remove_file(&tmp_total);
        if !ok {
            return;
        }
    }
    let tmp = d.join(format!("{idx}.part"));
    if fs::write(&tmp, body).is_ok() && fs::rename(&tmp, d.join(idx.to_string())).is_ok() {
        added(body.len());
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn files(dir: &Path, out: &mut Vec<(PathBuf, SystemTime, u64)>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, Ok(m)) = (e.path(), e.metadata()) else { continue };
        if m.is_dir() {
            files(&p, out);
        } else {
            out.push((p, m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        }
    }
}

/// Measures the cache folder and, as `how` says, drops what was used the longest ago until it fits. Pages and Spotify's lists are counted, not dropped:
/// they are small, and the library is needed offline. Goes a little below the limit, so that the next writes need no scan.
fn fit(limit: u64, how: Fit) {
    let _lock = TRIM_LOCK.lock().unwrap();
    let cache = cache_dir();
    let mut all = vec![];
    files(&cache, &mut all);
    let now = SystemTime::now();
    // `.part` files left by a crash.
    all.retain(|(p, m, _)| {
        let stale = p.extension().is_some_and(|e| e == "part") && now.duration_since(*m).is_ok_and(|age| age > Duration::from_secs(300));
        !(stale && fs::remove_file(p).is_ok())
    });
    let mut sum: u64 = all.iter().map(|f| f.2).sum();
    let far = |sum: u64| sum > limit + limit / 10;
    if sum > limit && (how == Fit::Prune || how == Fit::Rotate && !far(sum)) {
        let spotify = root().join("spotify");
        let (chunks, covers, lyrics) = (root(), cache.join("covers"), cache.join("lyrics"));
        all.retain(|(p, ..)| p.starts_with(&spotify) || p.starts_with(&chunks) && is_chunk_file(p) || p.starts_with(&covers) || p.starts_with(&lyrics));
        all.sort_by_key(|f| f.1);
        for (p, _, len) in all {
            if sum <= limit - limit / 20 {
                break;
            }
            if fs::remove_file(&p).is_err() {
                continue;
            }
            sum -= len;
            // A song's folder goes with its last chunk.
            if let Some(dir) = p.parent().filter(|d| d.parent() == Some(&chunks) && *d != spotify) {
                if !fs::read_dir(dir).into_iter().flatten().flatten().any(|e| is_chunk_file(&e.path())) {
                    let _ = fs::remove_dir_all(dir);
                }
            }
        }
        invalidate_breakdown();
    }
    ROOM.store(limit as i64 - sum as i64, Relaxed);
    if !FULL.swap(far(sum), Relaxed) && far(sum) {
        crate::toast::info("Cache is over its limit. Nothing new is saved until you free up space in Storage");
    }
}

/// Drops every cached chunk of one stream, whatever chunk size it was read with.
pub fn forget(key: &str) {
    let Some(prefix) = dir(key, 0).and_then(|d| Some(d.file_name()?.to_str()?.strip_suffix('0')?.to_string())) else { return };
    for e in fs::read_dir(root()).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n.strip_prefix(&prefix).is_some_and(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// For the Spotify helper: 0 when it is to keep no audio. It reads this when it starts.
// ponytail: a helper already running goes on keeping songs until the app restarts; tell it per stream if that matters.
pub fn audio_limit_mb() -> u64 {
    if AUDIO.load(Relaxed) && !full() { LIMIT.load(Relaxed) >> 20 } else { 0 }
}

/// Drops the kept audio.
pub fn clear() {
    let _lock = TRIM_LOCK.lock().unwrap();
    for d in ["audio", "streams", "hls"] {
        let _ = fs::remove_dir_all(cache_dir().join(d));
    }
    invalidate_breakdown();
}

/// Clears cached pages, lyrics, Spotify API snapshots, local scan index, update temp files, and match cache on disk.
pub fn clear_pages_and_metadata() {
    let (data, cache) = (crate::backend::data_dir(), cache_dir());
    for d in ["pages", "lyrics", "spotify", "update"] {
        let _ = fs::remove_dir_all(cache.join(d));
    }
    for f in [cache.join("local.json"), data.join("avatars.json")] {
        let _ = fs::remove_file(f);
    }
    let _ = crate::backend::delete("/cache/matches");
    invalidate_breakdown();
}

/// Disk space breakdown across every category Serafin stores, plus free space on the data folder's drive.
#[derive(Clone, Copy, Default)]
pub struct Space {
    pub audio: u64,
    pub covers: u64,
    pub pages: u64,
    pub downloads: u64,
    pub local: u64,
    pub free: u64,
}

impl Space {
    /// Total bytes of disposable caches (audio + covers + pages/lyrics/metadata).
    pub fn caches(&self) -> u64 {
        self.audio + self.covers + self.pages
    }
}

static BREAKDOWN: Mutex<(Option<Space>, Option<Instant>)> = Mutex::new((None, None));

pub fn invalidate_breakdown() {
    BREAKDOWN.lock().unwrap().1 = None;
}

fn dir_size(dir: &Path) -> u64 {
    let mut all = vec![];
    files(dir, &mut all);
    all.iter().map(|f| f.2).sum()
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

/// The last measured breakdown; remeasured on a worker at most every five seconds while asked for, then `ctx` repaints.
pub fn breakdown(ctx: &eframe::egui::Context) -> Option<Space> {
    let mut g = BREAKDOWN.lock().unwrap();
    ctx.request_repaint_after(Duration::from_secs(5));
    if g.1.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
        g.1 = Some(Instant::now());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let data = crate::backend::data_dir();
            let cache = data.join("cache");
            let audio = ["audio", "streams", "hls"].iter().map(|d| dir_size(&cache.join(d))).sum();
            let covers = ["covers", "radio", "now-playing"].iter().map(|d| dir_size(&cache.join(d))).sum();
            let pages = ["pages", "lyrics", "spotify", "update"].iter().map(|d| dir_size(&cache.join(d))).sum::<u64>()
                + file_size(&cache.join("local.json"))
                + file_size(&data.join("spotify-matches.json"))
                + file_size(&data.join("avatars.json"));
            let downloads = dir_size(&data.join("downloads"));
            let local = crate::local::list().iter().filter_map(|t| fs::metadata(&t.id).ok()).map(|m| m.len()).sum();
            let disks = sysinfo::Disks::new_with_refreshed_list();
            // The drive is the one mounted deepest along the data folder's path.
            let free = disks.iter().filter(|d| data.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()).map_or(0, |d| d.available_space());
            BREAKDOWN.lock().unwrap().0 = Some(Space { audio, covers, pages, downloads, local, free });
            ctx.request_repaint();
        });
    }
    g.0
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip_trim_and_clear() {
        let tmp = std::env::temp_dir().join(format!("serafin-cache-test-{}", std::process::id()));
        std::env::set_var("METROLIST_DATA", &tmp);
        let url = "https://x.googlevideo.com/videoplayback?expire=1&id=o-AB&itag=251&clen=2500";
        super::set_limit(1, true);
        std::thread::sleep(std::time::Duration::from_millis(100)); // its own measuring
        assert!(super::read(url, 1000, 0).is_none());
        super::write(url, 1000, 0, Some(2500), &[1; 1000]);
        super::write(url, 1000, 2, Some(2500), &[2; 500]);
        super::write(url, 1000, 1, Some(2500), &[3; 7]); // wrong length: refused
        assert_eq!(super::read(url, 1000, 0).unwrap(), (vec![1; 1000], 2500));
        assert_eq!(super::read(url, 1000, 2).unwrap().0.len(), 500);
        assert!(super::read(url, 1000, 1).is_none());
        assert!(super::dir("", 1).is_none());
        assert!(super::dir("https://x/y?nope=1", 1).is_some());
        let key2 = "sc-track-123-128000-audio/mpeg";
        super::write(key2, 1000, 0, Some(10), &[4; 10]);
        super::forget(key2);
        assert!(super::read(key2, 1000, 0).is_none());
        assert!(super::read(url, 1000, 0).is_some());
        // Far over a lowered limit: nothing is dropped, nothing new is kept, until it is pruned by hand.
        super::fit(1100, super::Fit::Measure);
        super::fit(1100, super::Fit::Rotate);
        assert!(super::full() && super::dir_size(&super::root()) > 1100);
        super::write(key2, 1000, 0, Some(10), &[4; 10]);
        assert!(super::read(key2, 1000, 0).is_none());
        super::fit(1100, super::Fit::Prune); // drops the least recently read
        assert!(!super::full());
        assert!(super::dir_size(&super::root()) <= 1100);
        super::fit(0, super::Fit::Prune); // drops remaining chunk and removes the whole directory
        assert_eq!(super::dir_size(&super::root()), 0);
        // One limit for all of it: an old cover makes room for newer audio, and the library's page is never dropped.
        let cache = super::cache_dir();
        for (f, len) in [("covers/a", 600), ("pages/library.json", 100)] {
            std::fs::create_dir_all(cache.join(f).parent().unwrap()).unwrap();
            std::fs::write(cache.join(f), vec![0; len]).unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(cache.join("covers/a")).unwrap().set_modified(old).unwrap();
        super::fit(1 << 20, super::Fit::Measure); // room again after the 0 above
        super::write(url, 1000, 2, Some(2500), &[2; 500]);
        super::fit(1100, super::Fit::Rotate); // 1200 and the total's file: a little over, so it makes room by itself
        assert!(!cache.join("covers/a").exists() && cache.join("pages/library.json").exists());
        assert!(super::read(url, 1000, 2).is_some());
        super::clear();
        assert_eq!(super::dir_size(&super::root()), 0);
        super::set_limit(0, false);
        let _ = std::fs::remove_dir_all(tmp);
    }
}
