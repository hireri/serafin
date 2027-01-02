//! Reports plays to YouTube so they land in the account history, and to provider servers (Jellyfin, Navidrome) as now playing, stopped or finished. Every counted play, from any source, is also logged by the daemon for the History & stats page. The daemon checks the sign-in and the setting.
//! Reports go through one ordered worker (start can't be overtaken by stop) that retries failures, and `flush` drains it on exit.
//! Counted plays that fail to send are kept in `pending-plays.tsv` and retried (a week at most) with their original time.
//! ponytail: periodic progress reports are best effort, and a retried start whose first try actually landed can count twice.

use crate::backend;
use crate::data::Track;
use crate::player::Song;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static LOGGED: AtomicBool = AtomicBool::new(false);

/// A play was logged here or arrived from a paired device.
pub fn mark_logged() {
    LOGGED.store(true, Ordering::Relaxed);
}

/// Whether a play was logged since the last call, so the stats page reloads.
pub fn take_logged() -> bool {
    LOGGED.swap(false, Ordering::Relaxed)
}

/// Seconds of actual play before a YouTube song counts (upstream's default history delay).
const AFTER: f32 = 30.;
/// Last.fm's rule for a provider play: half the track or four minutes, whichever is first.
const PROVIDER_CAP: f32 = 240.;
/// Seconds between now-playing updates while a provider song plays (jellyfin-web's rate; Jellyfin drops a session silent for 5 minutes).
/// A seek is reported once the playhead has been still this long, so a scrub is one report.
const SEEK_SETTLE: f32 = 0.3;
const PROGRESS_EVERY: f32 = 10.;
/// Seconds of the song's end within which a jump back to the start is a repeat.
const END_SLACK: f32 = 3.;

#[derive(Default)]
pub struct History {
    vid: String,
    track: Track,
    provider: bool,
    played: f32,
    pos: f32,
    sent: bool,
    started: bool,
    was_playing: bool,
    since_progress: f32,
    seek_wait: Option<f32>,
    last: Option<Instant>,
    /// Listening carried over from the device this song moved from, applied when the song starts here.
    seed: Option<(String, f32, bool)>,
    /// The player is in a listening party, so a play logged now says so.
    pub party: bool,
}

/// The id a play of `s` is tracked and logged under.
fn key(s: &Song) -> &str {
    if s.vid().is_empty() { s.id() } else { s.vid() }
}

impl History {
    /// Called every frame with the current song, its position and length in seconds.
    pub fn update(&mut self, song: Option<&Song>, playing: bool, pos: f32, dur: f32) {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0., |l| (now - l).as_secs_f32());
        // A Spotify song played directly has no YouTube id; its own id still counts for the log.
        let Some((song, vid)) = song.map(|s| (s, key(s))).filter(|(_, v)| !v.is_empty()) else {
            self.leave(None);
            return;
        };
        let repeated = self.vid == vid && dur > 0. && self.pos >= dur - END_SLACK && pos < self.pos - END_SLACK;
        if self.vid != vid || repeated {
            self.leave(Some(song.source()));
            (self.vid, self.track, self.provider, self.played, self.sent, self.pos) = (vid.into(), song.track(), !matches!(song.source(), "yt" | crate::local::SOURCE), 0., false, pos);
            if let Some((_, played, sent)) = self.seed.take().filter(|(v, ..)| v == vid) {
                (self.played, self.sent) = (played, sent);
            }
        }
        if playing {
            self.played += crate::scrobble::heard(dt, self.pos, pos);
        }
        let prev = std::mem::replace(&mut self.pos, pos);
        if !self.provider {
            if !self.sent && self.played >= AFTER {
                self.sent = true;
                // Local files have no source to tell; the play still counts in Serafin's own history.
                if self.track.source != crate::local::SOURCE {
                    send(format!("/music/played/{vid}?finished=true"), true);
                }
                self.log();
            }
            return;
        }
        if playing && !self.started && self.played >= crate::scrobble::SETTLE {
            (self.started, self.was_playing, self.since_progress) = (true, true, 0.);
            send(format!("/music/played/{vid}?state=start&pos={pos:.1}"), true);
        } else if self.started {
            self.since_progress += dt;
            let mut due = playing != self.was_playing || (playing && self.since_progress >= PROGRESS_EVERY);
            if !(0.0..=dt + 1.).contains(&(pos - prev)) {
                self.seek_wait = Some(SEEK_SETTLE);
            } else if let Some(w) = self.seek_wait {
                self.seek_wait = Some(w - dt).filter(|w| *w > 0.);
                due |= self.seek_wait.is_none();
            }
            if due {
                (self.was_playing, self.since_progress) = (playing, 0.);
                send(format!("/music/played/{vid}?state=progress&pos={pos:.1}&paused={}", !playing), false);
            }
        }
        let need = if dur > 0. { (dur / 2.).min(PROVIDER_CAP) } else { PROVIDER_CAP };
        if !self.sent && self.played >= need {
            self.sent = true;
            let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64 - (self.played * 1000.) as i64);
            send(format!("/music/played/{vid}?state=finish&pos={:.1}&len={:.1}&at={at}", self.pos, dur.max(self.pos)), true);
            self.log();
        }
    }

    /// Seconds heard of `song`'s current play and whether it already counted, for handing the song to another device.
    pub fn heard(&self, song: &Song) -> Option<(f32, bool)> {
        (self.vid == key(song)).then_some((self.played, self.sent))
    }

    /// Carries on a play that began on another device: `song` has been heard `heard` seconds there.
    pub fn resume(&mut self, song: &Song, heard: (f32, bool)) {
        self.seed = Some((key(song).into(), heard.0, heard.1));
    }

    fn log(&self) {
        let t = self.track.clone();
        let path = if self.party { "/history/plays?party=true" } else { "/history/plays" };
        std::thread::spawn(move || {
            match backend::send_json_ok("POST", path, &t) {
                Ok(()) => {
                    mark_logged();
                    crate::sync::poke();
                }
                Err(e) => eprintln!("history log: {e}"),
            }
        });
    }

    /// The song ended or changed. The next song of the same source takes its place there; otherwise it is reported stopped.
    fn leave(&mut self, next: Option<&str>) {
        if self.provider && self.started && next != Some(self.track.source.as_str()) {
            send(format!("/music/played/{}?state=stop&pos={:.1}", self.vid, self.pos), true);
        }
        (self.started, self.seek_wait) = (false, None);
        self.vid.clear();
    }
}

enum Msg {
    Report(String, bool),
    Flush(Sender<()>),
}

/// Counted plays that could not be delivered, as `unix-seconds<TAB>path` lines, kept across restarts and sent oldest first once the server answers again.
fn pending_file() -> std::path::PathBuf {
    backend::data_dir().join("pending-plays.tsv")
}

const PENDING_MAX_AGE: u64 = 7 * 24 * 3600;

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn load_pending() -> Vec<(u64, String)> {
    let old = now_secs().saturating_sub(PENDING_MAX_AGE);
    let text = std::fs::read_to_string(pending_file()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(t, p)| Some((t.parse().ok()?, p.to_string()))).filter(|(t, _)| *t >= old).collect()
}

fn save_pending(p: &[(u64, String)]) {
    let text: String = p.iter().map(|(t, path)| format!("{t}\t{path}\n")).collect();
    if let Err(e) = std::fs::write(pending_file(), text) {
        eprintln!("history pending: {e}");
    }
}

/// Only a counted play is worth keeping: a start or stop is stale once the song is over.
fn counted(path: &str) -> bool {
    path.contains("state=finish") || path.contains("finished=true")
}

fn queue() -> &'static Sender<Msg> {
    static Q: OnceLock<Sender<Msg>> = OnceLock::new();
    Q.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut pending = load_pending();
            let drain = |pending: &mut Vec<(u64, String)>| {
                let before = pending.len();
                while let Some((_, path)) = pending.first() {
                    if backend::post(path).is_err() {
                        break;
                    }
                    pending.remove(0);
                }
                if pending.len() != before {
                    save_pending(pending);
                }
            };
            drain(&mut pending);
            for m in rx {
                match m {
                    Msg::Report(path, retry) => {
                        // A counted play is tried once, then kept; a start or stop is retried in place, since nothing later depends on it.
                        let tries: &[u64] = if counted(&path) { &[0] } else if retry { &[0, 1, 3, 8] } else { &[0] };
                        let mut sent = false;
                        for wait in tries {
                            std::thread::sleep(Duration::from_secs(*wait));
                            match backend::post(&path) {
                                Ok(()) => {
                                    sent = true;
                                    break;
                                }
                                Err(e) => eprintln!("history {path}: {e}"),
                            }
                        }
                        if !sent && counted(&path) {
                            pending.push((now_secs(), path));
                            save_pending(&pending);
                        } else if sent && !pending.is_empty() {
                            drain(&mut pending);
                        }
                    }
                    Msg::Flush(ack) => drop(ack.send(())),
                }
            }
        });
        tx
    })
}

/// Queue a report. `retry` is for the ones that matter (start, finish, stop); progress is stale by the next tick.
fn send(path: String, retry: bool) {
    drop(queue().send(Msg::Report(path, retry)));
}

/// Report the song the app is closing on as stopped, then wait (briefly) for queued reports to go out.
pub fn flush(h: &mut History) {
    h.leave(None);
    let (ack, done) = channel();
    if queue().send(Msg::Flush(ack)).is_ok() {
        let _ = done.recv_timeout(Duration::from_secs(10));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_counted_plays_are_kept() {
        assert!(super::counted("/music/played/x?state=finish&pos=1&at=2"));
        assert!(super::counted("/music/played/x?finished=true"));
        assert!(!super::counted("/music/played/x?state=stop&pos=1"));
    }
}
