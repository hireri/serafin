//! Whether two listings from different services are the same recording.

use serafin_sources::Held;
use crate::store::{now_ms, replace};
use serafin_sources::Track;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Lowercase words without accents or punctuation, in any script.
pub fn normalized(s: &str) -> String {
    let plain: String = s.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

const VERSIONS: [&str; 11] = ["remix", "live", "acoustic", "instrumental", "unplugged", "extended", "sped up", "slowed", "nightcore", "karaoke", "cover"];

fn versions(title: &str) -> BTreeSet<&'static str> {
    let padded = format!(" {} ", normalized(title));
    VERSIONS.into_iter().filter(|v| padded.contains(&format!(" {v} "))).collect()
}

/// The title without bracketed parts and without the artist in front of a dash.
fn core(title: &str, artist: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0);
    for c in title.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                out.push(' ');
            }
            ')' | ']' | '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let artist = normalized(artist);
    match out.split_once(" - ") {
        Some((head, tail)) => {
            let head_n = normalized(head);
            let by = !artist.is_empty() && (artist.contains(&head_n) || head_n.contains(&artist));
            normalized(if by { tail } else { head })
        }
        None => normalized(&out),
    }
}

/// Written in letters other than Latin ones.
fn foreign(s: &str) -> bool {
    s.nfkd().any(|c| c.is_alphabetic() && !is_combining_mark(c) && c > '\u{24f}')
}

/// Every name a title goes by: its core, and both halves of one given in two scripts ("祝福 - The Blessing").
fn cores(title: &str, artist: &str) -> Vec<String> {
    let mut all = vec![core(title, artist)];
    if let Some((a, b)) = title.split_once(" - ").filter(|(a, b)| foreign(a) != foreign(b)) {
        all.extend([core(a, artist), core(b, artist)]);
    }
    all.retain(|c| !c.is_empty());
    all
}

/// Japanese in Latin letters without spaces or long vowels, which everyone writes differently.
fn sound(s: &str) -> String {
    let latin = crate::lyrics::romanize(s);
    let mut s = normalized(if latin.is_empty() { s } else { &latin }).replace(' ', "");
    for (long, short) in [("ou", "o"), ("oo", "o"), ("uu", "u"), ("wo", "o")] {
        s = s.replace(long, short);
    }
    s
}

fn names(artists: &str) -> BTreeSet<String> {
    let mut names = vec![String::new()];
    for word in artists.replace([',', '&', '/'], " , ").split_whitespace() {
        match word.to_lowercase().trim_end_matches('.') {
            "," | "feat" | "ft" | "featuring" | "x" => names.push(String::new()),
            _ => {
                let name = names.last_mut().unwrap();
                name.push(' ');
                name.push_str(word);
            }
        }
    }
    names.iter().map(|n| normalized(n)).filter(|n| !n.is_empty()).collect()
}

pub struct Wanted<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub seconds: Option<u32>,
    pub album: Option<&'a str>,
    /// Its place on the album's first disc.
    pub no: Option<u32>,
}

/// `None` when `hit` is something else. A song by other artists only counts when the title and the length are the same.
fn score(hit: &Track, want: &Wanted) -> Option<u32> {
    if versions(want.title) != versions(&hit.title) {
        return None;
    }
    let (a, b) = (cores(want.title, want.artist), cores(&hit.title, want.artist));
    let shared = !names(want.artist).is_disjoint(&names(&hit.artists.join(", ")));
    let drift = want.seconds.zip(hit.duration_sec).map(|(a, b)| a.abs_diff(b));
    let long = |s: &str| s.chars().count() > 3;
    let exact = a.iter().any(|a| b.contains(a));
    let part = || a.iter().any(|a| b.iter().any(|b| long(a) && long(b) && (a.contains(b.as_str()) || b.contains(a.as_str()))));
    let sounds = || shared && drift.is_some_and(|d| d <= 3) && a.iter().any(|a| b.iter().any(|b| foreign(a) != foreign(b) && sound(a) == sound(b)));
    if !exact && !part() && !sounds() {
        return None;
    }
    if drift.is_some_and(|d| d > 30) || !(shared || exact && drift.is_some_and(|d| d <= 2)) {
        return None;
    }
    let close = match drift {
        None => 0,
        Some(..=3) => 25,
        Some(..=10) => 15,
        Some(_) => 5,
    };
    let album = want.album.zip(hit.album.as_deref()).is_some_and(|(a, b)| !a.is_empty() && normalized(a) == normalized(b));
    Some(if exact { 100 } else { 60 } + if shared { 40 } else { 0 } + close + if album { 10 } else { 0 })
}

/// The first of equals wins: services list their likeliest hit first.
pub fn best(hits: Vec<Track>, want: &Wanted) -> Option<Track> {
    let mut top: Option<(u32, Track)> = None;
    for hit in hits {
        if let Some(s) = score(&hit, want).filter(|s| top.as_ref().is_none_or(|t| *s > t.0)) {
            top = Some((s, hit));
        }
    }
    top.map(|t| t.1)
}

/// The song among the tracks of its own album, where a title in another language is told by its place or, failing that,
/// its length. Nothing when two tracks are about as long.
pub fn on_album(tracks: Vec<Track>, want: &Wanted) -> Option<Track> {
    if let Some(t) = best(tracks.clone(), want) {
        return Some(t);
    }
    let seconds = want.seconds?;
    let place = want.no.and_then(|n| tracks.get(n.checked_sub(1)? as usize));
    if let Some(t) = place.filter(|t| t.duration_sec.is_some_and(|d| d.abs_diff(seconds) <= 3) && versions(&t.title) == versions(want.title)) {
        return Some(t.clone());
    }
    let mut near: Vec<(u32, Track)> = tracks
        .into_iter()
        .filter(|t| foreign(&t.title) != foreign(want.title) && versions(&t.title) == versions(want.title))
        .filter_map(|t| Some((t.duration_sec?.abs_diff(seconds), t)))
        .collect();
    near.sort_by_key(|n| n.0);
    let clear = near.get(1).is_none_or(|second| second.0 >= near[0].0 + 2);
    near.into_iter().next().filter(|n| n.0 <= 2 && clear).map(|n| n.1)
}

/// [`on_album`], taking the song off the list so that no other song of the album gets it too. A blank keeps the places.
// ponytail: claims live as long as the fetched album, not across restarts; persist them if saved matches still collide.
pub fn claim(tracks: &mut [Track], want: &Wanted) -> Option<Track> {
    let found = on_album(tracks.to_vec(), want)?;
    if let Some(t) = tracks.iter_mut().find(|t| t.id == found.id) {
        *t = Track::default();
    }
    Some(found)
}

/// Whether an album in search results ("Artists · 2023") is the one the song is on.
pub fn same_album(title: &str, by: &str, want: &Wanted) -> bool {
    let (a, b) = (core(title, ""), core(want.album.unwrap_or_default(), ""));
    !a.is_empty() && a == b && !names(want.artist).is_disjoint(&names(by.split(" · ").next().unwrap_or_default()))
}

/// The upload on youtube.com that is this song: as long, and naming both it and the artist.
pub fn upload(hits: Vec<Track>, want: &Wanted) -> Option<Track> {
    let (title, artists, seconds) = (core(want.title, want.artist), names(want.artist), want.seconds?);
    let within = |text: &str, part: &str| format!(" {text} ").contains(&format!(" {part} "));
    hits.into_iter().find(|t| {
        let (name, channel) = (normalized(&t.title), normalized(&t.artists.join(" ")));
        !title.is_empty()
            && within(&name, &title)
            && title != channel
            && artists.iter().any(|a| within(&channel, a) || within(&name, a) && *a != title)
            && versions(&t.title) == versions(want.title)
            && !["歌ってみた", "カバー", "reaction", "tutorial"].iter().any(|w| t.title.to_lowercase().contains(w))
            && t.duration_sec.is_some_and(|d| d.abs_diff(seconds) <= 3)
    })
}

/// Like [`best`], but only the same edit, to stand in for a song that can't be played.
pub fn same_edit(hits: Vec<Track>, title: &str, artist: &str, seconds: Option<u32>) -> Option<Track> {
    let near = |t: &Track| seconds.zip(t.duration_sec).is_none_or(|(a, b)| a.abs_diff(b) <= 5);
    best(hits.into_iter().filter(near).collect(), &Wanted { title, artist, seconds, album: None, no: None })
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// [`RULES`] as it was when this was looked up.
    #[serde(default)]
    rules: u8,
    #[serde(default)]
    track: Option<Track>,
    #[serde(default)]
    at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Entries {
    entries: HashMap<String, Entry>,
}

/// Which YouTube Music song each Spotify track turned out to be, kept in `spotify-matches.json`.
pub struct Matches {
    file: PathBuf,
    entries: Mutex<Entries>,
    saving: Mutex<bool>,
}

/// Raised when matching changes enough that saved answers are worth looking up once more.
const RULES: u8 = 1;

/// A song that wasn't found is looked for again after a day.
const MISS_MS: u64 = 24 * 60 * 60 * 1000;

impl Matches {
    pub fn load(file: PathBuf) -> Arc<Self> {
        let entries = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Arc::new(Self { file, entries: Mutex::new(entries), saving: Mutex::new(false) })
    }

    pub fn key(id: &str, want: &Wanted) -> String {
        if !id.is_empty() {
            return format!("spotify:{}", id.trim_start_matches("spotify:"));
        }
        let seconds = want.seconds.map_or(String::new(), |s| s.to_string());
        format!("meta:{}|{}|{seconds}|{}", normalized(want.title), normalized(want.artist), normalized(want.album.unwrap_or_default()))
    }

    /// `Some(None)` when it is known not to be there.
    pub fn get(&self, key: &str) -> Option<Option<Track>> {
        let entries = self.entries.held();
        let e = entries.entries.get(key)?;
        (e.rules == RULES && (e.track.is_some() || now_ms().saturating_sub(e.at) < MISS_MS)).then(|| e.track.clone())
    }

    pub fn clear(&self) -> crate::Result<()> {
        self.entries.held().entries.clear();
        match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Can't clear match cache: {e}")),
            _ => Ok(()),
        }
    }

    pub fn put(self: &Arc<Self>, key: String, track: Option<Track>) {
        self.entries.held().entries.insert(key, Entry { rules: RULES, track, at: now_ms() });
        // Matches come in bursts, so one save covers a couple of seconds of them.
        if !std::mem::replace(&mut *self.saving.held(), true) {
            let me = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                *me.saving.held() = false;
                let bytes = serde_json::to_vec(&*me.entries.held());
                if let Err(e) = bytes.map_err(|e| e.to_string()).and_then(|b| replace(&me.file, &b)) {
                    eprintln!("matches: {e}");
                }
            });
        }
    }
}
