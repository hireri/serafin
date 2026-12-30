//! Last.fm scrobbling driven from playback state. The daemon owns the login and the API calls (`/lastfm/*`);
//! this is upstream's ScrobbleManager timer: a song counts after min(percent of its length, max seconds) of actual play,
//! and only when it is longer than the minimum duration.
//! ponytail: no retry queue; a scrobble sent while offline is lost.

use crate::backend;
use crate::data::Track;
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Cfg {
    pub configured: bool,
    pub custom_key: bool,
    pub logged_in: bool,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
    pub enabled: bool,
    pub now_playing: bool,
    pub send_likes: bool,
    pub delay_percent: f32,
    pub min_duration: u32,
    pub delay_seconds: u32,
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LbCfg {
    pub configured: bool,
    pub error: Option<String>,
    pub logged_in: bool,
    pub username: Option<String>,
    pub enabled: bool,
    pub now_playing: bool,
}

/// A sign-in the user has yet to approve on the service's page.
#[derive(Clone)]
pub struct Approval {
    since: Instant,
    pub url: String,
    /// Why the page didn't open. The link still works, so the sign-in goes on waiting.
    pub error: Option<String>,
}

/// The page was opened again. Does nothing if the sign-in ended or was replaced meanwhile.
fn reopened(slot: &mut Option<Approval>, url: &str, error: Option<String>, restart: bool) {
    if let Some(a) = slot.as_mut().filter(|a| a.url == url) {
        a.error = error;
        if restart {
            a.since = Instant::now();
        }
    }
}

/// Blocking: opens the page to approve on; toasts and returns the error if that fails.
fn open_page(service: &str, name: &str, url: &str) -> Option<String> {
    let e = backend::approve_page(service, url).err()?;
    crate::toast::error(format!("{name}: {e}"));
    Some(e)
}

#[derive(Default)]
pub struct Scrobbler {
    /// ListenBrainz shares the play timer and its thresholds with Last.fm.
    pub lb: Arc<Mutex<Option<LbCfg>>>,
    /// Set while the user is approving the ListenBrainz sign-in in the browser.
    lb_pending: Arc<Mutex<Option<Approval>>>,
    /// `None` until the daemon has answered.
    pub cfg: Arc<Mutex<Option<Cfg>>>,
    /// Set while the user is approving the sign-in in the browser.
    pending: Arc<Mutex<Option<Approval>>>,
    polled: Option<Instant>,
    asked: bool,
    key: (String, String),
    started: u64,
    played: f32,
    last_pos: f32,
    last: Option<Instant>,
    announced: bool,
    sent: bool,
}

/// Seconds of play before a song is announced as playing, so skipping through songs announces none of them.
pub const SETTLE: f32 = 2.;

fn unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Seconds actually listened between two ticks `dt` apart: the playhead's advance, so a seek adds nothing and ticks
/// that stall while the window is minimized lose nothing.
pub fn heard(dt: f32, from: f32, to: f32) -> f32 {
    (to - from).clamp(0., dt)
}

fn spawn(ctx: &Context, path: &'static str, body: Value) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        if let Err(e) = backend::post_json::<_, Value>(path, &body) {
            eprintln!("scrobble {path}: {e}");
        }
        ctx.request_repaint();
    });
}

fn reopen(ctx: &Context, pending: &Arc<Mutex<Option<Approval>>>, service: &'static str, name: &'static str, restart: bool) {
    let Some(url) = pending.lock().unwrap().as_ref().map(|a| a.url.clone()) else { return };
    let (pending, ctx) = (pending.clone(), ctx.clone());
    std::thread::spawn(move || {
        let error = open_page(service, name, &url);
        reopened(&mut pending.lock().unwrap(), &url, error, restart);
        ctx.request_repaint();
    });
}

impl Scrobbler {
    pub fn cfg(&self) -> Option<Cfg> {
        self.cfg.lock().unwrap().clone()
    }

    pub fn lb(&self) -> Option<LbCfg> {
        self.lb.lock().unwrap().clone()
    }

    /// `body` is a `PUT /listenbrainz` (toggles) or, with `login`, the token for `POST /listenbrainz/login`.
    pub fn lb_call(&self, ctx: &Context, method: &'static str, path: &'static str, body: Value) {
        let (lb, ctx) = (self.lb.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = match method {
                "PUT" => backend::put_json::<_, LbCfg>(path, &body),
                "DELETE" => backend::delete_json::<LbCfg>(path),
                _ => backend::post_json::<_, LbCfg>(path, &body),
            };
            match r {
                Ok(c) => *lb.lock().unwrap() = Some(c),
                Err(e) => crate::toast::error(format!("ListenBrainz: {e}")),
            }
            ctx.request_repaint();
        });
    }

    /// Browser sign-in: the daemon listens for the reply on loopback; `poll_lb_login` watches for it.
    pub fn start_lb_login(&self, ctx: &Context) {
        let (pending, ctx) = (self.lb_pending.clone(), ctx.clone());
        std::thread::spawn(move || {
            match backend::post_json::<_, Value>("/listenbrainz/auth/start", &json!({})) {
                Ok(v) => {
                    if let Some(u) = v["url"].as_str() {
                        let error = open_page("listenbrainz", "ListenBrainz", u);
                        *pending.lock().unwrap() = Some(Approval { since: Instant::now(), url: u.into(), error });
                    }
                }
                Err(e) => crate::toast::error(format!("ListenBrainz: {e}")),
            }
            ctx.request_repaint();
        });
    }

    pub fn lb_waiting(&self) -> bool {
        self.lb_pending.lock().unwrap().is_some()
    }

    pub fn lb_approval(&self) -> Option<Approval> {
        self.lb_pending.lock().unwrap().clone()
    }

    /// Opens the same page again. The five minutes go on running: the daemon stops listening for the reply after them.
    pub fn reopen_lb(&self, ctx: &Context) {
        reopen(ctx, &self.lb_pending, "listenbrainz", "ListenBrainz", false);
    }

    pub fn cancel_lb_login(&self, ctx: &Context) {
        *self.lb_pending.lock().unwrap() = None;
        self.lb_call(ctx, "DELETE", "/listenbrainz/login", json!({}));
    }

    /// While waiting, re-reads the settings every 3 s for up to 5 min until the daemon reports the sign-in or its error.
    pub fn poll_lb_login(&mut self, ctx: &Context) {
        let Some(since) = self.lb_pending.lock().unwrap().as_ref().map(|a| a.since) else { return };
        if since.elapsed().as_secs() > 300 {
            *self.lb_pending.lock().unwrap() = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        if self.polled.is_some_and(|t| t.elapsed().as_secs() < 3) {
            return;
        }
        self.polled = Some(Instant::now());
        let (lb, pending, ctx) = (self.lb.clone(), self.lb_pending.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Ok(c) = backend::get::<LbCfg>("/listenbrainz") {
                if let Some(e) = &c.error {
                    crate::toast::error(format!("ListenBrainz: {e}"));
                }
                if c.logged_in || c.error.is_some() {
                    *pending.lock().unwrap() = None;
                }
                *lb.lock().unwrap() = Some(c);
            }
            ctx.request_repaint();
        });
    }

    pub fn refresh(&self, ctx: &Context) {
        let (cfg, lb, ctx) = (self.cfg.clone(), self.lb.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Ok(c) = backend::get::<Cfg>("/lastfm") {
                *cfg.lock().unwrap() = Some(c);
            }
            if let Ok(c) = backend::get::<LbCfg>("/listenbrainz") {
                *lb.lock().unwrap() = Some(c);
            }
            ctx.request_repaint();
        });
    }

    /// Sends `body` to the daemon (a `PUT /lastfm`) after applying `edit` locally; the reply replaces the settings.
    pub fn set(&self, ctx: &Context, body: Value, edit: impl FnOnce(&mut Cfg)) {
        if let Some(c) = &mut *self.cfg.lock().unwrap() {
            edit(c);
        }
        self.call(ctx, "PUT", "/lastfm", body);
    }

    /// Web sign-in: the daemon gets a token, the user approves it on last.fm, then `finish` (or the poll in `update_pending`) completes it.
    pub fn start_login(&mut self, ctx: &Context) {
        let (pending, ctx) = (self.pending.clone(), ctx.clone());
        std::thread::spawn(move || {
            match backend::post_json::<_, Value>("/lastfm/auth/start", &json!({})) {
                Ok(v) => {
                    if let Some(u) = v["url"].as_str() {
                        let error = open_page("lastfm", "Last.fm", u);
                        *pending.lock().unwrap() = Some(Approval { since: Instant::now(), url: u.into(), error });
                    }
                }
                Err(e) => crate::toast::error(format!("Last.fm: {e}")),
            }
            ctx.request_repaint();
        });
    }

    pub fn approval(&self) -> Option<Approval> {
        self.pending.lock().unwrap().clone()
    }

    /// Opens the same page again, and waits another five minutes: Last.fm's token lasts an hour.
    pub fn reopen(&self, ctx: &Context) {
        reopen(ctx, &self.pending, "lastfm", "Last.fm", true);
    }

    /// The sign-in sheet was dismissed. Last.fm only says "approved" on its page, so that one gets a few more seconds to turn out done.
    pub fn login_closed(&self, ctx: &Context, service: &str) {
        match service {
            "lastfm" => {
                let mut pending = self.pending.lock().unwrap();
                match (pending.as_mut(), Instant::now().checked_sub(std::time::Duration::from_secs(290))) {
                    (Some(a), Some(since)) => a.since = since,
                    _ => *pending = None,
                }
            }
            "listenbrainz" if self.lb_waiting() => self.cancel_lb_login(ctx),
            _ => {}
        }
    }

    pub fn cancel_login(&self) {
        *self.pending.lock().unwrap() = None;
    }

    /// While waiting for the browser approval, tries to finish every 3 s for up to 5 min. `loud` toasts the reply (the button).
    pub fn poll_login(&mut self, ctx: &Context, loud: bool) {
        let Some(since) = self.pending.lock().unwrap().as_ref().map(|a| a.since) else { return };
        if since.elapsed().as_secs() > 300 {
            return self.cancel_login();
        }
        if !loud && self.polled.is_some_and(|t| t.elapsed().as_secs() < 3) {
            return;
        }
        self.polled = Some(Instant::now());
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        let (cfg, pending, ctx) = (self.cfg.clone(), self.pending.clone(), ctx.clone());
        std::thread::spawn(move || {
            match backend::post_json::<_, Cfg>("/lastfm/auth/finish", &json!({})) {
                Ok(c) => {
                    *cfg.lock().unwrap() = Some(c);
                    *pending.lock().unwrap() = None;
                    #[cfg(any(target_os = "android", target_os = "ios"))]
                    crate::host::finish_login(true);
                }
                Err(e) if loud => crate::toast::error(format!("Last.fm: {e}")),
                Err(_) => {}
            }
            ctx.request_repaint();
        });
    }

    /// Both empty removes the custom key. Changing the key signs the account out.
    pub fn set_key(&self, ctx: &Context, key: &str, secret: &str) {
        self.call(ctx, "PUT", "/lastfm/key", json!({ "apiKey": key, "secret": secret }));
    }

    pub fn logout(&self, ctx: &Context) {
        let (cfg, ctx) = (self.cfg.clone(), ctx.clone());
        std::thread::spawn(move || {
            backend::forget_avatar("lastfm");
            match backend::delete_json::<Cfg>("/lastfm/login") {
                Ok(c) => *cfg.lock().unwrap() = Some(c),
                Err(e) => crate::toast::error(format!("Couldn't sign out of Last.fm: {e}")),
            }
            ctx.request_repaint();
        });
    }

    fn call(&self, ctx: &Context, method: &'static str, path: &'static str, body: Value) {
        let (cfg, ctx) = (self.cfg.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = if method == "PUT" { backend::put_json::<_, Cfg>(path, &body) } else { backend::post_json::<_, Cfg>(path, &body) };
            match r {
                Ok(c) => *cfg.lock().unwrap() = Some(c),
                Err(e) => {
                    crate::toast::error(format!("Last.fm: {e}"));
                    if let Ok(c) = backend::get::<Cfg>("/lastfm") {
                        *cfg.lock().unwrap() = Some(c);
                    }
                }
            }
            ctx.request_repaint();
        });
    }

    /// Mirrors a like to Last.fm's loved tracks.
    pub fn love(&self, ctx: &Context, t: &Track, on: bool) {
        let artist = t.artists.join(", ");
        if crate::data::real_artist(&artist) && self.cfg().is_some_and(|c| c.logged_in && c.enabled && c.send_likes) {
            spawn(ctx, "/lastfm/love", json!({ "artist": artist, "track": t.title, "album": t.album, "love": on }));
        }
    }

    /// Called every frame with the current song as (title, artist, album) and the playhead.
    pub fn update(&mut self, ctx: &Context, song: Option<(&str, &str, &str)>, playing: bool, pos: f32, dur: f32) {
        if !self.asked {
            self.asked = true;
            self.refresh(ctx);
        }
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0., |l| (now - l).as_secs_f32());
        // Last.fm rejects an empty artist, so a song without one is neither announced nor scrobbled.
        let Some((title, artist, album)) = song.filter(|s| crate::data::real_artist(s.1)) else {
            self.key = Default::default();
            return;
        };
        let lf = self.cfg().filter(|c| c.logged_in && c.enabled);
        let lb = self.lb().filter(|c| c.logged_in && c.enabled);
        // The thresholds are Last.fm's settings; they apply to ListenBrainz alone too.
        let Some(cfg) = self.cfg().filter(|_| lf.is_some() || lb.is_some()) else { return };
        // A new song, or the same one started over after it was counted (repeat).
        if self.key.0 != title || self.key.1 != artist || (self.sent && pos < 2. && self.last_pos > 5.) {
            self.key = (title.into(), artist.into());
            (self.started, self.played, self.announced, self.sent, self.last_pos) = (unix(), 0., false, false, pos);
        }
        let heard = heard(dt, self.last_pos, pos);
        self.last_pos = pos;
        let info = json!({ "artist": artist, "track": title, "album": (!album.is_empty()).then_some(album), "duration": (dur > 0.).then_some(dur as u32) });
        if playing {
            self.played += heard;
            if !self.announced && self.played >= SETTLE {
                self.announced = true;
                if lf.as_ref().is_some_and(|c| c.now_playing) {
                    spawn(ctx, "/lastfm/now-playing", info.clone());
                }
                if lb.as_ref().is_some_and(|c| c.now_playing) {
                    spawn(ctx, "/listenbrainz/now-playing", info.clone());
                }
            }
        }
        let due = (dur * cfg.delay_percent).min(cfg.delay_seconds as f32);
        if !self.sent && dur > cfg.min_duration as f32 && self.played >= due {
            self.sent = true;
            let mut body = info;
            body["timestamp"] = self.started.into();
            if lf.is_some() {
                spawn(ctx, "/lastfm/scrobble", body.clone());
            }
            if lb.is_some() {
                spawn(ctx, "/listenbrainz/scrobble", body);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn heard() {
        use super::heard;
        assert_eq!(heard(0.25, 10., 10.25), 0.25);
        assert_eq!(heard(300., 10., 310.), 300.); // stalled ticks
        assert_eq!(heard(0.25, 10., 90.), 0.25); // seek forward
        assert_eq!(heard(0.25, 90., 10.), 0.); // seek back
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[test]
    fn opening_again_keeps_the_link_and_shows_the_latest_error() {
        let since = Instant::now();
        let mut slot = Some(Approval { since, url: "a".into(), error: Some("no browser".into()) });
        reopened(&mut slot, "a", None, false);
        let a = slot.as_ref().unwrap();
        assert_eq!((a.url.as_str(), &a.error, a.since), ("a", &None, since));
        std::thread::sleep(std::time::Duration::from_millis(2));
        reopened(&mut slot, "a", Some("still none".into()), true);
        let a = slot.unwrap();
        assert_eq!(a.error.as_deref(), Some("still none"));
        assert!(a.since > since);
    }

    #[test]
    fn opening_again_leaves_an_ended_or_newer_sign_in_alone() {
        let mut slot = None;
        reopened(&mut slot, "a", Some("late".into()), true);
        assert!(slot.is_none());
        slot = Some(Approval { since: Instant::now(), url: "b".into(), error: None });
        reopened(&mut slot, "a", Some("late".into()), true);
        assert_eq!(slot.unwrap().error, None);
    }
}
