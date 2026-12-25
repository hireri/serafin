//! Everything between the app and the music services: which sources are set up, their logins and settings, and the
//! views that merge them. Every call blocks, so run them on a worker thread.

pub mod cover;
pub mod hls;
pub mod links;
pub mod lyrics;
pub mod scrobble;
pub mod store;
pub mod syncplay;

/// The error is shown to the user, so it must never carry a URL or a secret.
pub type Result<T> = std::result::Result<T, String>;

/// A sentence for the user out of any error.
pub fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Percent-encodes a query value.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
