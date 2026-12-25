//! Serves an HLS stream as one file that takes Range requests, because the player reads a single URL. The init segment
//! and the media segments joined together are a valid fragmented MP4.

use crate::Result;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

const KEEP: usize = 8;
const AHEAD: usize = 4;
/// No segment or playlist is anywhere near this; it only bounds what a bad server can make us buffer.
const MAX_BODY: u64 = 64 << 20;

#[derive(Default)]
struct State {
    started: bool,
    written: u64,
    done: bool,
    error: Option<String>,
    file: Option<PathBuf>,
    evicted: bool,
}

struct Entry {
    playlist: String,
    http: ureq::Agent,
    state: Mutex<State>,
    changed: Condvar,
}

pub struct Hls {
    dir: PathBuf,
    /// Oldest first, which is the order of eviction.
    entries: Mutex<VecDeque<(String, Arc<Entry>)>>,
}

impl Hls {
    /// `dir` is emptied: its files are left over from an earlier run.
    pub fn new(dir: PathBuf) -> Self {
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(f.path());
        }
        Self { dir, entries: Default::default() }
    }

    /// Registers a media playlist and returns its key. Nothing is fetched until it is first served.
    pub fn add(&self, playlist: &str, http: ureq::Agent) -> String {
        let mut random = [0u8; 16];
        // The key only has to be unique among eight entries, so a failing generator is not worth an error.
        let _ = getrandom::fill(&mut random);
        let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let entry = Arc::new(Entry { playlist: playlist.into(), http, state: Default::default(), changed: Condvar::new() });
        let evicted: Vec<_> = {
            let mut entries = lock(&self.entries);
            entries.push_back((key.clone(), entry));
            let extra = entries.len().saturating_sub(KEEP);
            entries.drain(..extra).collect()
        };
        for (_, e) in evicted {
            e.evict();
        }
        key
    }

    /// Writes a whole HTTP/1.1 response, status line included, for a GET with this `Range` header.
    pub fn serve(&self, key: &str, range: Option<&str>, out: &mut dyn Write) -> io::Result<()> {
        let Some(entry) = lock(&self.entries).iter().find(|(k, _)| k == key).map(|(_, e)| e.clone()) else {
            return head(out, "404 Not Found", None, Some(0));
        };
        entry.start(&self.dir);
        let (from, to) = range.and_then(parse_range).unwrap_or_default();
        match (from, to) {
            (Some(a), Some(b)) if b < a => {
                let len = {
                    let s = lock(&entry.state);
                    if s.done { s.written.to_string() } else { "*".into() }
                };
                unsatisfiable(out, &len)
            }
            // The last `n` bytes: only known once everything has arrived.
            (None, Some(n)) => {
                let (total, error, file) = entry.wait(|_| false);
                if let Some(e) = error {
                    return bad_gateway(out, &e);
                }
                if total == 0 || n == 0 {
                    return unsatisfiable(out, &total.to_string());
                }
                let start = total.saturating_sub(n);
                send_range(out, file, start, total - start, &total.to_string())
            }
            (Some(a), Some(b)) => {
                // One byte more than asked for, so that a range ending exactly at the end of the file is told the length:
                // the player would otherwise ask past the end and get an error.
                let want = b.saturating_add(2);
                let (written, error, file) = entry.wait(|s| s.written >= want);
                let done = lock(&entry.state).done;
                if done {
                    if a >= written {
                        return unsatisfiable(out, &written.to_string());
                    }
                    send_range(out, file, a, b.min(written - 1) - a + 1, &written.to_string())
                } else if written <= b {
                    bad_gateway(out, error.as_deref().unwrap_or("HLS fetch failed"))
                } else {
                    send_range(out, file, a, b - a + 1, "*")
                }
            }
            (Some(a), None) => {
                let (written, error, file) = entry.wait(|s| s.written > a);
                if written <= a {
                    return match error {
                        Some(e) => bad_gateway(out, &e),
                        None => unsatisfiable(out, &written.to_string()),
                    };
                }
                let done = lock(&entry.state).done;
                if done {
                    send_range(out, file, a, written - a, &written.to_string())
                } else {
                    let file = open(file)?;
                    // ponytail: with the end unknown this Content-Range is not RFC-valid; the player only asks for bounded ranges.
                    head(out, "206 Partial Content", Some(format!("bytes {a}-/*")), None)?;
                    entry.follow(file, a, out)
                }
            }
            (None, None) => {
                let (written, error, file) = entry.wait(|s| s.written > 0);
                if let (0, Some(e)) = (written, error) {
                    return bad_gateway(out, &e);
                }
                if lock(&entry.state).done {
                    if written == 0 {
                        return head(out, "200 OK", None, Some(0));
                    }
                    let mut file = open(file)?;
                    head(out, "200 OK", None, Some(written))?;
                    copy(&mut file, 0, written, out)
                } else {
                    let file = open(file)?;
                    head(out, "200 OK", None, None)?;
                    entry.follow(file, 0, out)
                }
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `(first, last)` of a single `bytes=` range; anything else counts as no range.
fn parse_range(header: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (a, b) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    (digits(a) && digits(b)).then(|| (a.parse().ok(), b.parse().ok()))
}

fn head(out: &mut dyn Write, status: &str, content_range: Option<String>, length: Option<u64>) -> io::Result<()> {
    let mut h = format!("HTTP/1.1 {status}\r\nContent-Type: audio/mp4\r\nAccept-Ranges: bytes\r\nConnection: close\r\n");
    if let Some(r) = content_range {
        h += &format!("Content-Range: {r}\r\n");
    }
    if let Some(n) = length {
        h += &format!("Content-Length: {n}\r\n");
    }
    h += "\r\n";
    out.write_all(h.as_bytes())
}

fn unsatisfiable(out: &mut dyn Write, len: &str) -> io::Result<()> {
    head(out, "416 Range Not Satisfiable", Some(format!("bytes */{len}")), Some(0))
}

fn bad_gateway(out: &mut dyn Write, why: &str) -> io::Result<()> {
    write!(out, "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{why}", why.len())
}

fn open(file: Option<PathBuf>) -> io::Result<File> {
    File::open(file.ok_or(io::ErrorKind::NotFound)?)
}

fn copy(file: &mut File, start: u64, length: u64, out: &mut dyn Write) -> io::Result<()> {
    file.seek(SeekFrom::Start(start))?;
    io::copy(&mut file.take(length), out).map(drop)
}

fn send_range(out: &mut dyn Write, file: Option<PathBuf>, start: u64, length: u64, total: &str) -> io::Result<()> {
    let mut file = open(file)?;
    head(out, "206 Partial Content", Some(format!("bytes {start}-{}/{total}", start + length - 1)), Some(length))?;
    copy(&mut file, start, length, out)
}

impl Entry {
    fn start(self: &Arc<Self>, dir: &Path) {
        if std::mem::replace(&mut lock(&self.state).started, true) {
            return;
        }
        let (entry, dir) = (self.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            let result = entry.download(&dir);
            let mut s = lock(&entry.state);
            match result {
                Ok(()) => s.done = true,
                Err(e) => {
                    s.error.get_or_insert(e);
                }
            }
            drop(s);
            entry.changed.notify_all();
        });
    }

    fn download(&self, dir: &Path) -> Result<()> {
        let (text, url) = fetch(&self.http, &self.playlist)?;
        let (init, segments) = parse(&url, &String::from_utf8_lossy(&text))?;
        if segments.is_empty() {
            return Err("HLS playlist has no segments".into());
        }
        let disk = |_| "Couldn't write the track to disk".to_string();
        std::fs::create_dir_all(dir).map_err(disk)?;
        let mut random = [0u8; 8];
        let _ = getrandom::fill(&mut random);
        let path = dir.join(format!("hls{:016x}.mp4", u64::from_le_bytes(random)));
        let mut out = {
            // Created under the lock so an eviction can't slip in between and leave the file behind.
            let mut s = lock(&self.state);
            if s.evicted {
                return Err("The track is no longer available".into());
            }
            let out = File::create(&path).map_err(disk)?;
            s.file = Some(path);
            out
        };
        let mut append = |bytes: Vec<u8>| -> Result<()> {
            out.write_all(&bytes).map_err(disk)?;
            let mut s = lock(&self.state);
            s.written += bytes.len() as u64;
            let evicted = s.evicted;
            drop(s);
            self.changed.notify_all();
            if evicted {
                return Err("The track is no longer available".into());
            }
            Ok(())
        };
        if let Some(url) = init {
            append(fetch(&self.http, &url)?.0)?;
        }
        let mut next = segments.into_iter();
        let mut pending = VecDeque::new();
        loop {
            while pending.len() < AHEAD {
                let Some(url) = next.next() else { break };
                let http = self.http.clone();
                pending.push_back(std::thread::spawn(move || fetch(&http, &url).map(|(body, _)| body)));
            }
            let Some(segment) = pending.pop_front() else { return Ok(()) };
            append(segment.join().map_err(|_| "HLS fetch failed".to_string())??)?;
        }
    }

    /// Waits until `enough`, the download finishes or it fails; returns the length so far, the error and the file.
    fn wait(&self, enough: impl Fn(&State) -> bool) -> (u64, Option<String>, Option<PathBuf>) {
        let s = self.changed.wait_while(lock(&self.state), |s| s.error.is_none() && !s.done && !enough(s)).unwrap_or_else(|e| e.into_inner());
        (s.written, s.error.clone(), s.file.clone())
    }

    /// Sends the file from `pos` as it grows. A failure ends the response early, by closing.
    fn follow(&self, mut file: File, mut pos: u64, out: &mut dyn Write) -> io::Result<()> {
        loop {
            let (written, error, _) = self.wait(|s| s.written > pos);
            if written > pos {
                copy(&mut file, pos, written - pos, out)?;
                out.flush()?;
                pos = written;
            } else if let Some(e) = error {
                return Err(io::Error::other(e));
            } else {
                return Ok(());
            }
        }
    }

    fn evict(&self) {
        let file = {
            let mut s = lock(&self.state);
            s.evicted = true;
            if !s.done {
                s.error.get_or_insert_with(|| "The track is no longer available".into());
            }
            s.file.take()
        };
        self.changed.notify_all();
        if let Some(f) = file {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// The body, and the URL it came from after redirects.
fn fetch(http: &ureq::Agent, url: &str) -> Result<(Vec<u8>, String)> {
    let failed = || "HLS fetch failed".to_string();
    let response = match http.get(url).set("User-Agent", "Mozilla/5.0").timeout(Duration::from_secs(20)).call() {
        Ok(r) if (200..300).contains(&r.status()) => r,
        Ok(r) => return Err(format!("HLS fetch failed ({})", r.status())),
        Err(ureq::Error::Status(code, _)) => return Err(format!("HLS fetch failed ({code})")),
        Err(_) => return Err(failed()),
    };
    let url = response.get_url().to_string();
    let mut body = Vec::new();
    response.into_reader().take(MAX_BODY).read_to_end(&mut body).map_err(|_| failed())?;
    Ok((body, url))
}

/// Init segment (from `#EXT-X-MAP`, if any) and the segment URLs, resolved against the playlist.
fn parse(playlist: &str, text: &str) -> Result<(Option<String>, Vec<String>)> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.iter().any(|l| l.starts_with("#EXT-X-KEY") && !l.contains("METHOD=NONE")) {
        return Err("This track is encrypted and cannot be played".into());
    }
    let init = lines.iter().find(|l| l.starts_with("#EXT-X-MAP:")).and_then(|l| l.split_once("URI=\"")?.1.split_once('"')).map(|(uri, _)| resolve(playlist, uri));
    Ok((init, lines.iter().filter(|l| !l.starts_with('#')).map(|l| resolve(playlist, l)).collect()))
}

/// `link` as written in a document at `base`: absolute, `//host`, `/path`, `?query` or relative.
fn resolve(base: &str, link: &str) -> String {
    if link.split_once("://").is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c))) {
        return link.into();
    }
    let Some((scheme, rest)) = base.split_once("://") else { return link.into() };
    if link.starts_with("//") {
        return format!("{scheme}:{link}");
    }
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if link.starts_with('?') {
        return format!("{scheme}://{host}{path}{link}");
    }
    let (link_path, query) = link.split_at(link.find(['?', '#']).unwrap_or(link.len()));
    let joined = match link_path.strip_prefix('/') {
        Some(_) => link_path.to_string(),
        None => format!("{}/{link_path}", path.rsplit_once('/').map_or("", |(dir, _)| dir)),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/').skip(1) {
        match part {
            "." => {}
            ".." => drop(parts.pop()),
            p => parts.push(p),
        }
    }
    format!("{scheme}://{host}/{}{query}", parts.join("/"))
}
