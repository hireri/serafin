//! Public lyrics providers, and tidying what they return. The text is LRC or plain; the app parses it.

mod betterlyrics;
mod kugou;
mod lrclib;
mod lrcred;
mod lyricsplus;
mod netease;
mod paxsenix;
mod unison;
mod romaji;
mod text;

pub use romaji::romanize;
pub use text::{clean_title, drop_credits, is_chinese, is_japanese};

/// In the order they are asked unless the user changes it.
pub const DEFAULT_ORDER: [&str; 10] = ["Spotify", "BetterLyrics", "Unison", "LrcRed", "LrcLib", "NetEase", "KuGou", "Paxsenix", "LyricsPlus", "YouTube"];

pub struct Query<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub duration_sec: Option<u32>,
    pub album: Option<&'a str>,
    /// The song's YouTube video.
    pub video: Option<&'a str>,
}

/// The setting that turns a provider off; YouTube has none.
pub fn setting(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "Spotify" => "enableSpotifyLyrics",
        "NetEase" => "enableNetEase",
        "BetterLyrics" => "enableBetterLyrics",
        "Unison" => "enableUnison",
        "Paxsenix" => "enablePaxsenix",
        "LrcLib" => "enableLrclib",
        "KuGou" => "enableKugou",
        "LyricsPlus" => "enableLyricsPlus",
        "LrcRed" => "enableLrcRed",
        _ => return None,
    })
}

/// The saved order, completed with the providers it doesn't mention.
pub fn order(saved: &str) -> Vec<&'static str> {
    let saved: Vec<&str> = saved.split(',').filter_map(|s| DEFAULT_ORDER.into_iter().find(|d| *d == s.trim())).collect();
    if saved.is_empty() {
        return DEFAULT_ORDER.to_vec();
    }
    // Spotify was asked first before it had a row, so an order saved back then keeps it there.
    let missing = |spotify: bool| DEFAULT_ORDER.into_iter().filter(|d| !saved.contains(d) && (*d == "Spotify") == spotify).collect::<Vec<_>>();
    [missing(true), saved.clone(), missing(false)].concat()
}

/// `None` when the provider has nothing, fails, or isn't a public one (Spotify's and YouTube's come from the source).
pub fn fetch(provider: &str, q: &Query, http: &ureq::Agent) -> Option<String> {
    match provider {
        "BetterLyrics" => betterlyrics::fetch(q, http),
        "Unison" => unison::fetch(q, http),
        "Paxsenix" => paxsenix::fetch(q, http),
        "LrcLib" => lrclib::fetch(q, http),
        "NetEase" => netease::fetch(q, http),
        "KuGou" => kugou::fetch(q, http),
        "LyricsPlus" => lyricsplus::fetch(q, http),
        "LrcRed" => lrcred::fetch(q, http),
        _ => None,
    }
}
