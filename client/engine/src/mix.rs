//! The enabled sources merged into one Home, one search and one library. A slow or failing source leaves the others.

use crate::matching::normalized;
use crate::own;
use crate::registry::Live;
use crate::store::{replace, SourceConfig};
use crate::{fan, kind_of, namespace as ns, say, Engine, Result};
use serafin_sources::{Item, ItemKind, Section, Source, Track};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

const SHELVES: [(&str, &str); 5] =
    [("continue", "Continue listening"), ("recent", "Recently added"), ("mixes", "Mixes for you"), ("discover", "Discover"), ("played", "Most played")];
const PATIENCE: Duration = Duration::from_secs(12);

/// One from each list in turn.
pub fn interleave<T>(lists: Vec<Vec<T>>) -> Vec<T> {
    let mut lists: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut out = vec![];
    loop {
        let before = out.len();
        out.extend(lists.iter_mut().filter_map(Iterator::next));
        if out.len() == before {
            return out;
        }
    }
}

/// The same thing listed by two sources has the same key; versions (live, remix) stay apart.
fn key(i: &Item) -> (ItemKind, String, String) {
    let (title, by) = (normalized(&i.title), normalized(i.subtitle.as_deref().unwrap_or_default()));
    // A title of symbols only would otherwise be a duplicate of every other one.
    (i.kind, if title.is_empty() { i.title.clone() } else { title }, by)
}

pub(crate) fn liked_item(combined: bool) -> Item {
    let title = if combined { "Liked Songs" } else { "Liked in Serafin" };
    Item { id: format!("{}:{}", own::SOURCE, own::LIKED), kind: ItemKind::Playlist, title: title.into(), source: Some(own::SOURCE.into()), ..Default::default() }
}

pub fn dedupe(mut items: Vec<Item>) -> Vec<Item> {
    let mut seen = HashSet::new();
    items.retain(|i| seen.insert(key(i)));
    items
}

/// `got` has each source's sections, in order.
pub fn merge_home(got: Vec<Vec<Section>>, separate: bool) -> Vec<Section> {
    if separate {
        return got.into_iter().flatten().collect();
    }
    let mut out = vec![];
    for (shelf, title) in SHELVES {
        let lists: Vec<Vec<Item>> = got.iter().map(|s| s.iter().filter(|s| s.shelf.as_deref() == Some(shelf)).flat_map(|s| s.items.clone()).collect()).collect();
        let mut items = dedupe(interleave(lists));
        items.truncate(20);
        if !items.is_empty() {
            out.push(Section { title: title.into(), items, shelf: Some(shelf.into()), source: None });
        }
    }
    out.extend(got.into_iter().flatten().filter(|s| s.shelf.is_none()));
    out
}

/// By how well each hit matches, so that a source with many weak hits can't bury another's best. `lists` says for each
/// source whether it is the user's own library; those come first and win ties.
pub fn rank(query: &str, lists: Vec<(bool, Vec<Item>)>) -> Vec<Item> {
    let query = normalized(query);
    let query: HashSet<&str> = query.split(' ').filter(|w| !w.is_empty()).collect();
    let mut scored: Vec<(f64, Item)> = vec![];
    for (own, items) in lists {
        for (rank, i) in items.into_iter().enumerate() {
            let (title, by) = (normalized(&i.title), normalized(i.subtitle.as_deref().unwrap_or_default()));
            let title: Vec<&str> = title.split(' ').filter(|w| !w.is_empty()).collect();
            let share = |n: usize, of: usize| if of == 0 { 0. } else { n as f64 / of as f64 };
            let coverage = share(query.iter().filter(|w| title.contains(w) || by.split(' ').any(|b| b == **w)).count(), query.len());
            let precision = share(title.iter().filter(|w| query.contains(*w)).count(), title.len());
            let score = 0.45 * coverage + 0.35 * precision + 0.15 / (1. + rank as f64 * 0.3) + if own { 0.05 } else { 0. } - if i.video { 0.1 } else { 0. };
            scored.push((score, i));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = HashSet::new();
    // An artist's subtitle (a genre, or nothing) differs between services, so the name alone decides.
    let key = |i: &Item| if i.kind == ItemKind::Artist { (i.kind, normalized(&i.title), String::new()) } else { key(i) };
    scored.into_iter().map(|s| s.1).filter(|i| seen.insert(key(i))).collect()
}

impl Engine {
    pub(crate) fn home(&self, separate: bool) -> Result<Vec<Section>> {
        let live: Vec<_> = self.registry.enabled()?.into_iter().filter(|(c, _)| c.home).map(|(_, l)| l).collect();
        let sections = |l: &Arc<Live>| l.source.home().map(|v| v.into_iter().map(|s| ns::section(s, &l.id)).collect::<Vec<_>>());
        if let [only] = &live[..] {
            return sections(only).map_err(say);
        }
        let got = fan(live, PATIENCE, move |l| sections(&l).unwrap_or_default());
        Ok(merge_home(got.into_iter().flatten().collect(), separate))
    }

    pub(crate) fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>> {
        let mut live: Vec<_> = self.registry.enabled()?.into_iter().filter(|(c, _)| c.search).map(|(_, l)| l).collect();
        live.sort_by_key(|l| l.source.is_catalog());
        let q = query.to_string();
        let hits = move |l: &Arc<Live>| l.source.search(&q, kind, page).map(|v| v.into_iter().map(|i| ns::item(i, &l.id)).collect::<Vec<_>>());
        if let [only] = &live[..] {
            return hits(only).map_err(say);
        }
        let got = fan(live, PATIENCE, move |l| (!l.source.is_catalog(), hits(&l).unwrap_or_default()));
        Ok(rank(query, got.into_iter().flatten().collect()))
    }

    pub(crate) fn songs(&self, query: &str) -> Result<Vec<Track>> {
        Ok(self.search(query, ItemKind::Song, 0)?.into_iter().map(ns::track_of).collect())
    }

    /// As you type: YouTube Music's completions, and quick hits from your own servers. Other catalogs are left out: a
    /// request for every letter is too much for them.
    pub(crate) fn suggest(&self, query: &str) -> Result<Value> {
        let live: Vec<_> = self.registry.enabled()?.into_iter().filter(|(c, l)| c.search && (l.youtube.is_some() || !l.source.is_catalog())).map(|(_, l)| l).collect();
        let q = query.to_string();
        let got = fan(live, PATIENCE, move |l| {
            if let Some(yt) = &l.youtube {
                let mut top = yt.search(&q, ItemKind::Top, 0).unwrap_or_default().into_iter();
                let Ok(s) = yt.suggestions(&q) else { return (true, vec![], vec![]) };
                let mut items: Vec<Item> = top.next().into_iter().chain(s.items).chain(top).collect();
                let mut seen = HashSet::new();
                items.retain(|i| seen.insert(i.id.clone()));
                return (true, s.queries, items.into_iter().map(|i| ns::item(i, &l.id)).collect());
            }
            let find = |kind, n| l.source.search(&q, kind, 0).unwrap_or_default().into_iter().take(n).map(|i| ns::item(i, &l.id)).collect::<Vec<_>>();
            (false, vec![], [find(ItemKind::Album, 3), find(ItemKind::Artist, 2)].concat())
        });
        let (mut queries, mut youtube, mut own) = (vec![], vec![], vec![]);
        for (is_yt, q, items) in got.into_iter().flatten() {
            queries.extend(q);
            if is_yt { &mut youtube } else { &mut own }.extend(items);
        }
        Ok(json!({ "queries": queries, "items": interleave(vec![youtube, own]) }))
    }

    /// A source that is off or can't be reached still lists what it had last time, marked with the reason.
    pub(crate) fn library(self: &Arc<Self>, kind: &str) -> Result<Vec<Item>> {
        let (me, plural) = (self.clone(), kind.to_string());
        let configs = self.registry.configs()?;
        let rows = fan(configs, Duration::from_secs(60), move |c| me.library_row(&c, &plural));
        let rows: Vec<(Vec<Item>, Option<String>)> = rows.into_iter().flatten().collect();
        let playlists = kind_of(kind)? == ItemKind::Playlist;
        let mut own = if playlists { self.own.list()? } else { vec![] };
        let combined = crate::settings::combine_likes(&self.store.prefs());
        if playlists && (combined || !self.own.likes()?.0.is_empty()) {
            own.insert(0, liked_item(combined));
        }
        if own.is_empty() && rows.iter().all(|r| r.0.is_empty()) {
            if let Some(why) = rows.iter().find_map(|r| r.1.clone()) {
                return Err(why);
            }
        }
        let have: HashSet<_> = rows.iter().flat_map(|r| &r.0).filter(|i| !i.unavailable).map(key).collect();
        let theirs = dedupe(rows.into_iter().flat_map(|r| r.0).filter(|i| !i.unavailable || !have.contains(&key(i))).collect());
        // Not deduplicated: a copy of a service's playlist is called the same.
        let mut theirs = theirs;
        if playlists && combined {
            // The accounts' own lists are part of the one.
            let lists: HashSet<String> = self.registry.enabled()?.iter().filter_map(|(_, l)| Some(ns::item(Item { id: l.source.favorites()?.liked_id().into(), kind: ItemKind::Playlist, ..Default::default() }, &l.id).id)).collect();
            theirs.retain(|i| !lists.contains(&i.id));
        }
        Ok(own.into_iter().chain(theirs).collect())
    }

    fn library_row(&self, c: &SourceConfig, kind: &str) -> (Vec<Item>, Option<String>) {
        let file = self.store.dir.join("library").join(format!("{}-{kind}.json", c.id));
        let last_time = |reason: String| {
            let mut items: Vec<Item> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            items.iter_mut().for_each(|i| (i.unavailable, i.reason) = (true, Some(reason.clone())));
            items
        };
        if !c.enabled {
            return (last_time(format!("{} is turned off", c.name)), None);
        }
        let found = self.registry.live(c).and_then(|l| match l.source.library() {
            Some(library) => Ok(Some(library.saved(kind_of(kind)?).map_err(say)?.into_iter().map(|i| ns::item(i, &l.id)).collect::<Vec<_>>())),
            None => Ok(None),
        });
        match found {
            Ok(None) => (vec![], None),
            Ok(Some(items)) => {
                if let Err(e) = serde_json::to_vec(&items).map_err(say).and_then(|b| replace(&file, &b)) {
                    eprintln!("library: {e}");
                }
                (items, None)
            }
            Err(e) => (last_time(format!("Can't reach {}", c.name)), Some(e)),
        }
    }

    /// Saves a source's library just before it is turned off, for [`Engine::library`] to list.
    pub(crate) fn snapshot(self: &Arc<Self>, id: &str) -> Result<()> {
        let c = self.registry.config(id)?;
        if c.enabled {
            let me = self.clone();
            fan(vec!["playlists", "albums", "artists"], Duration::from_secs(15), move |kind| drop(me.library_row(&c, kind)));
        }
        Ok(())
    }
}
