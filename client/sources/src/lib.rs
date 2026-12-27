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

    /// Every release on the artist's page with its tracks, newest first. "Appears on" and "Featured on" shelves are
    /// someone else's releases, so they are left out.
    fn discography(&self, artist: &str) -> Result<Vec<Page>> {
        let mut seen = std::collections::HashSet::new();
        let ids: Vec<String> = self
            .page(ItemKind::Artist, artist)?
            .sections
            .into_iter()
            .filter(|s| !["appears", "featured"].iter().any(|w| s.title.to_lowercase().contains(w)))
            .flat_map(|s| s.items)
            .filter(|i| i.kind == ItemKind::Album && seen.insert(i.id.clone()))
            .map(|i| i.id)
            .collect();
        let mut out: Vec<Page> = vec![];
        // Four at a time, so a long discography doesn't flood the server.
        for chunk in ids.chunks(4) {
            std::thread::scope(|s| {
                let jobs: Vec<_> = chunk.iter().map(|id| s.spawn(move || self.page(ItemKind::Album, id))).collect();
                out.extend(jobs.into_iter().filter_map(|j| j.join().ok()?.ok()));
            });
        }
        let year = |p: &Page| p.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()?.parse::<u16>().ok());
        out.sort_by_key(|p| std::cmp::Reverse(year(p)));
        Ok(out)
    }
}

pub trait Library {
    fn saved(&self, kind: ItemKind) -> Result<Vec<Item>>;
}

pub trait Images {
    /// `mime` is image/jpeg, image/png or image/webp. [`Error::Unsupported`] for a kind the service can't change.
    fn set_image(&self, kind: ItemKind, id: &str, bytes: &[u8], mime: &str) -> Result<()>;
}

pub trait Favorites {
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
