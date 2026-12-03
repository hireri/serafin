//! Reports plays to YouTube so they land in the account history, and to provider servers (Jellyfin, Navidrome) as now playing, stopped or finished. Every counted play, from any source, is also logged by the daemon for the History & stats page. The daemon checks the sign-in and the setting.
//! ponytail: a repeat of the same song is not reported again, and a failed report is not retried.

use crate::backend;
use crate::data::Track;
use crate::player::Song;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static LOGGED: AtomicBool = AtomicBool::new(false);

/// Whether a play was logged since the last call, so the stats page reloads.
pub fn take_logged() -> bool {
    LOGGED.swap(false, Ordering::Relaxed)
}

/// Seconds of actual play before a YouTube song counts (upstream's default history delay).
const AFTER: f32 = 30.;
/// Last.fm's rule for a provider play: half the track or four minutes, whichever is first.
const PROVIDER_CAP: f32 = 240.;

#[derive(Default)]
pub struct History {
    vid: String,
    track: Track,
    provider: bool,
    played: f32,
    pos: f32,
    sent: bool,
    started: bool,
    last: Option<Instant>,
}

impl History {
    /// Called every frame with the current song, its position and length in seconds.
    pub fn update(&mut self, song: Option<&Song>, playing: bool, pos: f32, dur: f32) {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0., |l| (now - l).as_secs_f32());
        // A Spotify song played directly has no YouTube id; its own id still counts for the log.
        let Some((song, vid)) = song.map(|s| (s, if s.vid().is_empty() { s.id() } else { s.vid() })).filter(|(_, v)| !v.is_empty()) else {
            self.leave();
            return;
        };
        if self.vid != vid {
            self.leave();
            (self.vid, self.track, self.provider, self.played, self.sent, self.pos) = (vid.into(), song.track(), !matches!(song.source(), "yt" | crate::local::SOURCE), 0., false, pos);
        }
        if playing {
            self.played += crate::scrobble::heard(dt, self.pos, pos);
        }
        self.pos = pos;
        if !self.provider {
            if !self.sent && self.played >= AFTER {
                self.sent = true;
                // Local files have no source to tell; the play still counts in Serafin's own history.
                if self.track.source != crate::local::SOURCE {
                    send(format!("/music/played/{vid}?finished=true"));
                }
                self.log();
            }
            return;
        }
        if playing && !self.started {
            self.started = true;
            send(format!("/music/played/{vid}?state=start"));
        }
        let need = if dur > 0. { (dur / 2.).min(PROVIDER_CAP) } else { PROVIDER_CAP };
        if !self.sent && self.played >= need {
            self.sent = true;
            send(format!("/music/played/{vid}?state=finish&pos={:.1}", self.pos));
            self.log();
        }
    }

    fn log(&self) {
        let t = self.track.clone();
        std::thread::spawn(move || {
            match backend::send_json_ok("POST", "/history/plays", &t) {
                Ok(()) => LOGGED.store(true, Ordering::Relaxed),
                Err(e) => eprintln!("history log: {e}"),
            }
        });
    }

    /// The song ended or changed. A provider song that started is reported stopped at its position (Jellyfin ends its session there).
    fn leave(&mut self) {
        if self.provider && self.started {
            send(format!("/music/played/{}?state=stop&pos={:.1}", self.vid, self.pos));
        }
        self.started = false;
        self.vid.clear();
    }
}

fn send(path: String) {
    std::thread::spawn(move || {
        if let Err(e) = backend::post(&path) {
            eprintln!("history {path}: {e}");
        }
    });
}
