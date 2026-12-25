//! A pasted YouTube, Spotify or Apple Music link, turned into the thing it points at.

use crate::Result;
use serafin_sources::ItemKind;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Service {
    YouTube,
    Spotify,
    Apple,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub service: Service,
    pub kind: ItemKind,
    pub id: String,
    pub country: String,
}

/// What a public page says the link is.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub artists: String,
    pub seconds: Option<u32>,
}

pub fn parse(_text: &str) -> Option<Link> {
    todo!()
}

/// Needs no account. Spotify and Apple only.
pub fn look_up(_link: &Link, _http: &ureq::Agent) -> Result<Named> {
    todo!()
}
