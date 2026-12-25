//! Serves an HLS stream as one file that takes Range requests, because the player reads a single URL. The init segment
//! and the media segments joined together are a valid fragmented MP4.

use std::io::Write;
use std::path::PathBuf;

pub struct Hls {
    dir: PathBuf,
}

impl Hls {
    /// `dir` is emptied: its files are left over from an earlier run.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Registers a media playlist and returns its key. Nothing is fetched until it is first served.
    pub fn add(&self, _playlist: &str, _http: ureq::Agent) -> String {
        let _ = &self.dir;
        todo!()
    }

    /// Writes a whole HTTP/1.1 response, status line included, for a GET with this `Range` header.
    pub fn serve(&self, _key: &str, _range: Option<&str>, _out: &mut dyn Write) -> std::io::Result<()> {
        todo!()
    }
}
