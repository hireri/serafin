//! YouTube, Spotify and Apple Music links, pasted into search or tapped on the phone. The daemon works out what they point at.

use std::sync::{Arc, Mutex};

use eframe::egui::Context;

use crate::app::App;
use crate::data::{Item, Remote, State};

/// A link waiting for the next frame, and whether to play it if it is a song (tapped links do, pasted ones only open).
static PENDING: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// A link a phone handed the app: a party invite, a pairing code, Discord's sign-in or a song.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn open_uri(uri: String) {
    if uri.starts_with("serafin://join") || uri.contains("/join#") || uri.contains("/join/") {
        crate::party::set_pending_invite(&uri);
    } else if uri.starts_with("serafin://discord") {
        crate::discord_phone::set_link(uri);
    } else if is_music_link(&uri) {
        set_pending(&uri, true);
    } else {
        crate::sync::set_pending_link(&uri);
    }
}

pub(crate) fn set_pending(url: &str, play: bool) {
    *PENDING.lock().unwrap() = Some((url.trim().to_string(), play));
}

pub(crate) fn is_music_link(s: &str) -> bool {
    let s = s.trim();
    if s.contains(char::is_whitespace) {
        return false;
    }
    if s.starts_with("spotify:") {
        return s.split(':').count() == 3;
    }
    let s = s.split_once("://").map_or(s, |(_, rest)| rest);
    let s = s.strip_prefix("www.").or_else(|| s.strip_prefix("m.")).unwrap_or(s);
    ["open.spotify.com/", "music.apple.com/", "youtu.be/", "youtube.com/", "music.youtube.com/"].iter().any(|h| s.starts_with(h))
}

/// The link being looked up, and whether to play it.
pub(crate) type Opening = Option<(Arc<Remote<Item>>, bool)>;

impl App {
    pub(crate) fn link_tick(&mut self, ctx: &Context) {
        if let Some((url, play)) = PENDING.lock().unwrap().take() {
            let r = Arc::new(Remote::new());
            let path = format!("/mix/link?url={}", crate::backend::enc(&url));
            r.ensure(ctx, move || crate::backend::get(&path));
            self.opening = Some((r, play));
        }
        let Some((r, play)) = &self.opening else { return };
        let play = *play;
        let found = match &*r.lock() {
            State::Ready(it) => Ok(it.clone()),
            State::Failed(e) => Err(e.clone()),
            _ => return,
        };
        self.opening = None;
        match found {
            // Nothing matched: search for what the link named.
            Ok(it) if it.r#type == "query" => self.show_search(&it.title),
            Ok(it) if it.r#type == "song" && !play => {
                // A pasted song becomes its search, with that exact song leading.
                let artist = it.subtitle.as_deref().and_then(|s| s.split(", ").next()).unwrap_or_default();
                let q = format!("{} {artist}", it.title).trim().to_string();
                self.data.pin(&q, (*it).clone());
                self.show_search(&q);
            }
            Ok(it) => {
                if play && it.r#type == "song" {
                    self.play_item(ctx, &it, &[]);
                }
                self.open_item(ctx, &it);
            }
            Err(e) => crate::toast::error(format!("Couldn't open the link: {e}")),
        }
    }

    fn show_search(&mut self, q: &str) {
        if !crate::phone::is_phone() {
            return self.run_search(q);
        }
        self.phone_search_open(true);
        let d = &mut self.phone.dock;
        // All kinds from all sources, so the top result is on screen; nothing to type, so no keyboard.
        (d.q, d.ty, d.src, d.focus) = (q.to_string(), 0, 0, false);
        self.submitted = q.to_string();
    }
}
