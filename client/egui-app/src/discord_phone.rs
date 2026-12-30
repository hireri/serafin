// Discord presence on a phone, where there is no desktop client to talk to: the user signs in once and each song is sent as a
// headless session (see `discord_web`). A session exists only while a song plays, so pausing takes the activity away.

use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::discord::{field, profile, Profile, APP_ID, GAP, JUMP_SECS};
use crate::discord_web::{self as web, Fail, Login};

/// Has to be listed under OAuth2 redirects in the developer portal and as a link in the Android manifest and the iOS Info.plist.
const REDIRECT: &str = "serafin://discord";
/// Discord drops a session after 20 minutes, so a longer song is sent again before that.
const RENEW: Duration = Duration::from_secs(15 * 60);

/// Pausing clears quickly so a backgrounded/interrupted phone app doesn't get suspended before the hide request leaves.
const CLEAR_GAP: Duration = Duration::from_millis(1200);
/// Bounded wait when the OS is terminating the app so we clear presence without risking ANR / watchdog kills.
const EXIT_WAIT: Duration = Duration::from_millis(2500);

static LINK: Mutex<Option<String>> = Mutex::new(None);
static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

/// The `serafin://discord?code=…` link the browser comes back with.
pub fn set_link(uri: String) {
    *LINK.lock().unwrap() = Some(uri);
}

/// Immediately clears any active Discord headless session and waits briefly for the delete request to land.
/// Safe to call from Android's `onTaskRemoved`, iOS's `applicationWillTerminate:`, or `App::on_exit`.
/// If the UI worker isn't running (e.g. OxygenOS killed the UI process and respawned a fresh PID just to run
/// `DaemonService.onTaskRemoved`), falls back to reading `discord.json` directly and deleting the saved session.
pub fn clear_now() {
    let (done_tx, done_rx) = sync_channel(1);
    if let Some(tx) = WORKER.lock().unwrap().clone() {
        if tx.send(Job::ClearNow(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(EXIT_WAIT);
        }
        return;
    }
    std::thread::spawn(move || {
        clear_saved_from_disk(&file());
        let _ = done_tx.send(());
    });
    let _ = done_rx.recv_timeout(EXIT_WAIT);
}

fn clear_saved_from_disk(path: &std::path::Path) {
    let Some(mut saved): Option<Saved> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()) else {
        return;
    };
    let Some(old) = saved.session.clone() else { return };
    let cleared = match web::hide(&saved.access, &old) {
        Ok(()) | Err(Fail::Bad(_)) => true,
        Err(Fail::Auth) => match web::refresh(APP_ID, &saved.refresh) {
            Ok(t) => {
                saved.access = t.access;
                if !t.refresh.is_empty() {
                    saved.refresh = t.refresh;
                }
                matches!(web::hide(&saved.access, &old), Ok(()) | Err(Fail::Bad(_)))
            }
            Err(_) => false,
        },
        Err(_) => false,
    };
    if cleared {
        saved.session = None;
        if let Ok(b) = serde_json::to_vec(&saved) {
            let _ = serafin_engine::store::replace(path, &b);
        }
    }
}

/// If playback is already paused and a clear is debouncing, send it immediately before the OS suspends the process.
pub fn flush_clear() {
    if let Some(tx) = WORKER.lock().unwrap().clone() {
        let _ = tx.send(Job::FlushClear);
    }
}

/// What `discord.json` keeps. The session is in it so one left by a killed app is taken down on the next start.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    access: String,
    refresh: String,
    session: Option<String>,
    user: Option<Profile>,
}

#[derive(Default)]
struct State {
    signed_in: bool,
    user: Option<Profile>,
    error: Option<String>,
}

enum Job {
    SignIn(Box<Login>, String),
    SignOut,
    Show(Value),
    Clear,
    FlushClear,
    ClearNow(SyncSender<()>),
}

pub struct Discord {
    state: Arc<Mutex<State>>,
    tx: Sender<Job>,
    login: Option<Box<Login>>,
    /// The activity on show without its timestamps, and the position and time it was sent at, to detect seeks.
    shown: Option<(Value, f32, Instant)>,
}

fn file() -> std::path::PathBuf {
    crate::backend::data_dir().join("discord.json")
}

/// The code out of the redirect link, if it answers this sign-in.
fn code(uri: &str, state: &str) -> Result<String, String> {
    let query = uri.split_once('?').map_or("", |(_, q)| q);
    let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('='));
    if get("state") != Some(state) {
        return Err("That sign-in expired, try again".into());
    }
    get("code").map(str::to_owned).ok_or_else(|| match get("error") {
        Some("access_denied") | None => "Sign-in was cancelled".into(),
        Some(e) => format!("Discord refused the sign-in: {e}"),
    })
}

/// The activity without timestamps. `kind`, `status`, `party` and `links` are as in the desktop's `update`.
fn activity(title: &str, artist: &str, album: &str, cover: Option<&str>, kind: u8, status: u8, party: Option<i32>, links: &[(&'static str, String)]) -> Value {
    // 0 name, 1 state, 2 details: which line the members list shows.
    let (name, line) = match status {
        1 => ("Serafin", 1),
        2 if !album.is_empty() => (album, 0),
        3 => ("Serafin", 0),
        _ => ("Serafin", 2),
    };
    let mut a = json!({
        "application_id": APP_ID, "platform": if cfg!(target_os = "ios") { "ios" } else { "android" }, "name": field(name), "type": if kind == 1 { 0 } else { 2 },
        "status_display_type": line, "details": field(title),
    });
    if !artist.is_empty() {
        a["state"] = json!(field(artist));
    }
    if let Some(c) = cover {
        a["assets"]["large_image"] = json!(c);
    }
    if let Some(n) = party {
        a["party"] = json!({ "size": [n.clamp(1, crate::party::MAX), crate::party::MAX] });
        if cover.is_some() && kind != 1 {
            a["assets"]["large_text"] = json!(format!("In a party ({n} of {})", crate::party::MAX));
        }
    }
    if !links.is_empty() {
        a["buttons"] = links.iter().map(|l| l.0).collect();
        a["metadata"]["button_urls"] = links.iter().map(|l| l.1.as_str()).collect();
    }
    a
}

impl Discord {
    pub fn new() -> Self {
        let saved: Option<Saved> = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let state = Arc::new(Mutex::new(State { signed_in: saved.is_some(), user: saved.as_ref().and_then(|s| s.user.clone()), error: None }));
        let (tx, rx) = channel();
        *WORKER.lock().unwrap() = Some(tx.clone());
        let st = state.clone();
        std::thread::spawn(move || Worker { saved, state: st }.run(rx));
        Discord { state, tx, login: None, shown: None }
    }

    pub fn start(&mut self, _ctx: &egui::Context) {}

    pub fn take_join(&self) -> Option<String> {
        None
    }

    pub fn signed_in(&self) -> bool {
        self.state.lock().unwrap().signed_in
    }

    pub fn profile(&self) -> Option<Profile> {
        self.state.lock().unwrap().user.clone()
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    pub fn sign_in(&mut self, ctx: &egui::Context) {
        let mut st = self.state.lock().unwrap();
        match Login::new(APP_ID, REDIRECT) {
            Ok(l) => {
                st.error = None;
                ctx.open_url(egui::OpenUrl::new_tab(&l.url));
                self.login = Some(Box::new(l));
            }
            Err(e) => st.error = Some(e),
        }
    }

    pub fn sign_out(&mut self) {
        self.shown = None;
        *self.state.lock().unwrap() = State::default();
        let _ = self.tx.send(Job::SignOut);
    }

    /// Finishes a sign-in whose link has come back.
    fn take_link(&mut self) {
        let Some(uri) = LINK.lock().unwrap().take() else { return };
        // Without a sign-in of ours waiting, the link is stale or someone else's.
        let Some(login) = self.login.take() else { return };
        match code(&uri, &login.state) {
            Ok(code) => drop(self.tx.send(Job::SignIn(login, code))),
            Err(e) => self.state.lock().unwrap().error = Some(e),
        }
    }

    /// As the desktop's, except that a paused song is always cleared and joining isn't offered.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, ctx: &egui::Context, song: Option<(&str, &str, &str, Option<&str>)>, kind: u8, status: u8, playing: bool, pos: f32, dur: f32, _keep_paused: bool, party: Option<(&str, i32, bool)>, links: Vec<(&'static str, String)>) {
        self.take_link();
        let Some((title, artist, album, cover)) = song.filter(|_| playing && self.signed_in()) else {
            return self.clear(ctx);
        };
        let want = activity(title, artist, album, cover, kind, status, party.map(|p| p.1), &links);
        let now = Instant::now();
        if let Some((old, at, when)) = &self.shown {
            if *old == want && (pos - (at + (now - *when).as_secs_f32())).abs() <= JUMP_SECS {
                return;
            }
        }
        let start = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64) - (pos * 1000.) as i64;
        let mut full = want.clone();
        full["timestamps"] = json!({ "start": start });
        // In a party everyone's playhead is a little different, so elapsed time only.
        if dur > 0. && party.is_none() {
            full["timestamps"]["end"] = json!(start + (dur * 1000.) as i64);
        }
        let _ = self.tx.send(Job::Show(full));
        self.shown = Some((want, pos, now));
    }

    pub fn clear(&mut self, _ctx: &egui::Context) {
        self.take_link();
        if self.shown.take().is_some() {
            let _ = self.tx.send(Job::Clear);
        }
    }
}

struct Worker {
    saved: Option<Saved>,
    state: Arc<Mutex<State>>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Job>) {
        let mut want: Option<Value> = None;
        // A session left behind by a killed app has to go.
        let mut dirty = self.saved.as_ref().is_some_and(|s| s.session.is_some());
        let mut closing = false;
        let mut next = Instant::now();
        let mut backoff = Duration::from_secs(15);
        loop {
            let due = !closing && (dirty || (want.is_some() && self.saved.is_some()));
            let job = if due {
                rx.recv_timeout(next.saturating_duration_since(Instant::now()))
            } else {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match job {
                Ok(Job::Show(a)) => {
                    if closing {
                        continue;
                    }
                    want = Some(a);
                }
                Ok(Job::Clear) => want = None,
                Ok(Job::FlushClear) => {
                    if want.is_none() && (dirty || self.saved.as_ref().is_some_and(|s| s.session.is_some())) {
                        let result = self.send(None);
                        dirty = result.is_err() && self.saved.is_some();
                        next = Instant::now() + GAP;
                    }
                    continue;
                }
                Ok(Job::ClearNow(done)) => {
                    closing = true;
                    want = None;
                    dirty = false;
                    let _ = self.send(None);
                    let _ = done.send(());
                    continue;
                }
                Ok(Job::SignIn(login, code)) => self.sign_in(&login, &code),
                Ok(Job::SignOut) => {
                    want = None;
                    self.sign_out();
                }
                Err(RecvTimeoutError::Disconnected) => return,
                // Nothing newer came in while waiting, so a burst of skips sends only the last song.
                Err(RecvTimeoutError::Timeout) => {
                    let result = self.send(want.as_ref());
                    dirty = result.is_err() && self.saved.is_some();
                    let wait = match result {
                        Ok(()) => {
                            backoff = Duration::from_secs(15);
                            if want.is_some() { RENEW } else { GAP }
                        }
                        Err(Fail::Wait(d)) => d,
                        Err(e) => {
                            eprintln!("discord: {e:?}");
                            backoff = (backoff * 2).min(Duration::from_secs(300));
                            backoff
                        }
                    };
                    next = Instant::now() + wait;
                    continue;
                }
            }
            // A change goes out soon, unless Discord asked for a pause or the last try failed.
            let delay = if want.is_none() { CLEAR_GAP } else { GAP };
            if !dirty {
                next = next.min(Instant::now() + delay);
            } else if want.is_none() {
                next = next.min(Instant::now() + CLEAR_GAP);
            }
            dirty = true;
        }
    }

    fn save(&self) {
        let result = match &self.saved {
            Some(s) => serde_json::to_vec(s).map_err(|e| e.to_string()).and_then(|b| serafin_engine::store::replace(&file(), &b)),
            None => match std::fs::remove_file(file()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
        };
        if let Err(e) = result {
            eprintln!("discord: {e}");
        }
    }

    fn sign_in(&mut self, login: &Login, code: &str) {
        let state = match login.exchange(APP_ID, REDIRECT, code) {
            Ok(t) => {
                let user = web::me(&t.access).ok().and_then(|v| profile(&v));
                self.saved = Some(Saved { access: t.access, refresh: t.refresh, session: None, user: user.clone() });
                self.save();
                State { signed_in: true, user, error: None }
            }
            Err(e) => {
                eprintln!("discord: sign-in failed: {e:?}");
                State { error: Some(if matches!(e, Fail::Other(_)) { "Couldn't reach Discord, try again" } else { "Discord refused the sign-in" }.into()), ..State::default() }
            }
        };
        *self.state.lock().unwrap() = state;
        crate::tray::wake();
    }

    fn sign_out(&mut self) {
        let _ = self.send(None);
        if let Some(s) = self.saved.take() {
            let _ = web::revoke(APP_ID, &s.refresh);
        }
        self.save();
    }

    /// Makes Discord show `want`, or nothing.
    fn send(&mut self, want: Option<&Value>) -> Result<(), Fail> {
        match self.try_send(want) {
            Err(Fail::Auth) => {
                self.renew()?;
                self.try_send(want)
            }
            r => r,
        }
    }

    fn try_send(&mut self, want: Option<&Value>) -> Result<(), Fail> {
        let Some(s) = self.saved.as_mut() else { return Ok(()) };
        let session = match (want, s.session.as_deref()) {
            (None, None) => return Ok(()),
            (None, Some(old)) => match web::hide(&s.access, old) {
                // It had already expired.
                Ok(()) | Err(Fail::Bad(_)) => None,
                Err(e) => return Err(e),
            },
            (Some(a), old) => {
                let mut r = web::show(&s.access, old, a);
                // An expired session is refused: start a new one.
                if old.is_some() && matches!(r, Err(Fail::Bad(_))) {
                    r = web::show(&s.access, None, a);
                }
                // No one documents which fields this takes, so if it's one of these the song still shows without them.
                if let Err(Fail::Bad(why)) = &r {
                    eprintln!("discord: {why}");
                    let mut a = a.clone();
                    if let Some(o) = a.as_object_mut() {
                        o.retain(|k, _| !["buttons", "metadata", "party", "status_display_type"].contains(&k.as_str()));
                    }
                    r = web::show(&s.access, None, &a);
                }
                Some(r?)
            }
        };
        if s.session != session {
            s.session = session;
            self.save();
        }
        Ok(())
    }

    /// Swaps the expired access token for a new one. Signs out when Discord says the user took the permission back.
    fn renew(&mut self) -> Result<(), Fail> {
        let Some(s) = self.saved.as_mut() else { return Ok(()) };
        match web::refresh(APP_ID, &s.refresh) {
            Ok(t) => {
                s.access = t.access;
                if !t.refresh.is_empty() {
                    s.refresh = t.refresh;
                }
                self.save();
                Ok(())
            }
            Err(Fail::Auth | Fail::Bad(_)) => {
                self.saved = None;
                self.save();
                *self.state.lock().unwrap() = State { error: Some("Discord signed you out, sign in again".into()), ..State::default() };
                crate::tray::wake();
                Err(Fail::Auth)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_must_answer_our_sign_in() {
        assert_eq!(code("serafin://discord?code=abc&state=s", "s"), Ok("abc".into()));
        assert!(code("serafin://discord?code=abc&state=other", "s").is_err());
        assert!(code("serafin://discord", "s").is_err());
        assert_eq!(code("serafin://discord?error=access_denied&state=s", "s"), Err("Sign-in was cancelled".into()));
    }

    #[test]
    fn activity_carries_no_status() {
        let a = activity("Song", "Artist", "Album", Some("https://x/y.jpg"), 0, 2, None, &[("Get Serafin", "https://z".into())]);
        assert_eq!((a["name"].as_str(), a["type"].as_i64(), a["status_display_type"].as_i64()), (Some("Album"), Some(2), Some(0)));
        assert_eq!(a["metadata"]["button_urls"][0], "https://z");
        assert!(a.get("status").is_none() && a.get("timestamps").is_none());
    }
}
