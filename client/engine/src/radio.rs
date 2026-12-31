//! Radio for any song, album, artist or playlist: the source's own, else a mix of a few of its songs' radios, else (for
//! a song) the radio of the same song on another source.

use crate::matching::same_edit;
use crate::mix::interleave;
use crate::namespace as ns;
use crate::registry::Live;
use crate::{fan, say, within, Engine, Result};
use serafin_sources::{Item, ItemKind, Track};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

const SEEDS: usize = 5;
const PATIENCE: Duration = Duration::from_secs(30);
/// Shorter, so that one slow song drops out of a mix instead of holding up all of it.
const SEED_PATIENCE: Duration = Duration::from_secs(15);

pub struct Seed {
    pub kind: ItemKind,
    pub id: String,
    pub title: String,
    pub artist: String,
}

fn late<T>(r: Option<Result<T>>) -> Result<T> {
    r.unwrap_or_else(|| Err("The radio took too long".into()))
}

pub fn of(live: &Arc<Live>, others: &[Arc<Live>], seed: Seed) -> Result<Vec<Track>> {
    let (l, kind, id) = (live.clone(), seed.kind, seed.id.clone());
    let own = late(within(PATIENCE, move || match l.source.radio() {
        Some(r) => Ok(r.seeded(kind, &id).map_err(say)?.unwrap_or_default().into_iter().filter(|t| kind != ItemKind::Song || t.id != id).map(|t| ns::track(t, &l.id)).collect()),
        None => Ok(vec![]),
    }));
    let failure = match own {
        Ok(tracks) if !tracks.is_empty() => return Ok(tracks),
        Ok(_) => None,
        Err(e) => Some(e),
    };
    let (l, all) = (live.clone(), others.to_vec());
    let made = if seed.kind == ItemKind::Song { borrow(others, &seed.title, &seed.artist) } else { late(within(PATIENCE, move || mix(&l, &all, seed.kind, &seed.id))) };
    match (made, failure) {
        (Ok(tracks), Some(e)) if tracks.is_empty() => Err(e),
        (Err(_), Some(e)) => Err(e),
        (made, _) => made,
    }
}

fn mix(live: &Arc<Live>, others: &[Arc<Live>], kind: ItemKind, id: &str) -> Result<Vec<Track>> {
    let (l, others) = (live.clone(), others.to_vec());
    Ok(blend(seeds(live, kind, id)?, move |t: Track| {
        let artist = t.artists.into_iter().next().unwrap_or_default();
        of(&l, &others, Seed { kind: ItemKind::Song, id: t.id, title: t.title, artist }).unwrap_or_default()
    }))
}

/// Radios of a few of `seeds`, a song from each in turn.
fn blend(mut seeds: Vec<Track>, radio: impl Fn(Track) -> Vec<Track> + Send + Sync + 'static) -> Vec<Track> {
    for i in 0..seeds.len().min(SEEDS) {
        let j = i + getrandom::u64().unwrap_or(0) as usize % (seeds.len() - i);
        seeds.swap(i, j);
    }
    seeds.truncate(SEEDS);
    let radios = fan(seeds, SEED_PATIENCE, radio);
    let mut tracks = interleave(radios.into_iter().flatten().collect());
    let mut seen = HashSet::new();
    tracks.retain(|t| seen.insert(t.id.clone()));
    tracks.truncate(50);
    tracks
}

/// The songs on the page, with the source's own ids. An artist without top songs offers the first album's.
fn seeds(live: &Live, kind: ItemKind, id: &str) -> Result<Vec<Track>> {
    let page = live.source.page(kind, id).map_err(say)?;
    if !page.tracks.is_empty() {
        return Ok(page.tracks);
    }
    let items: Vec<Item> = page.sections.into_iter().flat_map(|s| s.items).collect();
    let album = items.iter().find(|i| i.kind == ItemKind::Album).map(|i| i.id.clone());
    let songs: Vec<Track> = items.into_iter().filter(|i| i.kind == ItemKind::Song).map(ns::track_of).collect();
    match album.filter(|_| songs.is_empty()) {
        Some(album) => Ok(live.source.page(ItemKind::Album, &album).map_err(say)?.tracks),
        None => Ok(songs),
    }
}

fn borrow(others: &[Arc<Live>], title: &str, artist: &str) -> Result<Vec<Track>> {
    if title.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut failure = None;
    for other in others {
        let (o, title, artist) = (other.clone(), title.to_string(), artist.to_string());
        let found = late(within(PATIENCE, move || {
            let hits = o.source.search(format!("{title} {artist}").trim(), ItemKind::Song, 0).map_err(say)?;
            let Some(copy) = same_edit(hits.into_iter().map(ns::track_of).collect(), &title, &artist, None) else { return Ok(vec![]) };
            let radio = o.source.radio().map(|r| r.seeded(ItemKind::Song, &copy.id)).transpose().map_err(say)?.flatten().unwrap_or_default();
            Ok::<_, String>(radio.into_iter().map(|t| ns::track(t, &o.id)).collect())
        }));
        match found {
            Ok(tracks) if !tracks.is_empty() => return Ok(tracks),
            Ok(_) => {}
            Err(e) => failure = failure.or(Some(e)),
        }
    }
    failure.map_or(Ok(vec![]), Err)
}

impl Engine {
    /// The radio of a playlist whose songs come from anywhere.
    pub(crate) fn blend(self: &Arc<Self>, tracks: Vec<Track>) -> Vec<Track> {
        let me = self.clone();
        blend(tracks, move |t| {
            let artist = t.artists.into_iter().next().unwrap_or_default();
            let of = |(source, id): (String, String)| me.radio(&source, Seed { kind: ItemKind::Song, id, title: t.title, artist });
            me.split(&t.id).and_then(of).unwrap_or_default()
        })
    }

    /// `source` may be off (an imported Spotify list, say): its songs still get a radio, without that service being asked.
    pub(crate) fn radio(&self, source: &str, seed: Seed) -> Result<Vec<Track>> {
        let mut others: Vec<Arc<Live>> = self.registry.enabled()?.into_iter().map(|(_, l)| l).filter(|l| l.id != source && l.source.radio().is_some()).collect();
        others.sort_by_key(|l| l.youtube.is_none());
        if seed.kind == ItemKind::Song && !self.registry.config(source)?.enabled {
            return borrow(&others, &seed.title, &seed.artist);
        }
        of(&self.registry.get(source)?, &others, seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serafin_sources::*;

    type Own = fn(ItemKind, &str) -> Option<Vec<Track>>;
    struct Fake(Own);

    fn track(id: &str) -> Track {
        Track { id: id.into(), title: id.into(), artists: vec!["Band".into()], ..Default::default() }
    }

    impl Source for Fake {
        fn test(&self) -> serafin_sources::Result<Account> {
            Ok(Account::default())
        }
        fn search(&self, _: &str, _: ItemKind, _: usize) -> serafin_sources::Result<Vec<Item>> {
            Ok(vec![Item { id: "copy".into(), title: "Tune".into(), subtitle: Some("Band".into()), ..Default::default() }])
        }
        fn page(&self, _: ItemKind, _: &str) -> serafin_sources::Result<Page> {
            Ok(Page { tracks: vec![track("s1"), track("s2")], ..Default::default() })
        }
        fn stream(&self, _: &str) -> serafin_sources::Result<Playback> {
            Err(Error::Unsupported)
        }
        fn radio(&self) -> Option<&dyn serafin_sources::Radio> {
            Some(self)
        }
    }
    impl serafin_sources::Radio for Fake {
        fn seeded(&self, kind: ItemKind, id: &str) -> serafin_sources::Result<Option<Vec<Track>>> {
            Ok((self.0)(kind, id))
        }
    }

    fn ids(live: Arc<Live>, others: &[Arc<Live>], kind: ItemKind, title: &str) -> Vec<String> {
        let seed = Seed { kind, id: "seed".into(), title: title.into(), artist: "Band".into() };
        of(&live, others, seed).unwrap().into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn its_own_radio_leaves_out_the_song_it_started_from() {
        let a = Live::fake("a", Fake(|_, _| Some(vec![track("seed"), track("next")])));
        assert_eq!(ids(a, &[], ItemKind::Song, ""), ["a:next"]);
    }

    #[test]
    fn an_album_without_a_radio_mixes_its_songs() {
        let a = Live::fake("a", Fake(|kind, id| (kind == ItemKind::Song).then(|| vec![track(&format!("{id}-r")), track("shared")])));
        let mut got = ids(a, &[], ItemKind::Album, "");
        got.sort();
        assert_eq!(got, ["a:s1-r", "a:s2-r", "a:shared"]);
    }

    #[test]
    fn without_one_it_borrows_the_same_songs_from_another_source() {
        let a = Live::fake("a", Fake(|_, _| None));
        let b = Live::fake("b", Fake(|_, id| Some(vec![track(&format!("after-{id}"))])));
        assert_eq!(ids(a, &[b], ItemKind::Song, "Tune"), ["b:after-copy"]);
    }
}
