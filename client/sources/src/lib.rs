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
mod types;

pub use types::*;

pub trait Source: Send + Sync {
    /// Cheap connectivity and credentials check; `Ok` describes the server.
    fn test(&self) -> Result<String>;

    /// Page `page` (0 based) of results; empty when there is nothing further.
    fn search(&self, query: &str, kind: ItemKind, page: usize) -> Result<Vec<Item>>;

    /// An album, artist or playlist page.
    fn page(&self, kind: ItemKind, id: &str) -> Result<Page>;

    fn stream(&self, id: &str) -> Result<Playback>;

    fn home(&self) -> Result<Vec<Section>> {
        Ok(vec![])
    }

    fn library(&self, _kind: ItemKind) -> Result<Vec<Item>> {
        Ok(vec![])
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

pub trait Favorites {
    /// Like a song, save an album, follow an artist. [`Error::Unsupported`] for a kind the service has no such thing for.
    fn set(&self, kind: ItemKind, id: &str, on: bool) -> Result<()>;
}

pub trait Playlists {
    /// Returns the new playlist's id.
    fn create(&self, title: &str, tracks: &[String]) -> Result<String>;
    fn rename(&self, id: &str, title: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
    /// `top` puts the songs at the start instead of the end.
    fn add(&self, id: &str, tracks: &[String], top: bool) -> Result<()>;
    /// Removes every occurrence of the given songs.
    fn remove(&self, id: &str, tracks: &[String]) -> Result<()>;
    /// `mime` is image/jpeg, image/png or image/webp.
    fn set_image(&self, _id: &str, _bytes: &[u8], _mime: &str) -> Result<()> {
        Err(Error::Unsupported)
    }
}

pub trait Radio {
    /// The service's own radio for a seed; `None` when it has none for this one and the app should make one up.
    fn radio(&self, kind: ItemKind, id: &str) -> Result<Option<Vec<Track>>>;
    /// Random songs from the whole collection (Endless filler, library shuffle); empty if the service can't.
    fn random(&self) -> Result<Vec<Track>> {
        Ok(vec![])
    }
}

pub trait Lyrics {
    /// LRC text, timestamped when the service has synced lines.
    fn lyrics(&self, id: &str) -> Option<String>;
}

pub trait Reporter {
    /// Tells the service about playback. Best effort.
    fn report(&self, id: &str, event: Play) -> Result<()>;
}
