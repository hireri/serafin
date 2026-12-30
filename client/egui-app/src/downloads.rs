//! Offline copies of songs from the sources, in `<data>/downloads/<source>/`. Not local music (see `local.rs`): these are
//! Serafin's own files, listed in `index.json`.
//!
//! Audio is kept as the source served it (YouTube's WebM Opus is only rewrapped as Ogg Opus) and tagged with standard
//! tags, cover art and lyrics, with the cover and an `.lrc` beside it, so the files work in any player. Spotify downloads
//! are the exception: the helper keeps them encrypted (see the login crate's `spotify_offline.rs`) and only Serafin plays them.
//!
//! A download reads through the audio cache and then drops the cached copy, so a song is never stored twice.

use crate::audio::StreamInfo;
use crate::data::Track;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Entry {
    track: Track,
    /// Audio file relative to the downloads folder; none for Spotify, whose files the helper keeps.
    file: Option<String>,
    /// Cover beside it, relative too.
    cover: Option<String>,
    /// Bytes on disk (0 for entries saved before sizes were recorded).
    #[serde(default)]
    size: u64,
    /// Where the saved lyrics came from (LRCLIB, Spotify, ...); none when there are none or it was not recorded.
    #[serde(default)]
    lyrics: Option<String>,
    /// `data::song_key` of the track: the same song from another source matches it. Not stored.
    #[serde(skip)]
    skey: String,
}

/// A download that is running, or has just finished and is still fading out on the page.
struct Active {
    key: String,
    skey: String,
    track: Track,
    /// Fraction done; none while the length is unknown (Spotify's helper reports none).
    p: Option<f32>,
    done: Option<Instant>,
}

/// Seconds a finished download keeps its row among the running ones, so the scrim and percentage can fade out.
pub const FADE: f32 = 0.9;

/// What the page needs to draw a song that is downloading or just finished.
#[derive(Clone, Copy)]
pub struct Live {
    pub p: Option<f32>,
    /// Seconds since it finished.
    pub done: Option<f32>,
}

static INDEX: Mutex<Option<Vec<Entry>>> = Mutex::new(None);
/// Downloads in progress, in the order they started.
static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());
static GEN: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the saved songs or the running downloads do (not their progress), so pages can cache what they derive.
pub fn generation() -> u64 {
    GEN.load(Relaxed)
}

fn bump() {
    GEN.fetch_add(1, Relaxed);
}

fn root() -> PathBuf {
    crate::backend::data_dir().join("downloads")
}

fn key(t: &Track) -> String {
    format!("{}:{}", t.source, t.id)
}

/// `key(a) == key(b)` without building the keys.
fn same(a: &Track, b: &Track) -> bool {
    a.source == b.source && a.id == b.id
}

fn with<R>(f: impl FnOnce(&mut Vec<Entry>) -> R) -> R {
    let mut g = INDEX.lock().unwrap();
    let all = g.get_or_insert_with(|| {
        let mut all: Vec<Entry> = fs::read(root().join("index.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for e in all.iter_mut() {
            e.skey = crate::data::song_key(&e.track);
        }
        for e in all.iter_mut().filter(|e| e.size == 0) {
            e.size = match &e.file {
                Some(f) => fs::metadata(root().join(f)).map_or(0, |m| m.len()),
                None => spotify_size(&e.track.id),
            };
        }
        all
    });
    f(all)
}

/// Size of the encrypted file the Spotify helper keeps for `id`.
fn spotify_size(id: &str) -> u64 {
    fs::metadata(root().join("spotify").join(format!("{id}.sp"))).map_or(0, |m| m.len())
}

fn save(all: &[Entry]) {
    let tmp = root().join("index.json.part");
    if fs::create_dir_all(root()).is_ok() && fs::write(&tmp, serde_json::to_vec(all).unwrap_or_default()).is_ok() {
        let _ = fs::rename(tmp, root().join("index.json"));
    }
}

fn file_url(p: &Path) -> String {
    format!("file://{}", p.display())
}

/// The entry for `t`: its own download, else the same song saved from another source (one song is kept once).
fn find(all: &[Entry], t: &Track) -> Option<usize> {
    all.iter().position(|e| same(&e.track, t)).or_else(|| {
        let s = crate::data::song_key(t);
        all.iter().position(|e| e.skey == s)
    })
}

/// Downloaded songs, newest first, with their covers pointing at the saved files. A song saved from two sources is listed once.
pub fn list() -> Vec<Track> {
    with(|all| {
        let mut seen = HashSet::new();
        all.iter()
            .rev()
            .filter(|e| seen.insert(e.skey.clone()))
            .map(|e| Track { thumbnail: e.cover.as_ref().map(|c| file_url(&root().join(c))).or(e.track.thumbnail.clone()), ..e.track.clone() })
            .collect()
    })
}

/// The saved song's original cover URL (`list` swaps it for the local file), which Discord can show.
pub fn remote_cover(t: &Track) -> Option<String> {
    with(|all| find(all, t).and_then(|i| all[i].track.thumbnail.clone())).filter(|u| u.starts_with("http"))
}

/// Saved on this device, from its own source or another's.
pub fn has(t: &Track) -> bool {
    with(|all| find(all, t).is_some())
}

pub fn busy(t: &Track) -> bool {
    let act = ACTIVE.lock().unwrap();
    let mut run = act.iter().filter(|a| a.done.is_none()).peekable();
    run.peek().is_some() && {
        let s = crate::data::song_key(t);
        run.any(|a| same(&a.track, t) || a.skey == s)
    }
}

/// Progress of `t` if it is downloading or has just finished.
pub fn live(t: &Track) -> Option<Live> {
    ACTIVE.lock().unwrap().iter().find(|a| same(&a.track, t)).map(|a| Live { p: a.p, done: a.done.map(|d| d.elapsed().as_secs_f32()) })
}

/// The Offline listening page's songs: the downloads running now first, then what is saved, newest first.
/// A batch leaves the running section once every download in it has finished and faded.
/// Rebuilt only when [`generation`] changes.
pub fn rows() -> Arc<Vec<Track>> {
    static CACHE: Mutex<Option<(u64, Arc<Vec<Track>>)>> = Mutex::new(None);
    let mut act = ACTIVE.lock().unwrap();
    if !act.is_empty() && act.iter().all(|a| a.done.is_some_and(|d| d.elapsed().as_secs_f32() > FADE)) {
        act.clear();
        bump();
    }
    let gen = generation();
    let mut c = CACHE.lock().unwrap();
    if let Some((g, v)) = &*c {
        if *g == gen {
            return v.clone();
        }
    }
    let keys: HashSet<String> = act.iter().map(|a| a.key.clone()).collect();
    let mut v: Vec<Track> = act.iter().map(|a| a.track.clone()).collect();
    drop(act);
    v.extend(list().into_iter().filter(|t| !keys.contains(&key(t))));
    let v = Arc::new(v);
    *c = Some((gen, v.clone()));
    v
}

/// `ts` without the songs still downloading.
pub fn ready(ts: &[Track]) -> Vec<Track> {
    let act = ACTIVE.lock().unwrap();
    let run: HashSet<(&str, &str)> = act.iter().filter(|a| a.done.is_none()).map(|a| (a.track.source.as_str(), a.track.id.as_str())).collect();
    ts.iter().filter(|t| !run.contains(&(t.source.as_str(), t.id.as_str()))).cloned().collect()
}

/// Songs saved, how many are downloading, and the bytes on disk per source (sources whose size is unknown are left out).
pub fn stats() -> (usize, usize, Vec<(String, u64)>) {
    static CACHE: Mutex<Option<(u64, (usize, usize, Vec<(String, u64)>))>> = Mutex::new(None);
    let gen = generation();
    let mut c = CACHE.lock().unwrap();
    if let Some((g, v)) = &*c {
        if *g == gen {
            return v.clone();
        }
    }
    let running = ACTIVE.lock().unwrap().iter().filter(|a| a.done.is_none()).count();
    let v = with(|all| {
        let mut by: Vec<(String, u64)> = vec![];
        for e in all.iter().filter(|e| e.size > 0) {
            let src = if e.track.source == "youtube" { "yt" } else { e.track.source.as_str() };
            match by.iter_mut().find(|(s, _)| s == src) {
                Some(s) => s.1 += e.size,
                None => by.push((src.to_string(), e.size)),
            }
        }
        by.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
        (all.iter().map(|e| &e.skey).collect::<HashSet<_>>().len(), running, by)
    });
    *c = Some((gen, v.clone()));
    v
}

/// The stream of a downloaded song or a local file, played without the network.
pub fn stream(t: &Track) -> Option<StreamInfo> {
    if t.source == crate::local::SOURCE {
        return crate::local::stream(t);
    }
    let e = with(|all| find(all, t).map(|i| all[i].clone()))?;
    match e.file {
        None => Some(StreamInfo::spotify(&e.track.id, t.duration_sec)),
        Some(f) => {
            let p = root().join(f);
            p.exists().then(|| StreamInfo::file(&p, t.duration_sec))
        }
    }
}

/// The saved lyrics of a downloaded or local song, for playing it offline, and who they came from.
pub fn lrc(t: &Track) -> Option<(String, String)> {
    let (audio, from) = if t.source == crate::local::SOURCE {
        (PathBuf::from(&t.id), "a file beside the song".to_string())
    } else {
        let (file, from) = with(|all| find(all, t).map(|i| (all[i].file.clone(), all[i].lyrics.clone())))?;
        (root().join(file?), from.unwrap_or_else(|| "Saved".into()))
    };
    Some((fs::read_to_string(audio.with_extension("lrc")).ok()?, from))
}

/// Downloads running at once; an album queues behind this instead of opening a connection per song.
const PARALLEL: usize = 3;

struct Job {
    key: String,
    track: Track,
}

struct Pool {
    queue: VecDeque<Job>,
    workers: usize,
}

fn enqueue(job: Job) {
    static POOL: Mutex<Pool> = Mutex::new(Pool { queue: VecDeque::new(), workers: 0 });
    let mut g = POOL.lock().unwrap();
    g.queue.push_back(job);
    if g.workers < PARALLEL {
        g.workers += 1;
        std::thread::spawn(|| loop {
            let job = {
                let mut g = POOL.lock().unwrap();
                match g.queue.pop_front() {
                    Some(j) => j,
                    None => {
                        g.workers -= 1;
                        return;
                    }
                }
            };
            run_job(job);
        });
    }
}

fn run_job(Job { key: k, track: t }: Job) {
    // Redrawing every percent is plenty for a row's cover.
    let last = std::cell::Cell::new(0);
    let progress = |p: f32| {
        let step = (p * 100.) as u32;
        if step != last.replace(step) {
            if let Some(a) = ACTIVE.lock().unwrap().iter_mut().find(|a| a.key == k) {
                a.p = Some(p);
            }
            crate::tray::wake();
        }
    };
    match fetch(&t, &progress) {
        Ok(mut e) => {
            e.skey = crate::data::song_key(&e.track);
            with(|all| {
                all.push(e);
                save(all);
            });
            if let Some(a) = ACTIVE.lock().unwrap().iter_mut().find(|a| a.key == k) {
                (a.p, a.done) = (Some(1.), Some(Instant::now()));
            }
            bump();
            crate::toast::info(format!("Downloaded “{}”", t.title));
        }
        Err(e) => {
            ACTIVE.lock().unwrap().retain(|a| a.key != k);
            bump();
            crate::toast::error(format!("Couldn't download “{}”: {e}", t.title));
        }
    }
    crate::tray::wake();
}

/// Whether `t` can be saved for offline listening at all (not a local file, still playable).
pub fn can(t: &Track) -> bool {
    t.source != crate::local::SOURCE && !t.resolving && !t.unavailable
}

/// Downloads every song of `ts` not yet saved, or (when they all are) removes them; says which in a toast.
pub fn toggle_all(ts: &[Track]) {
    let ts: Vec<&Track> = ts.iter().filter(|t| can(t)).collect();
    if ts.is_empty() {
        return;
    }
    if ts.iter().all(|t| has(t)) {
        ts.iter().for_each(|t| remove(t));
        crate::toast::info(format!("Removed {} downloads", ts.len()));
    } else {
        let todo: Vec<&&Track> = ts.iter().filter(|t| !has(t) && !busy(t)).collect();
        if !todo.is_empty() {
            crate::toast::info(format!("Downloading {} songs", todo.len()));
        }
        todo.into_iter().for_each(|t| start((**t).clone()));
    }
}

/// Starts downloading `t` in the background; a toast says how it went.
pub fn start(t: Track) {
    if has(&t) || busy(&t) {
        return;
    }
    let k = key(&t);
    // A finished one still fading out is replaced if the user removed it and asked again.
    let mut act = ACTIVE.lock().unwrap();
    act.retain(|a| a.key != k);
    act.push(Active { key: k.clone(), skey: crate::data::song_key(&t), track: t.clone(), p: Some(0.), done: None });
    drop(act);
    bump();
    enqueue(Job { key: k, track: t });
}

pub fn remove(t: &Track) {
    // Every copy of the song goes, whichever source each came from.
    let gone = with(|all| {
        let s = all.get(find(all, t)?)?.skey.clone();
        let (gone, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(all).into_iter().partition(|e| e.skey == s);
        *all = kept;
        save(all);
        Some(gone)
    });
    for e in gone.into_iter().flatten() {
        ACTIVE.lock().unwrap().retain(|a| !same(&a.track, &e.track));
        match &e.file {
            None => {
                let _ = crate::spotify::remove_download(&e.track.id);
            }
            Some(f) => {
                let p = root().join(f);
                let _ = fs::remove_file(p.with_extension("lrc"));
                let _ = fs::remove_file(p);
            }
        }
        if let Some(c) = e.cover {
            let _ = fs::remove_file(root().join(c));
        }
    }
    bump();
}

/// File names from ids that may hold `/` or `:` (Navidrome, Jellyfin paths).
fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect()
}

fn fetch(t: &Track, progress: &dyn Fn(f32)) -> Result<Entry, String> {
    // What would play right now: the source's own audio, the YouTube match, or Spotify itself when direct playback is on.
    let vid = if t.source == "spotify" { "" } else { t.id.as_str() };
    let (_, info) = crate::player::stream(vid, t, None)?;
    let dir = root().join(safe(&t.source));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = safe(&t.id);
    let cover = save_cover(t, &dir, &name);
    if info.url.starts_with("spotify:") {
        if let Some(a) = ACTIVE.lock().unwrap().iter_mut().find(|a| same(&a.track, t)) {
            a.p = None;
        }
        crate::spotify::download(&t.id)?;
        return Ok(Entry { track: t.clone(), file: None, cover: cover.map(|c| format!("{}/{c}", safe(&t.source))), size: spotify_size(&t.id), lyrics: None, skey: String::new() });
    }
    let part = dir.join(format!("{name}.part"));
    let mut out = fs::File::create(&part).map_err(|e| e.to_string())?;
    crate::audio::download(&info, &mut out, |p| progress(p * 0.97)).map_err(|e| e.to_string())?;
    drop(out);
    let mime = info.mime_type.to_ascii_lowercase();
    let file = if mime.contains("webm") && mime.contains("opus") {
        let opus = dir.join(format!("{name}.opus.part"));
        let r = crate::remux::webm_opus_to_ogg(&part, &opus);
        let _ = fs::remove_file(&part);
        r?;
        fs::rename(&opus, dir.join(format!("{name}.opus"))).map_err(|e| e.to_string())?;
        format!("{name}.opus")
    } else {
        let f = format!("{name}.{}", ext(&mime));
        fs::rename(&part, dir.join(&f)).map_err(|e| e.to_string())?;
        f
    };
    let audio = dir.join(&file);
    let found = crate::backend::lyrics(&t.id, vid, &t.title, &t.artists.join(", "), t.duration_sec.unwrap_or(0), t.album.as_deref().unwrap_or_default(), t.thumbnail.as_deref().unwrap_or_default(), false).ok().flatten();
    let lyrics_from = found.as_ref().map(|l| l.provider.clone()).filter(|p| !p.is_empty());
    let lyrics = found.as_ref().map(to_lrc);
    if let Some(l) = &lyrics {
        let _ = fs::write(audio.with_extension("lrc"), l);
    }
    let art = cover.as_ref().and_then(|c| fs::read(dir.join(c)).ok());
    // A file lofty cannot tag still plays; its details live in the index.
    if let Err(e) = tag(&audio, t, art, lyrics.as_deref()) {
        eprintln!("downloads: couldn't tag {}: {e}", audio.display());
    }
    let rel = |f: &str| format!("{}/{f}", safe(&t.source));
    let size = fs::metadata(&audio).map_or(0, |m| m.len());
    Ok(Entry { track: t.clone(), file: Some(rel(&file)), cover: cover.map(|c| rel(&c)), size, lyrics: lyrics_from.filter(|_| lyrics.is_some()), skey: String::new() })
}

fn ext(mime: &str) -> &'static str {
    match mime {
        m if m.contains("mp4") || m.contains("m4a") || m.contains("aac") => "m4a",
        m if m.contains("mpeg") || m.contains("mp3") => "mp3",
        m if m.contains("flac") => "flac",
        m if m.contains("ogg") || m.contains("vorbis") => "ogg",
        m if m.contains("opus") => "opus",
        m if m.contains("wav") => "wav",
        m if m.contains("webm") => "webm",
        _ => "audio",
    }
}

/// The song's cover as `<name>.jpg` or `.png` beside the audio; the file name, if it was saved.
fn save_cover(t: &Track, dir: &Path, name: &str) -> Option<String> {
    let url = crate::gfx::sized_url(t.thumbnail.as_deref()?, 544);
    let mut bytes = Vec::new();
    ureq::get(&url).call().ok()?.into_reader().take(8 << 20).read_to_end(&mut bytes).ok()?;
    let ext = match bytes.get(..4)? {
        [0xFF, 0xD8, ..] => "jpg",
        [0x89, b'P', b'N', b'G'] => "png",
        _ => return None,
    };
    let f = format!("{name}.{ext}");
    fs::write(dir.join(&f), bytes).ok()?;
    Some(f)
}

fn to_lrc(l: &crate::backend::Lyrics) -> String {
    let line = |(at, text): &(f32, String)| {
        if l.synced {
            let ms = (at * 1000.) as u64;
            format!("[{:02}:{:02}.{:02}]{text}\n", ms / 60_000, ms / 1000 % 60, ms / 10 % 100)
        } else {
            format!("{text}\n")
        }
    };
    let credit = l.credit.as_ref().map(|c| format!("[credit:{}|{}|{}]\n", c.video, c.key, c.name));
    credit.into_iter().chain(l.lines.iter().map(line)).collect()
}

fn tag(path: &Path, t: &Track, art: Option<Vec<u8>>, lyrics: Option<&str>) -> Result<(), String> {
    use lofty::config::WriteOptions;
    use lofty::picture::{Picture, PictureType};
    use lofty::prelude::*;
    use lofty::tag::Tag;
    fn e(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
    let mut file = lofty::read_from_path(path).map_err(e)?;
    if file.primary_tag().is_none() {
        file.insert_tag(Tag::new(file.primary_tag_type()));
    }
    let tag = file.primary_tag_mut().unwrap();
    tag.set_title(t.title.clone());
    tag.set_artist(t.artists.join(", "));
    if let Some(a) = &t.album {
        tag.set_album(a.clone());
    }
    if let Some(bytes) = art {
        let mut pic = Picture::from_reader(&mut &bytes[..]).map_err(e)?;
        pic.set_pic_type(PictureType::CoverFront);
        tag.push_picture(pic);
    }
    if let Some(l) = lyrics {
        // ID3 keeps lyrics in USLT; Vorbis comments and MP4 in their LYRICS / ©lyr field.
        let key = if tag.tag_type() == lofty::tag::TagType::Id3v2 { ItemKey::UnsyncLyrics } else { ItemKey::Lyrics };
        tag.insert_text(key, l.to_string());
    }
    file.save_to_path(path, WriteOptions::default()).map_err(e)
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_song_is_kept_once_across_sources() {
        let t = |src: &str, id: &str, title: &str| crate::data::Track { source: src.into(), id: id.into(), title: title.into(), artists: vec!["A".into()], ..Default::default() };
        let entry = |tr: crate::data::Track| super::Entry { skey: crate::data::song_key(&tr), track: tr, file: None, cover: None, size: 0, lyrics: None };
        let all = vec![entry(t("spotify", "s1", "Song - Remastered 2011"))];
        assert_eq!(super::find(&all, &t("youtube", "y1", "Song (feat. B)")), Some(0));
        assert_eq!(super::find(&all, &t("spotify", "s1", "Song")), Some(0));
        assert_eq!(super::find(&all, &t("youtube", "y2", "Another song")), None);
    }

    #[test]
    fn names_and_lrc() {
        assert_eq!(super::safe("nav:a/b c"), "nav_a_b_c");
        assert_eq!(super::ext("audio/webm; codecs=\"opus\""), "opus");
        assert_eq!(super::ext("audio/mp4; codecs=\"mp4a.40.2\""), "m4a");
        let l = crate::backend::Lyrics { provider: String::new(), lines: vec![(61.5, "hi".into())], synced: true, voices: vec![], words: vec![], romaji: vec![], credit: None };
        assert_eq!(super::to_lrc(&l), "[01:01.50]hi\n");
        // Who made them survives being saved.
        let made = "[credit:v|k|An|na]\n[00:01.00]hi\n";
        assert_eq!(super::to_lrc(&crate::backend::lyrics_from_lrc("Unison", made, false)), made);
    }
}

/// Needs real files: `SERAFIN_TEST_MEDIA=<dir with t.webm (Opus) and t.m4a> cargo test -- --ignored files_end_to_end`.
#[cfg(test)]
#[test]
#[ignore]
fn files_end_to_end() {
    let dir = PathBuf::from(std::env::var("SERAFIN_TEST_MEDIA").unwrap());
    let t = Track { id: "x".into(), title: "Sine Song".into(), artists: vec!["A".into(), "B".into()], album: Some("Tones".into()), source: "youtube".into(), ..Default::default() };
    let png = [0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89];
    let opus = dir.join("out.opus");
    crate::remux::webm_opus_to_ogg(&dir.join("t.webm"), &opus).unwrap();
    tag(&opus, &t, Some(png.to_vec()), Some("[00:01.00]hello\n")).unwrap();
    let m4a = dir.join("out.m4a");
    fs::copy(dir.join("t.m4a"), &m4a).unwrap();
    tag(&m4a, &t, Some(png.to_vec()), Some("[00:01.00]hello\n")).unwrap();
    std::env::set_var("METROLIST_DATA", dir.join("data"));
    for f in [&opus, &m4a] {
        let e = crate::local::read_for_test(f).unwrap();
        assert_eq!(e.title, "Sine Song", "{}", f.display());
        assert_eq!(e.album.as_deref(), Some("Tones"));
        assert!(e.duration_sec.is_some_and(|d| (4..=5).contains(&d)), "{:?}", e.duration_sec);
        assert!(e.thumbnail.is_some_and(|c| c.starts_with("file://")));
        // The engine's own demux and decode path.
        assert!(crate::audio::probe_for_test(&StreamInfo::file(f, None)) > 4.0, "{}", f.display());
    }
}
