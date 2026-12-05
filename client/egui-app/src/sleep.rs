//! Sleep timer: pauses playback after a delay or when the current song ends. Client-only.

use std::time::{Duration, Instant};

#[derive(Clone, Default, PartialEq)]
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

    /// Pushes a timed deadline 10 minutes out; it no longer matches a preset.
    pub fn extend(&mut self) {
        if let Sleep::At(t, m) = self {
            *t += Duration::from_secs(600);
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
            Sleep::EndOfSong(..) => Some("after this song".into()),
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
