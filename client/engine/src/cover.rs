//! Public cover art, so that Discord never sees a server's own cover URL, which can carry credentials.

/// MusicBrainz and the Cover Art Archive first, then the iTunes catalogue.
pub struct Covers {
    http: ureq::Agent,
}

impl Covers {
    pub fn new(http: ureq::Agent) -> Self {
        Self { http }
    }
    pub fn find(&self, _artist: &str, _album: &str, _title: &str) -> Option<String> {
        let _ = &self.http;
        todo!()
    }
}
