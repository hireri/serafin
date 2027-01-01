//! What a music service is to the rest of the app. Nothing outside a source's own module may ask which service it is:
//! ask what it can do. Every call blocks, so run them on a worker thread.
//!
//! An optional ability is a trait the source hands out (`playlists()`, `favorites()`, ...), so what a source claims and
//! what it does can't drift apart. Sources speak their own raw ids; [`Id`] namespaces them outside.

pub mod bandcamp;
pub mod jellyfin;
pub mod navidrome;
pub mod soundcloud;
pub mod spotify;
pub mod youtube;

/// `lock()` that carries on after a thread crashed while holding it, so one crash doesn't become one on every later call.
pub trait Held<T> {
    fn held(&self) -> std::sync::MutexGuard<'_, T>;
}

impl<T> Held<T> for std::sync::Mutex<T> {
    fn held(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
mod types;

pub use types::*;

/// A page in the host's own browser: `(url, script, repeat every ms, timeout ms)`. The script runs after the page loads and
/// hands its result to `W.done(string)`; `None` when none came.
pub type Web = dyn Fn(&str, &str, u64, u64) -> Option<String> + Send + Sync;

pub trait Source: Send + Sync {
    /// Connectivity and credentials check; may sign in again.
    fn test(&self) -> Result<Account>;

    /// Whether the server answers. Asked often, so it must not sign in or change anything.
    fn ping(&self) -> bool {
        self.test().is_ok()
    }

    /// A public catalogue to search, as opposed to the user's own collection on a server.
    fn is_catalog(&self) -> bool {
        false
    }

    /// Page `page` (0 based) of results; empty when there is nothing further.
    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>>;

    /// An album, artist or playlist page.
    fn page(&self, kind: ItemKind, id: &str) -> Result<Page>;

    fn stream(&self, id: &str) -> Result<Playback>;

    fn home(&self) -> Result<Vec<Section>> {
        Ok(vec![])
    }

    /// `None` when there is nothing of the user's to list, such as a catalog they haven't signed in to.
    fn library(&self) -> Option<&dyn Library> {
        None
    }
    fn favorites(&self) -> Option<&dyn Favorites> {
        None
    }
    fn playlists(&self) -> Option<&dyn Playlists> {
        None
    }
    fn radio(&self) -> Option<&dyn Radio> {
        None
    }
    fn lyrics(&self) -> Option<&dyn Lyrics> {
        None
    }
    fn reporter(&self) -> Option<&dyn Reporter> {
        None
    }
    fn images(&self) -> Option<&dyn Images> {
        None
    }

    /// Every release on the artist's page, newest first, without fetching each album's tracklist. Sources whose
    /// releases include standalone tracks (e.g. SoundCloud, Bandcamp) or can skip non-release shelves override this.
    fn releases(&self, artist: &str) -> Result<Vec<Page>> {
        Ok(releases_from_sections(self.page(ItemKind::Artist, artist)?.sections))
    }

    /// Every release on the artist's page with its tracks, newest first. "Appears on" and "Featured on" shelves are
    /// someone else's releases, so they are left out.
    fn discography(&self, artist: &str) -> Result<Vec<Page>> {
        let releases = self.releases(artist)?;
        let (mut ready, to_fetch): (Vec<Page>, Vec<String>) = {
            let mut ready = vec![];
            let mut ids = vec![];
            for p in releases {
                if !p.tracks.is_empty() {
                    ready.push(p);
                } else {
                    ids.push(p.item.id);
                }
            }
            (ready, ids)
        };
        if !to_fetch.is_empty() {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let workers = to_fetch.len().min(4);
            let mut fetched = vec![];
            let mut first_err = None;
            std::thread::scope(|s| {
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        s.spawn(|| {
                            let (mut pages, mut err) = (vec![], None);
                            loop {
                                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                let Some(id) = to_fetch.get(i) else { break };
                                match self.page(ItemKind::Album, id) {
                                    Ok(p) => pages.push((i, p)),
                                    Err(e) => err = err.or(Some(e)),
                                }
                            }
                            (pages, err)
                        })
                    })
                    .collect();
                for h in handles {
                    if let Ok((pages, err)) = h.join() {
                        fetched.extend(pages);
                        first_err = first_err.take().or(err);
                    }
                }
            });
            if fetched.is_empty() && ready.is_empty() {
                if let Some(e) = first_err {
                    return Err(e);
                }
            }
            fetched.sort_by_key(|(i, _)| *i);
            ready.extend(fetched.into_iter().map(|(_, p)| p));
        }
        let year = |p: &Page| p.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()?.parse::<u16>().ok());
        ready.sort_by_key(|p| std::cmp::Reverse(year(p)));
        Ok(ready)
    }
}

/// Extracts an artist's own album/single/EP releases from their page sections, newest first.
/// Typed shelves ("Albums", "Singles & EPs", "Compilations") are scanned before generic ones ("Popular releases")
/// so deduplication preserves each release's kind.
pub(crate) fn releases_from_sections(sections: Vec<Section>) -> Vec<Page> {
    let mut own: Vec<Section> = sections
        .into_iter()
        .filter(|s| !["appears", "featured"].iter().any(|w| s.title.to_lowercase().contains(w)))
        .collect();
    own.sort_by_key(|s| s.title.to_lowercase().contains("popular"));
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for s in own {
        let lower = s.title.to_lowercase();
        let hint = if lower.contains("single") || lower.contains(" ep") || lower.ends_with("ep") || lower.contains("eps") {
            Some("Single")
        } else if lower.contains("compilation") {
            Some("Compilation")
        } else if lower.contains("album") {
            Some("Album")
        } else {
            None
        };
        for mut item in s.items {
            if item.kind == ItemKind::Album && seen.insert(item.id.clone()) {
                if item.release_kind.is_none() {
                    item.release_kind = hint.map(str::to_string);
                }
                out.push(Page { item, ..Default::default() });
            }
        }
    }
    let year = |p: &Page| p.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()?.parse::<u16>().ok());
    out.sort_by_key(|p| std::cmp::Reverse(year(p)));
    out
}

pub trait Library {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>>;
}

pub trait Images {
    /// `mime` is image/jpeg, image/png or image/webp. [`Error::Unsupported`] for a kind the service can't change.
    fn set_image(&self, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()>;
}

pub trait Favorites {
    /// The playlist that lists the liked songs.
    fn liked_id(&self) -> &str;

    /// Like a song, save an album, follow an artist. [`Error::Unsupported`] for a kind the service has no such thing for.
    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()>;
}

pub trait Playlists {
    /// Returns the new playlist's id. An empty `description` is none.
    fn create(&self, title: &str, description: &str, tracks: &[String]) -> Result<String>;
    fn rename(&self, id: &str, title: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
    /// `top` puts the songs at the start instead of the end.
    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()>;
    /// Removes every occurrence of the given songs.
    fn remove(&self, id: &str, tracks: &[String]) -> Result<()>;
    /// Empty clears it.
    fn describe(&self, _id: &str, _text: &str) -> Result<()> {
        Err(Error::Unsupported)
    }
    /// Carries out `moves` one after the other.
    // ponytail: songs are named by id, so of a song listed twice the first copy moves; name rows if that matters.
    fn reorder(&self, id: &str, moves: &[Move]) -> Result<()>;
}

/// A song, and the one it goes in front of (`None`: the end of the list).
pub type Move = (String, Option<String>);

/// Applies `m` to `list`; gives back where the song was and where it is now, unless nothing changed.
pub fn shift<T>(list: &mut Vec<T>, m: &Move, is: impl Fn(&T, &str) -> bool) -> Option<(usize, usize)> {
    let from = list.iter().position(|t| is(t, &m.0))?;
    let to = match &m.1 {
        Some(b) => list.iter().position(|t| is(t, b))?,
        None => list.len(),
    };
    // Counted without the song itself.
    let to = if to > from { to - 1 } else { to };
    if from == to {
        return None;
    }
    let t = list.remove(from);
    list.insert(to, t);
    Some((from, to))
}

#[cfg(test)]
mod shift_tests {
    #[test]
    fn a_song_goes_in_front_of_another_or_last() {
        let mut v = vec!["a", "b", "c", "d"];
        let mut go = |s: &str, b: Option<&str>| (super::shift(&mut v, &(s.into(), b.map(Into::into)), |t, id| *t == id), v.concat());
        assert_eq!(go("a", Some("d")), (Some((0, 2)), "bcad".into()));
        assert_eq!(go("d", Some("b")), (Some((3, 0)), "dbca".into()));
        assert_eq!(go("d", None), (Some((0, 3)), "bcad".into()));
        assert_eq!(go("b", Some("c")), (None, "bcad".into()));
        assert_eq!(go("x", None), (None, "bcad".into()));
    }
}

pub trait Radio {
    /// The service's own radio for a seed; `None` when it has none for this one and the app should make one up.
    fn seeded(&self, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>>;
    /// Random songs from the whole collection (Endless filler, library shuffle); empty if the service can't.
    fn random(&self) -> Result<Vec<Track>> {
        Ok(vec![])
    }
}

pub trait Lyrics {
    /// LRC text, timestamped when the service has synced lines. `cover` is the song's thumbnail, which some services
    /// need to find its lyrics.
    fn lyrics(&self, id: &str, cover: Option<&str>) -> Option<String>;
}

pub trait Reporter {
    /// Tells the service about playback. Best effort.
    fn report(&self, id: &str, event: Play) -> Result<()>;
}
