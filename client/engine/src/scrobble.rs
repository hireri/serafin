//! Last.fm and ListenBrainz.

mod lastfm;
mod listenbrainz;

pub use lastfm::LastFm;
pub use listenbrainz::ListenBrainz;

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Play {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    /// Seconds.
    pub duration: Option<u32>,
    /// When it started, epoch seconds; now when missing.
    pub timestamp: Option<u64>,
    pub love: Option<bool>,
}
