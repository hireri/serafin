//! On-disk cache of audio chunks. The daemon only hands out stream URLs and the engine fetches the bytes itself,
//! so the cache sits under the engine's range requests: `<data>/cache/audio/<song-format>/<chunk>`.
//! Eviction drops the least recently read chunks once the size limit is passed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

static LIMIT: AtomicU64 = AtomicU64::new(0);
static USAGE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
static TRIM_LOCK: Mutex<()> = Mutex::new(());

pub fn set_limit_mb(mb: u16) {
    let next = (mb as u64) << 20;
    let prev = LIMIT.swap(next, Relaxed);
    if mb == 0 {
        clear();
    } else if next < prev {
        std::thread::spawn(move || trim(next));
    }
}

fn root() -> PathBuf {
    crate::backend::data_dir().join("cache").join("audio")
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
    if LIMIT.load(Relaxed) == 0 {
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
    let limit = LIMIT.load(Relaxed);
    let (Some(total), Some(d)) = (total, dir(key, chunk)) else { return };
    if limit == 0 || body.len() as u64 != expected(idx, chunk, total) || fs::create_dir_all(&d).is_err() {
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
        trim(limit);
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

/// ponytail: rescans the tree on every write (a chunk is ~1 MB, so at most a few hundred files); index it if the limit grows to tens of GB.
fn trim(limit: u64) {
    let _lock = TRIM_LOCK.lock().unwrap();
    let mut all = vec![];
    files(&root(), &mut all);
    all.retain(|(p, _, _)| is_chunk_file(p));
    let mut sum: u64 = all.iter().map(|f| f.2).sum();
    all.sort_by_key(|f| f.1);
    for (p, _, len) in all {
        if sum <= limit {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            sum -= len;
            if let Some(parent) = p.parent() {
                let has_chunks = fs::read_dir(parent)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| is_chunk_file(&e.path()));
                if !has_chunks {
                    let _ = fs::remove_dir_all(parent);
                }
            }
        }
    }
    *USAGE.lock().unwrap() = None;
}

/// Bytes on disk, rescanned at most every two seconds (it is asked for each frame the settings page is open).
pub fn usage() -> u64 {
    let mut g = USAGE.lock().unwrap();
    if let Some((at, n)) = *g {
        if at.elapsed() < Duration::from_secs(2) {
            return n;
        }
    }
    let mut all = vec![];
    files(&root(), &mut all);
    let n = all.iter().map(|f| f.2).sum();
    *g = Some((Instant::now(), n));
    n
}

/// Drops every cached chunk of one stream, whatever chunk size it was read with.
pub fn forget(key: &str) {
    let Some(prefix) = dir(key, 0).and_then(|d| Some(d.file_name()?.to_str()?.strip_suffix('0')?.to_string())) else { return };
    for e in fs::read_dir(root()).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n.strip_prefix(&prefix).is_some_and(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    *USAGE.lock().unwrap() = None;
}

pub fn limit_mb() -> u64 {
    LIMIT.load(Relaxed) >> 20
}

pub fn clear() {
    let _lock = TRIM_LOCK.lock().unwrap();
    let _ = fs::remove_dir_all(root());
    *USAGE.lock().unwrap() = None;
}

/// Bytes of: music cache, cover cache, local music, downloads, and free space on the data folder's drive.
pub type Breakdown = [u64; 5];

static BREAKDOWN: Mutex<(Option<Breakdown>, Option<Instant>)> = Mutex::new((None, None));

fn dir_size(dir: &Path) -> u64 {
    let mut all = vec![];
    files(dir, &mut all);
    all.iter().map(|f| f.2).sum()
}

/// The last measured breakdown; remeasured on a worker at most every five seconds while asked for, then `ctx` repaints.
pub fn breakdown(ctx: &eframe::egui::Context) -> Option<Breakdown> {
    let mut g = BREAKDOWN.lock().unwrap();
    ctx.request_repaint_after(Duration::from_secs(5));
    if g.1.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
        g.1 = Some(Instant::now());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let data = crate::backend::data_dir();
            let cache = data.join("cache");
            let music = ["audio", "spotify", "streams"].iter().map(|d| dir_size(&cache.join(d))).sum();
            let local = crate::local::list().iter().filter_map(|t| fs::metadata(&t.id).ok()).map(|m| m.len()).sum();
            let disks = sysinfo::Disks::new_with_refreshed_list();
            // The drive is the one mounted deepest along the data folder's path.
            let free = disks.iter().filter(|d| data.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()).map_or(0, |d| d.available_space());
            BREAKDOWN.lock().unwrap().0 = Some([music, dir_size(&cache.join("covers")), local, dir_size(&data.join("downloads")), free]);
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
        super::set_limit_mb(1);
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
        super::trim(1100); // drops the least recently read
        assert!(super::usage() <= 1100 + 8);
        super::trim(0); // drops remaining chunk and removes the whole directory
        assert_eq!(super::usage(), 0);
        super::clear();
        assert_eq!(super::usage(), 0);
        super::set_limit_mb(0);
        let _ = std::fs::remove_dir_all(tmp);
    }
}
