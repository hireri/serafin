//! Field names match the daemon's JSON and the app's saved data, so either side can read the other's while both exist.

use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Error>;

/// Messages are shown to the user, and must never carry a URL: stream and image URLs hold credentials.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    Unsupported,
    Auth,
    Unreachable,
    BadUrl,
    Server(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::Unsupported => "Not supported by this source",
            Error::Auth => "Sign-in failed: check your login, or sign in again",
            Error::Unreachable => "Can't reach the server",
            Error::BadUrl => "Invalid server URL",
            Error::Server(m) => m,
        })
    }
}

impl std::error::Error for Error {}

/// What a successful [`crate::Source::test`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    /// Server version or who is signed in, to show the user.
    pub detail: String,
    pub avatar: Option<String>,
    /// `None` where the service has no paid tier that matters.
    pub premium: Option<bool>,
}

impl Account {
    pub fn new(detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), ..Default::default() }
    }
}

/// One configured account or server.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub username: Option<String>,
    /// Password or token.
    pub secret: Option<String>,
}

/// A song, album, ... across all sources. Written `source:raw`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Id {
    pub source: String,
    pub raw: String,
}

impl Id {
    /// Ids saved before every source had a prefix are YouTube Music's and are bare. `known` says whether a prefix
    /// names a source. Raw ids may contain ':', so only the first one splits.
    pub fn parse(full: &str, known: impl Fn(&str) -> bool) -> Id {
        match full.split_once(':') {
            Some((s, raw)) if known(s) => Id { source: s.into(), raw: raw.into() },
            _ => Id { source: "yt".into(), raw: full.into() },
        }
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.source, self.raw)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    #[default]
    Song,
    Album,
    Artist,
    Playlist,
    Video,
    /// Searches only: found podcasts are playlists of their episodes.
    Podcast,
    /// Searches only: the best few results of any kind.
    Top,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_sec: Option<u32>,
    pub thumbnail: Option<String>,
    pub source: String,
    pub artist_id: Option<String>,
    /// One per artist, in the same order ("" for one without a page).
    pub artist_ids: Vec<String>,
    pub album_id: Option<String>,
    pub explicit: bool,
    pub video: bool,
    pub disc: Option<u32>,
    pub track_no: Option<u32>,
    pub liked: bool,
    /// Its match on YouTube Music is already known, so the app needn't look it up.
    pub matched: bool,
}

/// One card or row of any kind.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    #[serde(rename = "type")]
    pub kind: ItemKind,
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail: Option<String>,
    pub banner: Option<String>,
    pub duration_sec: Option<u32>,
    pub artist_id: Option<String>,
    /// One per artist, in the same order ("" for one without a page).
    pub artist_ids: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub explicit: bool,
    pub video: bool,
    /// A podcast show or one of its episodes, which otherwise pass for a playlist or a song.
    pub podcast: bool,
    /// Playlist pages only: who made it, and their picture.
    pub author: Option<String>,
    pub author_avatar: Option<String>,
    /// Playlists only: owned by the user, so it can be deleted.
    pub editable: bool,
    pub mine: bool,
    pub savable: bool,
    /// Favorite state where the server reports it; `None` for catalog sources.
    pub saved: Option<bool>,
    pub source: Option<String>,
    /// Library items of a source that is off or can't be reached are still listed, from the last time; `reason` says why.
    pub unavailable: bool,
    pub reason: Option<String>,
    /// Albums/releases only: "Album", "Single", "EP", or "Compilation" when known from the source.
    pub release_kind: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Section {
    pub title: String,
    pub items: Vec<Item>,
    /// continue | recent | mixes | discover | played
    pub shelf: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    pub item: Item,
    pub description: Option<String>,
    pub tracks: Vec<Track>,
    pub sections: Vec<Section>,
    pub channel_id: Option<String>,
    pub subscribed: bool,
    pub monthly_listeners: Option<String>,
}

/// How a song is to be played. The player matches on this, never on the service's name.
#[derive(Clone, Debug)]
pub enum Playback {
    Http(HttpStream),
    Hls(HttpStream),
    /// Encrypted Spotify audio, fetched and decrypted by librespot.
    Spotify { track: String },
}

#[derive(Clone, Debug, Default)]
pub struct HttpStream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub mime: String,
    /// `None` when the URL doesn't expire.
    pub expires_in_secs: Option<u32>,
    /// Set when the server only serves bounded ranges of at most this many bytes (YouTube).
    pub range_chunk: Option<u64>,
    pub duration_sec: Option<u32>,
    pub bitrate: Option<u32>,
    pub loudness_lufs: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub enum Play {
    Start { pos: f64 },
    /// Periodic, and on pause or resume.
    Progress { pos: f64, paused: bool },
    Stop { pos: f64 },
    /// The play counts; `at` is when it began, in epoch milliseconds. It may still be playing, at `pos` of `len` seconds.
    Finish { at: u64, pos: f64, len: f64 },
}
