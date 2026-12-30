//! Local music: audio files in folders the user picks. Serafin only reads them: never moves, rewrites or caches them.
//! A scan reads their tags into `<data>/cache/local.json`; files whose size and mtime did not change are not read again.
//! Songs are tracks of source `local` whose id is the file's path.

use crate::audio::StreamInfo;
use crate::data::{Item, Track};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

pub const SOURCE: &str = "local";
const AUDIO: [&str; 8] = ["mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "wav"];
const COVERS: [&str; 6] = ["cover.jpg", "cover.png", "folder.jpg", "folder.png", "front.jpg", "front.png"];

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Entry {
    mtime: u64,
    size: u64,
    /// Disc and track number, for sorting an album in order.
    no: (u32, u32),
    track: Track,
}

static DIRS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static INDEX: Mutex<Option<Vec<Entry>>> = Mutex::new(None);
/// The songs as the page draws them each frame, rebuilt only when the index changes.
static SONGS: Mutex<Option<Arc<Vec<Track>>>> = Mutex::new(None);
/// The songs grouped into artists and albums, rebuilt with `SONGS`.
static GROUPS: Mutex<Option<Arc<Index>>> = Mutex::new(None);
static SCANNING: AtomicBool = AtomicBool::new(false);
/// A change of folders during a scan: it scans again when done.
static AGAIN: AtomicBool = AtomicBool::new(false);

fn index_path() -> PathBuf {
    crate::backend::data_dir().join("cache").join("local.json")
}

/// The system's Music folder, read from the start until the user removes it.
pub fn music_dir() -> Option<String> {
    #[cfg(target_os = "android")]
    let dir = Some(PathBuf::from("/storage/emulated/0/Music"));
    #[cfg(target_os = "ios")]
    let dir = crate::ios::music_folder();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let dir = {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        let xdg = fs::read_to_string(base.join("user-dirs.dirs")).ok().and_then(|s| {
            let v = s.lines().find_map(|l| l.trim().strip_prefix("XDG_MUSIC_DIR="))?.trim_matches('"').to_string();
            Some(match v.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => v.into(),
            })
        });
        // XDG points a missing folder at the home folder itself, which is not one to scan.
        Some(xdg.unwrap_or_else(|| home.join("Music"))).filter(|d| *d != home && d.is_dir())
    };
    dir?.to_str().map(String::from)
}

/// The folders to read; rescans when they changed.
pub fn set_dirs(dirs: &[String]) {
    let mut d = DIRS.lock().unwrap();
    if *d != dirs {
        *d = dirs.to_vec();
        drop(d);
        rescan();
    }
}

pub fn scanning() -> bool {
    SCANNING.load(Relaxed)
}

fn load() -> Vec<Entry> {
    let mut g = INDEX.lock().unwrap();
    g.get_or_insert_with(|| fs::read(index_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()).clone()
}

/// Every local song, by artist, album and track number.
pub fn list() -> Arc<Vec<Track>> {
    if let Some(s) = SONGS.lock().unwrap().clone() {
        return s;
    }
    let s = Arc::new(load().into_iter().map(|e| e.track).collect());
    *SONGS.lock().unwrap() = Some(Arc::clone(&s));
    s
}


/// Local songs grouped for the Local Music page. Artists are the first credited artist; an album is the songs of one
/// folder that share an album tag (so a compilation with different artists stays whole).
pub struct Index {
    /// As cards, by name.
    pub artists: Vec<Item>,
    /// As cards, by artist then title.
    pub albums: Vec<Item>,
    groups: HashMap<String, Arc<Vec<Track>>>,
}

impl Index {
    /// The songs of an artist (`kind` "a", by card id) or an album (`kind` "b"), in order.
    pub fn songs(&self, kind: &str, id: &str) -> Option<Arc<Vec<Track>>> {
        self.groups.get(&format!("{kind}{id}")).cloned()
    }
}

/// The album a song belongs to, as `Index` keys it.
pub fn album_id(t: &Track) -> Option<String> {
    let dir = Path::new(&t.id).parent().map(|p| p.display().to_string()).unwrap_or_default();
    Some(format!("{dir}\u{1f}{}", t.album.as_ref()?.to_lowercase()))
}

pub fn index() -> Arc<Index> {
    if let Some(i) = GROUPS.lock().unwrap().clone() {
        return i;
    }
    let i = Arc::new(build(&load()));
    *GROUPS.lock().unwrap() = Some(Arc::clone(&i));
    i
}

fn build(all: &[Entry]) -> Index {
    let first = |e: &Entry| e.track.artists.first().filter(|a| !a.is_empty()).cloned().unwrap_or_else(|| crate::data::UNKNOWN_ARTIST.to_string());
    let mut by_artist: HashMap<String, (String, Vec<&Entry>)> = HashMap::new();
    let mut by_album: HashMap<String, Vec<&Entry>> = HashMap::new();
    for e in all {
        let name = first(e);
        by_artist.entry(name.to_lowercase()).or_insert_with(|| (name, vec![])).1.push(e);
        if let Some(al) = &e.track.album {
            let _ = al;
            by_album.entry(album_id(&e.track).unwrap_or_default()).or_default().push(e);
        }
    }
    let mut groups = HashMap::new();
    let mut albums: Vec<(String, String, Item)> = vec![];
    for (id, mut es) in by_album {
        es.sort_by(|a, b| a.no.cmp(&b.no).then_with(|| a.track.title.cmp(&b.track.title)));
        // The artist most songs list first.
        let mut count: HashMap<String, usize> = HashMap::new();
        for e in &es {
            *count.entry(first(e)).or_default() += 1;
        }
        let artist = count.into_iter().max_by_key(|(a, n)| (*n, std::cmp::Reverse(a.clone()))).map(|(a, _)| a).unwrap_or_default();
        let title = es[0].track.album.clone().unwrap_or_default();
        let item = Item { r#type: "album".into(), id: id.clone(), title: title.clone(), subtitle: Some(artist.clone()), thumbnail: es.iter().find_map(|e| e.track.thumbnail.clone()), source: Some(SOURCE.into()), ..Default::default() };
        groups.insert(format!("b{id}"), Arc::new(es.iter().map(|e| Track { disc: Some(e.no.0).filter(|d| *d > 0), track_no: Some(e.no.1).filter(|n| *n > 0), ..e.track.clone() }).collect()));
        albums.push((artist.to_lowercase(), title.to_lowercase(), item));
    }
    albums.sort_by(|a, b| (&a.0, &a.1, &a.2.id).cmp(&(&b.0, &b.1, &b.2.id)));
    let mut artists: Vec<(String, Item)> = by_artist
        .into_iter()
        .map(|(key, (name, mut es))| {
            es.sort_by(|a, b| (a.track.album.as_deref().map(str::to_lowercase), a.no).cmp(&(b.track.album.as_deref().map(str::to_lowercase), b.no)));
            let n_albums = es.iter().filter_map(|e| e.track.album.as_ref().map(|a| a.to_lowercase())).collect::<std::collections::HashSet<_>>().len();
            let sub = match n_albums {
                0 => format!("{} song{}", es.len(), if es.len() == 1 { "" } else { "s" }),
                n => format!("{n} album{} · {} songs", if n == 1 { "" } else { "s" }, es.len()),
            };
            groups.insert(format!("a{name}"), Arc::new(es.iter().map(|e| e.track.clone()).collect()));
            (key, Item { r#type: "artist".into(), id: name.clone(), title: name, subtitle: Some(sub), thumbnail: es.iter().find_map(|e| e.track.thumbnail.clone()), source: Some(SOURCE.into()), ..Default::default() })
        })
        .collect();
    artists.sort_by(|a, b| a.0.cmp(&b.0));
    Index { artists: artists.into_iter().map(|a| a.1).collect(), albums: albums.into_iter().map(|a| a.2).collect(), groups }
}

/// Compared resolved, so `..` and symlinks cannot lead out of a chosen folder.
fn inside(p: &Path, dirs: &[String]) -> bool {
    let Ok(p) = fs::canonicalize(p) else { return false };
    dirs.iter().filter_map(|d| fs::canonicalize(d).ok()).any(|d| p.starts_with(d))
}

/// Only files under a chosen folder play, whoever handed over the track (a party guest, a shared queue).
pub fn stream(t: &Track) -> Option<StreamInfo> {
    let p = PathBuf::from(&t.id);
    (inside(&p, &DIRS.lock().unwrap()) && p.is_file()).then(|| StreamInfo::file(&p, t.duration_sec))
}

pub fn rescan() {
    if SCANNING.swap(true, Relaxed) {
        AGAIN.store(true, Relaxed);
        return;
    }
    std::thread::spawn(|| loop {
        let dirs = DIRS.lock().unwrap().clone();
        let old = load();
        let mut all = scan(&dirs, &old);
        all.sort_by(|a, b| {
            let k = |e: &Entry| (e.track.artists.first().map(|a| a.to_lowercase()), e.track.album.as_ref().map(|a| a.to_lowercase()), e.no);
            k(a).cmp(&k(b)).then_with(|| a.track.title.cmp(&b.track.title))
        });
        if let Some(dir) = index_path().parent() {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(index_path(), serde_json::to_vec(&all).unwrap_or_default());
        }
        *INDEX.lock().unwrap() = Some(all);
        *SONGS.lock().unwrap() = None;
        *GROUPS.lock().unwrap() = None;
        crate::tray::wake();
        if !AGAIN.swap(false, Relaxed) {
            SCANNING.store(false, Relaxed);
            break;
        }
    });
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let hidden = e.file_name().to_str().is_some_and(|n| n.starts_with('.'));
        // `file_type` does not follow symlinks, so a linked folder cannot loop the walk.
        match e.file_type() {
            Ok(t) if t.is_dir() && !hidden => files(&p, out),
            Ok(_) if p.extension().and_then(|x| x.to_str()).is_some_and(|x| AUDIO.contains(&x.to_ascii_lowercase().as_str())) => out.push(p),
            _ => {}
        }
    }
}

fn scan(dirs: &[String], old: &[Entry]) -> Vec<Entry> {
    let known: std::collections::HashMap<&str, &Entry> = old.iter().map(|e| (e.track.id.as_str(), e)).collect();
    let mut paths = vec![];
    for d in dirs {
        files(Path::new(d), &mut paths);
    }
    paths
        .into_iter()
        .filter_map(|p| {
            let m = fs::metadata(&p).ok()?;
            let mtime = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
            let id = p.to_str()?;
            match known.get(id) {
                // Its cover is kept in the cache, which may have dropped it; reading the file again makes a new one.
                Some(e) if e.mtime == mtime && e.size == m.len() && e.track.thumbnail.as_deref().and_then(|t| t.strip_prefix("file://")).is_none_or(|c| Path::new(c).is_file()) => Some((*e).clone()),
                _ => read(&p, mtime, m.len()),
            }
        })
        .collect()
}

/// A file's tags as a song. Untagged files are still listed, under their file name.
fn read(p: &Path, mtime: u64, size: u64) -> Option<Entry> {
    use lofty::prelude::*;
    let id = p.to_str()?.to_string();
    let stem = p.file_stem()?.to_string_lossy().into_owned();
    let file = lofty::read_from_path(p).ok();
    let tag = file.as_ref().and_then(|f| f.primary_tag().or(f.first_tag()));
    let text = |v: Option<std::borrow::Cow<str>>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut artists: Vec<String> = tag.map(|t| t.get_strings(ItemKey::TrackArtists).map(String::from).collect()).unwrap_or_default();
    if artists.is_empty() {
        artists.extend(text(tag.and_then(|t| t.artist())));
    }
    let album = text(tag.and_then(|t| t.album()));
    let track = Track {
        id,
        title: text(tag.and_then(|t| t.title())).unwrap_or(stem),
        artists,
        duration_sec: file.as_ref().map(|f| f.properties().duration().as_secs() as u32).filter(|d| *d > 0),
        thumbnail: cover(p, album.as_deref(), tag),
        album,
        source: SOURCE.into(),
        ..Default::default()
    };
    let no = tag.map_or((0, 0), |t| (t.disk().unwrap_or(0), t.track().unwrap_or(0)));
    Some(Entry { mtime, size, no, track })
}

/// Shrinks embedded art larger than 800px on either side to JPEG so huge covers don't bloat RAM/VRAM.
fn downscale_cover(data: &[u8]) -> Option<Vec<u8>> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w <= 800 && h <= 800 {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let rgb = img.resize(800, 800, image::imageops::FilterType::Triangle).into_rgb8();
    let mut out = Vec::new();
    rgb.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)).ok()?;
    Some(out)
}

/// The folder's cover image if it has one, else the file's embedded art saved once per album to the cover cache.
fn cover(p: &Path, album: Option<&str>, tag: Option<&lofty::tag::Tag>) -> Option<String> {
    let dir = p.parent()?;
    if let Some(c) = COVERS.iter().map(|c| dir.join(c)).find(|c| c.is_file()) {
        return Some(format!("file://{}", c.display()));
    }
    let pic = tag?.pictures().first()?;
    let data = pic.data();
    let ext = match data.get(..2)? {
        [0xFF, 0xD8] => "jpg",
        [0x89, b'P'] => "png",
        _ => return None,
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (dir, album).hash(&mut h);
    let hash = h.finish();
    let dir_cache = crate::backend::data_dir().join("cache").join("covers");
    let jpg = dir_cache.join(format!("{hash:016x}.jpg"));
    let orig = dir_cache.join(format!("{hash:016x}.{ext}"));
    let out = if jpg.exists() {
        jpg
    } else if orig.exists() {
        orig
    } else {
        fs::create_dir_all(&dir_cache).ok()?;
        let resized = downscale_cover(data);
        let (path, bytes) = match &resized {
            Some(b) => (&jpg, b.as_slice()),
            None => (&orig, data),
        };
        fs::write(path, bytes).ok()?;
        path.clone()
    };
    Some(format!("file://{}", out.display()))
}

#[cfg(test)]
pub fn read_for_test(p: &Path) -> Option<Track> {
    read(p, 0, 0).map(|e| e.track)
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_albums_by_folder_and_artists_by_first_credit() {
        let e = |id: &str, title: &str, artists: &[&str], album: Option<&str>, no: u32| super::Entry {
            mtime: 0,
            size: 0,
            no: (1, no),
            track: crate::data::Track { id: id.into(), title: title.into(), artists: artists.iter().map(|a| a.to_string()).collect(), album: album.map(String::from), ..Default::default() },
        };
        let all = [e("/m/a/2.flac", "two", &["Ann", "Guest"], Some("Rec"), 2), e("/m/a/1.flac", "one", &["Ann"], Some("Rec"), 1), e("/m/b/x.flac", "x", &["ann"], Some("Rec"), 1), e("/m/c.flac", "loose", &[], None, 0)];
        let i = super::build(&all);
        assert_eq!(i.albums.len(), 2, "same tag in two folders is two albums");
        let id = &i.albums.iter().find(|a| a.id.starts_with("/m/a")).unwrap().id;
        assert_eq!(i.songs("b", id).unwrap().iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(i.artists.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Ann", crate::data::UNKNOWN_ARTIST]);
        assert_eq!(i.songs("a", "Ann").unwrap().len(), 3);
    }

    #[test]
    fn only_chosen_folders_play() {
        let root = std::env::temp_dir().join(format!("serafin-local-test-{}", std::process::id()));
        let music = root.join("music");
        std::fs::create_dir_all(music.join("a")).unwrap();
        std::fs::create_dir_all(root.join("musical")).unwrap();
        for f in ["music/a/b.flac", "musical/b.flac", "secret"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        let dirs = vec![music.to_str().unwrap().to_string()];
        assert!(super::inside(&music.join("a/b.flac"), &dirs));
        assert!(!super::inside(&root.join("musical/b.flac"), &dirs));
        assert!(!super::inside(&music.join("../secret"), &dirs));
        let _ = std::fs::remove_dir_all(root);
    }
}
