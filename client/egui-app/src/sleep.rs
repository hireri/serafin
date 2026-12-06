//! Sleep timer: pauses playback after a delay or when the current song ends. Client-only.

use crate::settings::Opts;
use chrono::{Datelike, Timelike, Duration as Span, NaiveDate, NaiveDateTime, Weekday};
use std::time::{Duration, Instant};

#[derive(Clone, Default, PartialEq, Debug)]
pub enum Sleep {
    #[default]
    Off,
    /// Deadline and the preset minutes it was set from (0 once extended), so the UI can show which option is picked.
    At(Instant, u64),
    /// Pause once the song with this (title, artist) is over.
    EndOfSong(String, String),
}

/// Timed presets in minutes; slots 1..=3 in menus (0 is Off, 4 is end of song).
pub const PRESETS: [u64; 3] = [15, 30, 60];

impl Sleep {
    /// The timer for menu slot `slot` (see `slot()`), given the current (title, artist). None if the slot needs a song and there is none.
    pub fn pick(slot: usize, song: Option<(&str, &str)>) -> Option<Sleep> {
        match slot {
            1..=3 => Some(Sleep::minutes(PRESETS[slot - 1])),
            4 => song.map(|(t, a)| Sleep::EndOfSong(t.into(), a.into())),
            _ => Some(Sleep::Off),
        }
    }

    /// Pushes a timed deadline `secs` out; it no longer matches a preset.
    pub fn extend_by(&mut self, secs: u64) {
        if let Sleep::At(t, m) = self {
            *t += Duration::from_secs(secs);
            *m = 0;
        }
    }

    pub fn minutes(m: u64) -> Sleep {
        Sleep::At(Instant::now() + Duration::from_secs(m * 60), m)
    }

    /// True once playback should stop now; the timer then turns itself off. `song` is the current (title, artist).
    pub fn due(&mut self, song: Option<(&str, &str)>) -> bool {
        let hit = match self {
            Sleep::Off => false,
            Sleep::At(t, _) => Instant::now() >= *t,
            Sleep::EndOfSong(a, b) => song.is_none_or(|(x, y)| x != a || y != b),
        };
        if hit {
            *self = Sleep::Off;
        }
        hit
    }

    /// Volume factor 0..=1: ramps down linearly over the last 30 s of a timed sleep.
    pub fn fade(&self) -> f32 {
        match self {
            Sleep::At(t, _) => (t.saturating_duration_since(Instant::now()).as_secs_f32() / 30.).min(1.),
            _ => 1.,
        }
    }

    /// Index into the settings control: Off, 15, 30, 60 minutes, end of song.
    pub fn slot(&self) -> usize {
        match self {
            Sleep::Off => 0,
            Sleep::At(_, m) => PRESETS.iter().position(|x| x == m).map_or(usize::MAX, |i| i + 1),
            Sleep::EndOfSong(..) => 4,
        }
    }

    /// Text for the player chip: time left ("24:10") or "after this song"; None when off.
    pub fn chip(&self) -> Option<String> {
        match self {
            Sleep::Off => None,
            Sleep::At(t, _) => {
                let s = t.saturating_duration_since(Instant::now()).as_secs();
                Some(if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) })
            }
            Sleep::EndOfSong(..) => Some("Song end".into()),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Sleep::Off => "Pause playback after a while or when the song ends".into(),
            Sleep::At(t, _) => format!("Pauses in {} min", t.saturating_duration_since(Instant::now()).as_secs().div_ceil(60)),
            Sleep::EndOfSong(..) => "Pauses when this song ends".into(),
        }
    }
}

/// Minutes after midnight as "23:30".
pub fn hhmm(m: u16) -> String {
    format!("{:02}:{:02}", m / 60 % 24, m % 60)
}

/// How long before bedtime a started song arms the auto timer, and how long after it still does (with `GRACE`).
const BEFORE: i64 = 4 * 3600;
const AFTER: i64 = 3 * 3600;
/// Past bedtime, a started song gets this many minutes.
const GRACE: u64 = 15;
/// One interaction extends the timer at most this often, and by at most this many seconds.
const BUMP_EVERY: Duration = Duration::from_secs(30);
const BUMP_MAX: f32 = 600.;
/// Corrections kept, and how many recent nights count towards a suggestion.
const KEEP: usize = 30;
const RECENT: i32 = 14;

/// A night runs 06:00 to 06:00 and is named after the day it starts on.
pub fn night(now: NaiveDateTime) -> NaiveDate {
    (now - Span::hours(6)).date()
}

/// Friday and Saturday nights.
pub fn weekend(night: NaiveDate) -> bool {
    matches!(night.weekday(), Weekday::Fri | Weekday::Sat)
}

/// The moment of bedtime `at` (minutes after midnight) in `night`; before 06:00 it is already the next calendar day.
pub fn bed(night: NaiveDate, at: u16) -> NaiveDateTime {
    let d = if at < 360 { night.succ_opt().unwrap_or(night) } else { night };
    d.and_hms_opt((at / 60 % 24).into(), (at % 60).into(), 0).unwrap_or_default()
}

/// Seconds the auto timer should run when a song plays at `now` with bedtime `b`: until bedtime, or `GRACE` shortly after it.
pub fn arm_in(now: NaiveDateTime, b: NaiveDateTime) -> Option<u64> {
    let d = (b - now).num_seconds();
    match d {
        1..=BEFORE => Some(d as u64),
        _ if d <= 0 && d > -AFTER => Some(GRACE * 60),
        _ => None,
    }
}

/// Bedtime in effect for `night`.
pub fn bedtime(o: &Opts, night: NaiveDate) -> u16 {
    if o.sleep_wk && weekend(night) { o.sleep_at_wk } else { o.sleep_at }
}

/// Records that on `night` the user kept listening until `late` minutes after bedtime; one entry per night, the latest wins.
fn record(log: &mut Vec<(i32, bool, i16)>, night: NaiveDate, late: i64) {
    let (day, late) = (night.num_days_from_ce(), late.clamp(0, 240) as i16);
    match log.iter_mut().find(|e| e.0 == day) {
        Some(e) => e.2 = e.2.max(late),
        None => log.push((day, weekend(night), late)),
    }
    if log.len() > KEEP {
        log.remove(0);
    }
}

/// How many minutes later bedtime should move for weekday (`wk` false) or weekend nights, once at least 3 recent nights were overrun by 15+ minutes.
pub fn suggest(o: &Opts, today: NaiveDate, wk: bool) -> Option<u16> {
    let now = today.num_days_from_ce();
    let mut v: Vec<i16> = o.sleep_log.iter().filter(|e| e.1 == wk && (0..=RECENT).contains(&(now - e.0))).map(|e| e.2).collect();
    v.sort_unstable();
    let med = *v.get(v.len() / 2).filter(|_| v.len() >= 3)?;
    let by = (med as u16 + 2) / 5 * 5;
    (by >= 15).then_some(by)
}

/// The later bedtime suggested for tonight: (weekend night, new time).
pub fn offer(o: &Opts) -> Option<(bool, u16)> {
    let n = night(chrono::Local::now().naive_local());
    let by = suggest(o, n, weekend(n)).filter(|_| o.sleep_auto)?;
    Some((weekend(n), (bedtime(o, n) + by) % 1440))
}

/// Takes an [`offer`].
pub fn accept(o: &mut Opts, wk: bool, to: u16) {
    if wk && o.sleep_wk { o.sleep_at_wk = to } else { o.sleep_at = to }
    forget(o, wk);
}

/// Runtime state of the auto timer; the settings live in `Opts`.
#[derive(Default)]
pub struct Auto {
    /// The running timer was armed here.
    mine: bool,
    /// When an auto timer last paused playback.
    fired: Option<Instant>,
    /// Night in which the user turned the auto timer off.
    skip: Option<NaiveDate>,
    /// The timer as of the last tick, to tell the user's changes from ours.
    seen: Sleep,
    bumped: Option<Instant>,
    /// `Player::touches` at the last tick.
    touches: u32,
}

impl Auto {
    /// Called every frame. `fired` says the timer just paused playback, `touches` is `Player::touches`, `dur` is the song length.
    /// Returns a message to show.
    pub fn tick(&mut self, sleep: &mut Sleep, o: &mut Opts, now: NaiveDateTime, playing: bool, fired: bool, touches: u32, dur: f32) -> Option<String> {
        let n = night(now);
        let b = bed(n, bedtime(o, n));
        let since = |extra: i64| (now - b).num_minutes().max(0) + extra;
        let touched = std::mem::replace(&mut self.touches, touches) != touches;
        let mut say = None;
        if fired {
            if self.mine {
                self.fired = Some(Instant::now());
            }
            self.mine = false;
        } else if self.mine && !matches!(sleep, Sleep::At(..)) {
            self.mine = false;
            if *sleep == Sleep::Off {
                self.skip = Some(n);
                record(&mut o.sleep_log, n, since(30));
            }
        }
        if let Some(f) = self.fired {
            if f.elapsed() > Duration::from_secs(1) && playing {
                if f.elapsed() < Duration::from_secs(600) {
                    record(&mut o.sleep_log, n, since(GRACE as i64));
                }
                self.fired = None;
            } else if f.elapsed() > Duration::from_secs(600) {
                self.fired = None;
            }
        }
        if *sleep != self.seen {
            self.bumped = Some(Instant::now());
        } else if o.sleep_extend && touched && matches!(sleep, Sleep::At(..)) && self.bumped.is_none_or(|t| t.elapsed() >= BUMP_EVERY) {
            let by = if dur > 0. { dur.min(BUMP_MAX) } else { BUMP_MAX };
            sleep.extend_by(by as u64);
            self.bumped = Some(Instant::now());
            if self.mine {
                if let Sleep::At(t, _) = sleep {
                    record(&mut o.sleep_log, n, (now - b).num_minutes() + t.saturating_duration_since(Instant::now()).as_secs() as i64 / 60);
                }
            }
        }
        if !o.sleep_auto {
            self.mine = false;
        } else if playing && !fired && *sleep == Sleep::Off && self.skip != Some(n) {
            if let Some(s) = arm_in(now, b) {
                *sleep = Sleep::At(Instant::now() + Duration::from_secs(s), 0);
                self.mine = true;
                self.bumped = Some(Instant::now());
                say = Some(if now < b { format!("Sleep timer: pausing at {}", hhmm(bedtime(o, n))) } else { format!("Sleep timer: pausing in {GRACE} min") });
            }
        }
        self.seen = sleep.clone();
        say
    }
}

/// Text to announce once a bedtime suggestion exists, in the daytime and at most once per new late night; None otherwise.
pub fn notice(o: &mut Opts, now: NaiveDateTime) -> Option<String> {
    let n = night(now);
    let newest = o.sleep_log.iter().map(|e| e.0).max()?;
    if !o.sleep_auto || o.sleep_told >= newest || !(10..21).contains(&now.hour()) {
        return None;
    }
    let by = suggest(o, n, weekend(n)).or_else(|| suggest(o, n, !weekend(n)))?;
    o.sleep_told = newest;
    Some(format!("You often listen about {by} min past bedtime. Move it later from the sleep timer menu."))
}

/// Forgets the corrections of weekday or weekend nights, after a suggestion was taken or dismissed.
pub fn forget(o: &mut Opts, wk: bool) {
    o.sleep_log.retain(|e| e.1 != wk);
}


#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(d, "%Y-%m-%d %H:%M").unwrap()
    }

    fn opts() -> Opts {
        let mut o = Opts::default();
        (o.sleep_auto, o.sleep_at, o.sleep_wk, o.sleep_at_wk) = (true, 23 * 60, true, 30);
        o
    }

    #[test]
    fn fires_once() {
        let mut s = Sleep::At(Instant::now() - Duration::from_secs(1), 0);
        assert!(s.due(None));
        assert!(!s.due(None));
        let mut s = Sleep::EndOfSong("a".into(), "b".into());
        assert!(!s.due(Some(("a", "b"))));
        assert!(s.due(Some(("c", "b"))));
        assert!(Sleep::minutes(1).slot() == usize::MAX);
        assert!(Sleep::minutes(30).slot() == 2);
    }

    #[test]
    fn nights_and_bedtimes() {
        // 01:00 Saturday still belongs to Friday night, whose weekend bedtime of 00:30 is the next calendar day.
        let n = night(at("2026-12-05 01:00"));
        assert_eq!(n, at("2026-12-04 12:00").date());
        assert!(weekend(n));
        assert_eq!(bed(n, 30), at("2026-12-05 00:30"));
        assert_eq!(bed(n, 23 * 60), at("2026-12-04 23:00"));
        assert!(!weekend(night(at("2026-12-07 22:00"))));
    }

    #[test]
    fn arming_window() {
        let b = at("2026-12-07 23:00");
        assert_eq!(arm_in(at("2026-12-07 22:30"), b), Some(1800));
        assert_eq!(arm_in(at("2026-12-07 23:10"), b), Some(900));
        assert_eq!(arm_in(at("2026-12-07 17:00"), b), None);
        assert_eq!(arm_in(at("2026-12-08 02:30"), b), None);
    }

    #[test]
    fn auto_arms_and_cancel_sticks() {
        let (mut a, mut s, mut o) = (Auto::default(), Sleep::Off, opts());
        let now = at("2026-12-07 22:30");
        assert!(a.tick(&mut s, &mut o, now, true, false, 0, 200.).is_some());
        assert!(matches!(s, Sleep::At(..)));
        // The user turns it off: it stays off for the night and counts as a correction.
        s = Sleep::Off;
        a.tick(&mut s, &mut o, now, true, false, 0, 200.);
        assert_eq!(s, Sleep::Off);
        assert_eq!(o.sleep_log.len(), 1);
    }

    #[test]
    fn touches_extend_by_the_shorter_of_song_and_ten_minutes() {
        let (mut a, mut s, mut o) = (Auto::default(), Sleep::Off, opts());
        let now = at("2026-12-07 22:30");
        a.tick(&mut s, &mut o, now, true, false, 0, 200.);
        a.bumped = Some(Instant::now() - Duration::from_secs(60));
        let Sleep::At(before, _) = s.clone() else { panic!() };
        a.tick(&mut s, &mut o, now, true, false, 1, 200.);
        let Sleep::At(after, _) = s.clone() else { panic!() };
        assert_eq!((after - before).as_secs(), 200);
        // A second touch right away is ignored.
        a.tick(&mut s, &mut o, now, true, false, 2, 200.);
        assert_eq!(s, Sleep::At(after, 0));
    }

    #[test]
    fn notice_once_and_only_by_day() {
        let mut o = opts();
        let today = at("2026-12-09 23:30").date();
        for (d, late) in [(1, 40), (2, 45), (3, 50)] {
            record(&mut o.sleep_log, today - Span::days(d), late);
        }
        assert!(notice(&mut o, at("2026-12-09 03:00")).is_none());
        assert!(notice(&mut o, at("2026-12-09 12:00")).is_some());
        assert!(notice(&mut o, at("2026-12-09 12:01")).is_none());
    }

    #[test]
    fn suggests_after_three_late_nights() {
        let mut o = opts();
        let today = at("2026-12-09 23:30").date();
        for (d, late) in [(1, 40), (2, 45), (3, 50)] {
            record(&mut o.sleep_log, today - Span::days(d), late);
        }
        assert_eq!(suggest(&o, today, false), Some(45));
        assert_eq!(suggest(&o, today, true), None);
        forget(&mut o, false);
        assert_eq!(suggest(&o, today, false), None);
    }
}
