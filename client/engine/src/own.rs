//! Playlists Serafin keeps itself, holding songs of any source as they are (`playlists/`, one file each). Linked devices
//! edit the same ones, so every value carries when and where it was last changed: the later change wins, and a device
//! that says how far it has heard of each other one (`have`) gets exactly the values changed since, down to a single song.

use crate::store::{now_ms, replace};
use crate::{say, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serafin_sources::{Held, Item, ItemKind, Move, Page, Track};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const SOURCE: &str = "serafin";

/// The songs liked here rather than on an account: a playlist that never gets a title, so no device lists it among the
/// others. A song taken off stays as that, which also hides it from a read-only account's likes.
pub const LIKED: &str = "00000000000011ed";

/// A value, when it was set (epoch ms, never twice the same on one device) and by which device.
type Set<T> = (T, u64, String);
/// The last change heard of from each device.
pub type Have = BTreeMap<String, u64>;

/// A playlist, or in a [`Delta`] what changed about it.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct List {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<Set<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    about: Option<Set<String>>,
    /// A picture as base64; empty for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<Set<String>>,
    /// Deleted, for good.
    #[serde(skip_serializing_if = "Option::is_none")]
    gone: Option<Set<bool>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    songs: BTreeMap<String, Song>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Song {
    /// What it is; null once it was taken off.
    #[serde(skip_serializing_if = "Option::is_none")]
    track: Option<Set<Value>>,
    /// The songs go by this number.
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<Set<f64>>,
}

/// What a device that has `from` needs to have `to`.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Delta {
    from: Have,
    to: Have,
    lists: BTreeMap<String, Packed>,
}

/// The fields of a song in the order their columns are sent. Only ever add to the end.
const COLUMNS: [&str; 13] = ["title", "artists", "album", "durationSec", "thumbnail", "source", "artistId", "artistIds", "albumId", "explicit", "video", "disc", "trackNo"];

/// Changes to a playlist as they are sent: a column per value instead of an object per song, which leaves out the names and
/// compresses to about three quarters.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Packed {
    /// All but the songs.
    #[serde(flatten)]
    head: List,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ids: Vec<String>,
    /// Per song: 0 when what it is did not change, 1 when it was taken off, 2 when it is in `columns`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    what: Vec<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    columns: Vec<Vec<Value>>,
    /// Per song, null when it did not move.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    places: Vec<Option<f64>>,
    /// When each of those values was set, as the time since the one before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    at: Vec<i64>,
    /// By which of `devices`; left out when it is one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    by: Vec<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    devices: Vec<String>,
}

impl From<List> for Packed {
    fn from(mut l: List) -> Self {
        let mut songs: Vec<_> = std::mem::take(&mut l.songs).into_iter().collect();
        // Those added together lie together, and so do their times.
        songs.sort_by_key(|(_, s)| s.track.as_ref().map(|t| t.1).max(s.place.as_ref().map(|p| p.1)));
        let mut p = Packed { head: l, ..Default::default() };
        let mut last = 0;
        let mut stamp = |p: &mut Packed, at: u64, dev: String| {
            p.at.push(at as i64 - last);
            last = at as i64;
            let n = p.devices.iter().position(|d| *d == dev).unwrap_or_else(|| {
                p.devices.push(dev);
                p.devices.len() - 1
            });
            p.by.push(n);
        };
        p.columns = vec![vec![]; COLUMNS.len()];
        for (id, s) in songs {
            p.ids.push(id);
            p.what.push(match &s.track {
                None => 0,
                Some(t) if t.0.is_null() => 1,
                Some(_) => 2,
            });
            if let Some((mut t, at, dev)) = s.track {
                if !t.is_null() {
                    p.columns.iter_mut().zip(COLUMNS).for_each(|(c, k)| c.push(t[k].take()));
                }
                stamp(&mut p, at, dev);
            }
            p.places.push(s.place.as_ref().map(|p| p.0));
            if let Some((_, at, dev)) = s.place {
                stamp(&mut p, at, dev);
            }
        }
        // What no song has is worth a bracket, not a null each.
        p.columns.iter_mut().filter(|c| c.iter().all(Value::is_null)).for_each(Vec::clear);
        while p.columns.pop_if(|c| c.is_empty()).is_some() {}
        if p.devices.len() == 1 {
            p.by.clear();
        }
        p
    }
}

impl From<Packed> for List {
    fn from(mut p: Packed) -> Self {
        let mut l = p.head;
        let (mut n, mut row, mut last) = (0, 0, 0);
        // A frame that doesn't add up ends the list early instead of guessing.
        let mut stamp = || {
            last += *p.at.get(n)?;
            let dev = p.devices.get(p.by.get(n).copied().unwrap_or(0))?;
            n += 1;
            Some((last as u64, dev.clone()))
        };
        for (i, id) in p.ids.into_iter().enumerate() {
            let mut s = Song::default();
            let what = p.what.get(i).copied().unwrap_or(0);
            if what > 0 {
                let mut t = Value::Null;
                if what == 2 {
                    t = serde_json::json!({ "id": id });
                    for (c, k) in p.columns.iter_mut().zip(COLUMNS) {
                        if let Some(v) = c.get_mut(row).map(Value::take).filter(|v| !v.is_null()) {
                            t[k] = v;
                        }
                    }
                    row += 1;
                }
                let Some((at, dev)) = stamp() else { break };
                s.track = Some((t, at, dev));
            }
            if let Some(place) = p.places.get(i).copied().flatten() {
                let Some((at, dev)) = stamp() else { break };
                s.place = Some((place, at, dev));
            }
            l.songs.insert(id, s);
        }
        l
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// This device among the others.
    me: String,
    have: Have,
    #[serde(skip)]
    lists: BTreeMap<String, List>,
}

pub struct Own {
    dir: PathBuf,
    state: Mutex<Option<State>>,
}

fn take<T>(mine: &mut Option<Set<T>>, theirs: Option<Set<T>>) -> bool {
    let newer = theirs.as_ref().is_some_and(|t| mine.as_ref().is_none_or(|m| (t.1, &t.2) > (m.1, &m.2)));
    if newer {
        *mine = theirs;
    }
    newer
}

fn since<T: Clone>(v: &Option<Set<T>>, have: &Have) -> Option<Set<T>> {
    v.clone().filter(|v| v.1 > have.get(&v.2).copied().unwrap_or(0))
}

/// Only what says something: a song is some 300 bytes instead of 700.
fn slim(t: &Track) -> Result<Value> {
    let t = Track { liked: false, matched: false, ..t.clone() };
    let mut v = serde_json::to_value(t).map_err(say)?;
    if let Some(m) = v.as_object_mut() {
        m.retain(|_, v| !(v.is_null() || *v == false || *v == "" || v.as_array().is_some_and(Vec::is_empty)));
    }
    Ok(v)
}

impl List {
    fn merge(&mut self, new: List) -> bool {
        let mut changed = take(&mut self.title, new.title) | take(&mut self.about, new.about) | take(&mut self.cover, new.cover) | take(&mut self.gone, new.gone);
        for (id, s) in new.songs {
            let mine = self.songs.entry(id).or_default();
            changed |= take(&mut mine.track, s.track) | take(&mut mine.place, s.place);
        }
        if self.gone.is_some() {
            *self = List { gone: self.gone.take(), ..Default::default() };
        }
        changed
    }

    fn since(&self, have: &Have) -> Option<List> {
        let songs: BTreeMap<_, _> = self.songs.iter().map(|(id, s)| (id.clone(), Song { track: since(&s.track, have), place: since(&s.place, have) })).filter(|(_, s)| s.track.is_some() || s.place.is_some()).collect();
        let l = List { title: since(&self.title, have), about: since(&self.about, have), cover: since(&self.cover, have), gone: since(&self.gone, have), songs };
        (l.title.is_some() || l.about.is_some() || l.cover.is_some() || l.gone.is_some() || !l.songs.is_empty()).then_some(l)
    }

    /// The songs on it in order, each with its place.
    fn songs(&self) -> Vec<(&str, f64, &Value)> {
        let mut on: Vec<_> = self.songs.iter().filter_map(|(id, s)| Some((id.as_str(), s.place.as_ref().map_or(0., |p| p.0), s.track.as_ref().map(|t| &t.0).filter(|t| !t.is_null())?))).collect();
        on.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(b.0)));
        on
    }
}

impl State {
    /// When a change made now happened: later than anything seen, whatever the clocks say.
    fn stamp<T>(&mut self, v: T) -> Option<Set<T>> {
        let at = now_ms().max(self.have.values().max().map_or(0, |t| t + 1));
        self.have.insert(self.me.clone(), at);
        Some((v, at, self.me.clone()))
    }

    fn put(&mut self, id: &str, song: &str, place: f64) {
        let place = self.stamp(place);
        self.lists.entry(id.into()).or_default().songs.entry(song.into()).or_default().place = place;
    }
}

impl Own {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, state: Mutex::default() }
    }

    /// The id of one of these playlists, from what the app calls it.
    pub fn id(full: &str) -> Option<&str> {
        full.strip_prefix("serafin:")
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        let mut state = self.state.held();
        if state.is_none() {
            *state = Some(self.load()?);
        }
        f(state.as_mut().unwrap())
    }

    fn load(&self) -> Result<State> {
        let mut s: State = std::fs::read(self.dir.join("state")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if s.me.is_empty() {
            s.me = random()?;
        }
        for f in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
            let Some(id) = f.file_stem().and_then(|n| n.to_str()) else { continue };
            match std::fs::read(&f).map_err(say).and_then(|b| serde_json::from_slice::<List>(&b).map_err(say)) {
                Ok(l) => drop(s.lists.insert(id.into(), l)),
                // Asked for again from the other devices, whose changes would else count as known.
                Err(e) => {
                    eprintln!("playlists: can't read {}: {e}", f.display());
                    s.have.retain(|d, _| *d == s.me);
                }
            }
        }
        Ok(s)
    }

    /// Writes the lists in `ids`, then how far they go.
    fn save<'a>(&self, s: &State, ids: impl IntoIterator<Item = &'a str>) -> Result<()> {
        for id in ids {
            replace(&self.file(id), &serde_json::to_vec(&s.lists[id]).map_err(say)?)?;
        }
        replace(&self.dir.join("state"), &serde_json::to_vec(s).map_err(say)?)
    }

    /// Changes one that is there, and saves it.
    fn change<R>(&self, id: &str, f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        self.with(|s| {
            if s.lists.get(id).is_none_or(|l| l.gone.is_some()) {
                return Err("This playlist was deleted".into());
            }
            let r = f(s)?;
            self.save(s, [id])?;
            Ok(r)
        })
    }

    pub fn create(&self, title: &str, about: &str, tracks: &[Track]) -> Result<String> {
        let id = random()?;
        self.with(|s| {
            let l = List { title: s.stamp(title.into()), about: s.stamp(about.to_string()).filter(|a| !a.0.is_empty()), ..Default::default() };
            s.lists.insert(id.clone(), l);
            Ok(())
        })?;
        self.add(&id, tracks, false)?;
        Ok(format!("{SOURCE}:{id}"))
    }

    pub fn add(&self, id: &str, tracks: &[Track], top: bool) -> Result<()> {
        self.change(id, |s| {
            let on = s.lists[id].songs();
            let (first, last) = (on.first().map_or(0., |s| s.1), on.last().map_or(0., |s| s.1));
            let mut seen: HashSet<String> = on.iter().map(|s| s.0.to_string()).collect();
            let new: Vec<&Track> = tracks.iter().filter(|t| !t.id.is_empty() && seen.insert(t.id.clone())).collect();
            for (i, t) in new.iter().enumerate() {
                let track = s.stamp(slim(t)?);
                s.lists.get_mut(id).unwrap().songs.entry(t.id.clone()).or_default().track = track;
                s.put(id, &t.id, if top { first - (new.len() - i) as f64 } else { last + 1. + i as f64 });
            }
            Ok(())
        })
    }

    pub fn remove(&self, id: &str, songs: &[String]) -> Result<()> {
        self.change(id, |s| {
            for song in songs {
                let off = s.stamp(Value::Null);
                if let Some(mine) = s.lists.get_mut(id).unwrap().songs.get_mut(song) {
                    mine.track = off;
                }
            }
            Ok(())
        })
    }

    pub fn reorder(&self, id: &str, moves: &[Move]) -> Result<()> {
        self.change(id, |s| {
            for (song, before) in moves {
                let rest: Vec<(String, f64)> = s.lists[id].songs().into_iter().filter(|o| o.0 != song).map(|o| (o.0.to_string(), o.1)).collect();
                let at = before.as_ref().and_then(|b| rest.iter().position(|o| o.0 == *b)).unwrap_or(rest.len());
                let place = match (at.checked_sub(1).map(|i| rest[i].1), rest.get(at).map(|o| o.1)) {
                    (Some(a), Some(b)) => (a + b) / 2.,
                    (Some(a), None) => a + 1.,
                    (None, Some(b)) => b - 1.,
                    (None, None) => 0.,
                };
                s.put(id, song, place);
                // Halved until nothing fits in between any more.
                if at > 0 && place <= rest[at - 1].1 || rest.get(at).is_some_and(|o| place >= o.1) {
                    let mut all: Vec<String> = rest.into_iter().map(|o| o.0).collect();
                    all.insert(at, song.clone());
                    all.iter().enumerate().for_each(|(i, o)| s.put(id, o, i as f64));
                }
            }
            Ok(())
        })
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.change(id, |s| {
            let v = s.stamp(title.to_string());
            s.lists.get_mut(id).unwrap().title = v;
            Ok(())
        })
    }

    pub fn describe(&self, id: &str, about: &str) -> Result<()> {
        self.change(id, |s| {
            let v = s.stamp(about.to_string());
            s.lists.get_mut(id).unwrap().about = v;
            Ok(())
        })
    }

    pub fn set_cover(&self, id: &str, picture: &[u8]) -> Result<()> {
        self.change(id, |s| {
            let v = s.stamp(STANDARD.encode(picture));
            s.lists.get_mut(id).unwrap().cover = v;
            Ok(())
        })
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        self.change(id, |s| {
            let gone = s.stamp(true);
            s.lists.insert(id.into(), List { gone, ..Default::default() });
            Ok(())
        })
    }

    /// The picture as a file, under a name of its own each time: the app keeps pictures by address.
    fn cover(&self, id: &str, l: &List) -> Option<String> {
        let (data, at, _) = l.cover.as_ref().filter(|c| !c.0.is_empty())?;
        let file = self.dir.join("covers").join(format!("{id}-{at}.jpg"));
        if !file.is_file() {
            old_covers(&self.dir.join("covers"), id);
            replace(&file, &STANDARD.decode(data).ok()?).ok()?;
        }
        Some(format!("file://{}", file.display()))
    }

    fn item(&self, id: &str, l: &List) -> Item {
        let songs = l.songs();
        Item {
            id: format!("{SOURCE}:{id}"),
            kind: ItemKind::Playlist,
            title: l.title.as_ref().map(|t| t.0.clone()).unwrap_or_default(),
            subtitle: Some(format!("{} song{}", songs.len(), if songs.len() == 1 { "" } else { "s" })),
            thumbnail: self.cover(id, l).or_else(|| songs.iter().find_map(|s| s.2["thumbnail"].as_str().map(String::from))),
            source: Some(SOURCE.into()),
            editable: true,
            mine: true,
            ..Default::default()
        }
    }

    /// All of them, the last made first.
    pub fn list(&self) -> Result<Vec<Item>> {
        self.with(|s| {
            let mut all: Vec<_> = s.lists.iter().filter(|(_, l)| l.gone.is_none() && l.title.is_some()).collect();
            all.sort_by_key(|(_, l)| std::cmp::Reverse(l.songs.values().filter_map(|s| s.place.as_ref()).map(|p| p.1).chain(l.title.as_ref().map(|t| t.1)).min()));
            Ok(all.into_iter().map(|(id, l)| self.item(id, l)).collect())
        })
    }

    pub fn page(&self, id: &str) -> Result<Page> {
        self.with(|s| {
            let l = s.lists.get(id).filter(|l| l.gone.is_none()).ok_or("This playlist was deleted")?;
            let tracks = l.songs().into_iter().filter_map(|s| Track::deserialize(s.2).ok()).collect();
            // The page counts its songs itself.
            Ok(Page { item: Item { subtitle: None, ..self.item(id, l) }, tracks, description: l.about.as_ref().map(|a| a.0.clone()).filter(|a| !a.is_empty()), ..Default::default() })
        })
    }

    pub fn like(&self, t: &Track) -> Result<()> {
        self.with(|s| {
            let first = s.lists.get(LIKED).and_then(|l| l.songs().first().map(|s| s.1)).unwrap_or_default();
            let track = s.stamp(slim(t)?);
            s.lists.entry(LIKED.into()).or_default().songs.entry(t.id.clone()).or_default().track = track;
            s.put(LIKED, &t.id, first - 1.);
            self.save(s, [LIKED])
        })
    }

    /// Takes a song off the likes; with `hide` it is remembered even if it wasn't one of them.
    pub fn unlike(&self, song: &str, hide: bool) -> Result<()> {
        self.with(|s| {
            if !hide && !s.lists.get(LIKED).is_some_and(|l| l.songs.contains_key(song)) {
                return Ok(());
            }
            let off = s.stamp(Value::Null);
            s.lists.entry(LIKED.into()).or_default().songs.entry(song.into()).or_default().track = off;
            self.save(s, [LIKED])
        })
    }

    /// The songs liked here, the last first, and the ids taken off.
    pub fn likes(&self) -> Result<(Vec<Track>, Vec<String>)> {
        self.with(|s| {
            let Some(l) = s.lists.get(LIKED) else { return Ok(Default::default()) };
            let on = l.songs().into_iter().filter_map(|s| Track::deserialize(s.2).ok()).map(|t| Track { liked: true, ..t }).collect();
            let off = l.songs.iter().filter(|(_, s)| s.track.as_ref().is_some_and(|t| t.0.is_null())).map(|(id, _)| id.clone()).collect();
            Ok((on, off))
        })
    }

    /// This device, and how far it has heard of each.
    pub fn have(&self) -> Result<(String, Have)> {
        self.with(|s| Ok((s.me.clone(), s.have.clone())))
    }

    /// What a device that has `from` lacks, if anything.
    pub fn since(&self, from: Have) -> Result<Option<Delta>> {
        self.with(|s| {
            let lists: BTreeMap<_, _> = s.lists.iter().filter_map(|(id, l)| Some((id.clone(), l.since(&from)?.into()))).collect();
            Ok((!lists.is_empty()).then(|| Delta { from, to: s.have.clone(), lists }))
        })
    }

    /// Takes over what is newer. Returns the playlists that changed, and whether something before it is still missing here.
    pub fn merge(&self, d: Delta) -> Result<(Vec<String>, bool)> {
        self.with(|s| {
            // Ids become file names.
            let news = d.lists.into_iter().filter(|(id, _)| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
            let changed: Vec<String> = news.filter_map(|(id, l)| s.lists.entry(id.clone()).or_default().merge(l.into()).then_some(id)).collect();
            let gap = d.from.iter().any(|(dev, at)| s.have.get(dev).copied().unwrap_or(0) < *at);
            if !gap {
                for (dev, at) in d.to {
                    let mine = s.have.entry(dev).or_default();
                    *mine = at.max(*mine);
                }
            }
            self.save(s, changed.iter().map(String::as_str))?;
            Ok((changed.into_iter().map(|id| format!("{SOURCE}:{id}")).collect(), gap))
        })
    }
}

fn random() -> Result<String> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(say)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn old_covers(dir: &Path, id: &str) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|f| f.file_name().to_string_lossy().starts_with(id)) {
        let _ = std::fs::remove_file(f.path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Track {
        Track { id: id.into(), title: id.into(), source: "spotify".into(), ..Default::default() }
    }

    fn device(name: &str) -> Own {
        let dir = std::env::temp_dir().join(format!("serafin-own-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Own::new(dir)
    }

    fn ids(o: &Own, list: &str) -> String {
        o.page(list).unwrap().tracks.into_iter().map(|t| t.id).collect()
    }

    /// What `a` sends when greeted by `b`.
    fn sync(a: &Own, b: &Own) -> usize {
        let Some(d) = a.since(b.have().unwrap().1).unwrap() else { return 0 };
        let size = serde_json::to_vec(&d).unwrap().len();
        assert!(!b.merge(d).unwrap().1);
        size
    }

    #[test]
    fn two_devices_edit_one_playlist() {
        let (a, b) = (device("a"), device("b"));
        let full = a.create("Mix", "", &["a", "b", "c", "d"].map(song)).unwrap();
        let id = Own::id(&full).unwrap();
        let first = sync(&a, &b);
        assert_eq!(ids(&b, id), "abcd");
        // Apart, each does something else.
        a.reorder(id, &[("d".into(), Some("a".into()))]).unwrap();
        a.remove(id, &["b".into()]).unwrap();
        b.add(id, &[song("e")], false).unwrap();
        b.rename(id, "Mixed").unwrap();
        let second = sync(&a, &b);
        sync(&b, &a);
        assert_eq!((ids(&a, id), ids(&b, id)), ("dace".into(), "dace".into()));
        assert_eq!(a.page(id).unwrap().item.title, "Mixed");
        assert!(second < first, "{second} of {first}");
        assert_eq!(sync(&a, &b) + sync(&b, &a), 0);
        // Put back where it was, as Undo does.
        a.add(id, &[song("b")], false).unwrap();
        a.reorder(id, &[("b".into(), Some("c".into()))]).unwrap();
        assert_eq!(ids(&a, id), "dabce");
        // Kept across a restart; a deletion wins over an edit made meanwhile.
        let a = Own::new(a.dir.clone());
        assert_eq!(ids(&a, id), "dabce");
        a.delete(id).unwrap();
        b.add(id, &[song("f")], false).unwrap();
        sync(&b, &a);
        sync(&a, &b);
        assert!(a.list().unwrap().is_empty() && b.list().unwrap().is_empty());
    }

    #[test]
    fn every_field_of_a_song_arrives() {
        let (a, b) = (device("f"), device("g"));
        let t = Track { id: "x".into(), title: "X".into(), artists: vec!["A".into(), "B".into()], album: Some("R".into()), duration_sec: Some(9), thumbnail: Some("t".into()), source: "yt".into(), artist_id: Some("i".into()), artist_ids: vec!["i".into(), String::new()], album_id: Some("r".into()), explicit: true, video: true, disc: Some(2), track_no: Some(3), liked: false, matched: false };
        let names: Vec<String> = slim(&t).unwrap().as_object().unwrap().keys().filter(|k| *k != "id").cloned().collect();
        assert!(names.len() == COLUMNS.len() && names.iter().all(|n| COLUMNS.contains(&n.as_str())), "a new field needs a column");
        let full = a.create("Mix", "", &[song("s"), t.clone()]).unwrap();
        sync(&a, &b);
        let got = b.page(Own::id(&full).unwrap()).unwrap().tracks;
        assert_eq!(slim(&got[1]).unwrap(), slim(&t).unwrap());
        // The files say the same on both, so nothing was lost or made up.
        let read = |o: &Own| std::fs::read(o.file(Own::id(&full).unwrap())).unwrap();
        assert_eq!(read(&a), read(&b));
    }

    #[test]
    fn likes_sync_and_stay_off() {
        let (a, b) = (device("h"), device("i"));
        a.like(&song("a")).unwrap();
        a.like(&song("b")).unwrap();
        a.unlike("never", false).unwrap();
        a.unlike("theirs", true).unwrap();
        a.unlike("a", false).unwrap();
        sync(&a, &b);
        let (on, off) = b.likes().unwrap();
        assert_eq!(on.iter().map(|t| t.id.as_str()).collect::<String>(), "b");
        assert!(off.contains(&"a".to_string()) && off.contains(&"theirs".to_string()) && off.len() == 2);
        a.like(&song("a")).unwrap();
        assert_eq!(a.likes().unwrap().0[0].id, "a");
        assert!(a.list().unwrap().is_empty(), "not one of the playlists");
    }

    #[test]
    fn a_missed_change_is_asked_for_again() {
        let (a, b) = (device("c"), device("d"));
        let full = a.create("Mix", "", &[song("a")]).unwrap();
        let before = a.have().unwrap().1;
        a.add(Own::id(&full).unwrap(), &[song("b")], false).unwrap();
        // Only the second change arrives: it must not pass for all there is.
        let (_, gap) = b.merge(a.since(before).unwrap().unwrap()).unwrap();
        assert!(gap);
        sync(&a, &b);
        assert_eq!(ids(&b, Own::id(&full).unwrap()), "ab");
    }

    #[test]
    fn moving_to_the_same_place_forever_keeps_the_order() {
        let a = device("e");
        let full = a.create("Mix", "", &["a", "b", "c"].map(song)).unwrap();
        let id = Own::id(&full).unwrap();
        for i in 0..200 {
            let (x, y) = if i % 2 == 0 { ("c", "b") } else { ("b", "c") };
            a.reorder(id, &[(x.into(), Some(y.into()))]).unwrap();
            assert_eq!(ids(&a, id), format!("a{x}{y}"));
        }
    }
}
