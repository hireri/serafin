//! What the play log says about one year, and the sentences that say it. A page without enough behind it is `None`,
//! so the recap never has to pad one.

use crate::data::{song_key, Log, Track};
use chrono::{Datelike, Days, NaiveDate, NaiveDateTime, Timelike};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) struct Song {
    pub track: Track,
    pub plays: usize,
}

/// A page's two texts, ready to lay out.
pub(crate) struct Say {
    pub head: String,
    pub body: String,
}

pub(crate) struct Facts {
    pub year: i32,
    pub total: usize,
    pub hours_all: f32,
    pub hours: [usize; 24],
    /// At most 5.
    pub top: Vec<Song>,
    /// At most 5.
    pub artists: Vec<(String, usize)>,
    pub day: Option<Day>,
    pub time: Say,
    pub both: Option<Both>,
    pub quiz: Option<Vec<Song>>,
    pub began: Option<Began>,
    pub fates: Option<Fates>,
    pub back: Option<Back>,
    pub gap: Option<Gap>,
    pub late: Option<Late>,
    pub week: Option<Week>,
    pub kind: Kind,
    pub more: More,
}

/// What no page is about, for the end of the overview.
pub(crate) struct More {
    /// Plays on every day of the year, and how many days had any.
    pub days: Vec<usize>,
    pub active: usize,
    /// The most days in a row, and the first of them.
    pub streak: (usize, NaiveDate),
    /// Most played from midnight, 6, 12 and 18 o'clock on.
    pub parts: [Option<Song>; 4],
    pub songs: usize,
    pub artists: usize,
    /// One song, most often on one day.
    pub spree: Option<(Song, NaiveDate)>,
    /// Without a break of half an hour: minutes, and the day it began.
    pub sitting: (usize, NaiveDate),
    /// At most 5, each with one of its songs.
    pub albums: Vec<(Track, String, usize)>,
}

pub(crate) struct Day {
    pub say: Say,
    pub date: NaiveDate,
    pub plays: usize,
    /// Plays on each day of the best day's month, from the first to the last logged one.
    pub rays: Vec<usize>,
    /// The best day in `rays`.
    pub at: usize,
    /// Most played that day.
    pub song: Song,
}

pub(crate) struct Both {
    pub say: Say,
    /// The two sources with the most plays, by display name.
    pub a: (String, usize),
    pub b: (String, usize),
    /// Up to 6 heard on both, most played first.
    pub songs: Vec<Track>,
}

pub(crate) struct Began {
    pub say: Say,
    pub song: Song,
    /// Plays per day from the first play on, at most 30 days.
    pub days: Vec<usize>,
    pub peak: usize,
}

pub(crate) struct Fate {
    pub say: Say,
    pub song: Song,
    /// 0..=1
    pub bars: Vec<f32>,
}

pub(crate) struct Fates {
    /// 13 bars.
    pub burned: Fate,
    /// 10 bars.
    pub stayed: Fate,
    /// The tallest bar of `stayed`.
    pub peak: usize,
}

pub(crate) struct Back {
    pub say: Say,
    /// The artist's most played one, for its cover.
    pub song: Song,
}

pub(crate) struct Gap {
    /// The head may hold a line break.
    pub say: Say,
    /// Ended the silence.
    pub song: Song,
}

pub(crate) struct Late {
    pub say: Say,
}

pub(crate) struct Week {
    pub say: Say,
    /// Monday first.
    pub avg: [f32; 7],
    pub songs: [Option<Song>; 7],
}

pub(crate) struct Kind {
    pub name: String,
    pub body: String,
}

impl Facts {
    /// `None` under 30 plays in that local year.
    pub fn new(log: &Log, year: i32) -> Option<Facts> {
        use chrono::TimeZone;
        let plays: Vec<At> = log.0.iter().filter_map(|p| chrono::Local.timestamp_millis_opt(p.at).single().map(|t| (p.at, t.naive_local(), &p.track))).collect();
        build(&plays, year)
    }
}

/// The year a recap opened today is about: this one in December, otherwise the one before.
pub(crate) fn year_of(today: NaiveDate) -> i32 {
    today.year() - i32::from(today.month() != 12)
}

/// A play: epoch milliseconds (for how long apart), local time (for what day and hour it was), the song.
type At<'a> = (i64, NaiveDateTime, &'a Track);

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// 2047 as "2,047".
fn num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn count(n: usize, one: &str) -> String {
    format!("{} {one}{}", num(n), if n == 1 { "" } else { "s" })
}

/// Small numbers read better as words.
fn word(n: usize) -> String {
    const W: [&str; 11] = ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    W.get(n).map_or_else(|| num(n), |w| w.to_string())
}

fn capital(s: String) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn ordinal(n: u32) -> String {
    let th = match (n % 10, n % 100) { (_, 11..=13) => "th", (1, _) => "st", (2, _) => "nd", (3, _) => "rd", _ => "th" };
    format!("{n}{th}")
}

fn date(d: NaiveDate) -> String {
    d.format("%B %-d").to_string()
}

/// "4:06 in the morning", "11:04 pm".
fn clock(t: NaiveDateTime) -> String {
    let (h, m) = (t.hour(), t.minute());
    match h {
        0 => format!("12:{m:02} at night"),
        1..=11 => format!("{h}:{m:02} in the morning"),
        _ => format!("{}:{m:02}\u{a0}pm", if h == 12 { 12 } else { h - 12 }),
    }
}

fn hour_name(h: usize) -> String {
    match h % 24 {
        0 => "midnight".into(),
        12 => "noon".into(),
        h if h < 12 => format!("{h}\u{a0}am"),
        h => format!("{}\u{a0}pm", h - 12),
    }
}

/// A title as a sentence says it: without the bracketed credits and edition tags.
fn short(title: &str) -> &str {
    let cut = title.find(['(', '[', '（', '【']).map_or(title, |i| title[..i].trim_end());
    if cut.is_empty() { title } else { cut }
}

fn source_name(id: &str) -> String {
    match id {
        "yt" => "YouTube Music".into(),
        "soundcloud" => "SoundCloud".into(),
        "local" => "Local files".into(),
        // A server's id is its kind and a random tail.
        _ => capital(id.split('-').next().unwrap_or(id).to_string()),
    }
}

/// Plays over `n` equal slices of `from..to`, scaled so the tallest is 1.
fn slices(times: impl Iterator<Item = NaiveDateTime>, from: NaiveDate, to: NaiveDate, n: usize) -> Vec<f32> {
    let secs = |t: NaiveDateTime| t.and_utc().timestamp();
    let start = secs(from.and_time(Default::default()));
    let len = (secs(to.and_time(Default::default())) - start).max(1);
    let mut v = vec![0.0f32; n];
    for t in times {
        let i = (secs(t) - start) * n as i64 / len;
        v[(i.max(0) as usize).min(n - 1)] += 1.0;
    }
    let max = v.iter().copied().fold(1.0, f32::max);
    v.iter_mut().for_each(|x| *x /= max);
    v
}

/// Index of the first of the largest values.
fn peak<T: PartialOrd>(v: &[T]) -> usize {
    (1..v.len()).fold(0, |best, i| if v[i] > v[best] { i } else { best })
}

/// `all` oldest first, every year of it: whether a song is new this year depends on the ones before.
fn build(all: &[At], year: i32) -> Option<Facts> {
    let plays: Vec<At> = all.iter().filter(|p| p.1.year() == year).copied().collect();
    let total = plays.len();
    if total < 30 {
        return None;
    }
    let first_day = plays.iter().map(|p| p.1.date()).min()?;
    let last_day = plays.iter().map(|p| p.1.date()).max()?;
    let (log_start, log_end) = (plays[0].0, plays[total - 1].0);

    // Songs, most played first; `sid` is each play's rank among them, `by_song` each song's plays in order.
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut found: Vec<(String, &Track, Vec<usize>)> = vec![];
    for (i, p) in plays.iter().enumerate() {
        let key = song_key(p.2);
        let s = *ids.entry(key.clone()).or_insert_with(|| {
            found.push((key, p.2, vec![]));
            found.len() - 1
        });
        if found[s].1.thumbnail.is_none() {
            found[s].1 = p.2;
        }
        found[s].2.push(i);
    }
    found.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then_with(|| a.1.title.cmp(&b.1.title)).then_with(|| a.0.cmp(&b.0)));
    let mut sid = vec![0; total];
    for (rank, s) in found.iter().enumerate() {
        s.2.iter().for_each(|&i| sid[i] = rank);
    }
    let n_songs = found.len();
    let song = |r: usize| Song { track: found[r].1.clone(), plays: found[r].2.len() };
    let title = |r: usize| short(&found[r].1.title);
    // The most played song among some plays, and how often it is among them.
    let most = |of: &mut dyn Iterator<Item = usize>| -> Option<(usize, usize)> {
        let mut c: BTreeMap<usize, usize> = BTreeMap::new();
        of.for_each(|i| *c.entry(sid[i]).or_default() += 1);
        c.into_iter().fold(None, |best, (r, n)| if best.is_none_or(|(_, m)| n > m) { Some((r, n)) } else { best })
    };

    let mut hours = [0usize; 24];
    let mut dates: BTreeMap<NaiveDate, usize> = BTreeMap::new();
    let mut artists: HashMap<String, (&str, Vec<usize>)> = HashMap::new();
    let mut secs = 0u64;
    for (i, p) in plays.iter().enumerate() {
        hours[p.1.hour() as usize] += 1;
        *dates.entry(p.1.date()).or_default() += 1;
        secs += u64::from(p.2.duration_sec.unwrap_or(210));
        for a in p.2.artists.iter().filter(|a| !a.trim().is_empty()) {
            let e = artists.entry(a.trim().to_lowercase()).or_insert((a.trim(), vec![]));
            if e.1.last() != Some(&i) {
                e.1.push(i);
            }
        }
    }
    let night: usize = hours[..6].iter().sum();
    let mut by_artist: Vec<(&str, Vec<usize>)> = artists.into_values().collect();
    by_artist.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));

    let day = (dates.len() >= 5).then(|| {
        // The earliest of the best.
        let (&best, &n) = dates.iter().rev().max_by_key(|d| *d.1).unwrap_or((&first_day, &0));
        let month: Vec<(&NaiveDate, &usize)> = dates.iter().filter(|d| d.0.month() == best.month()).collect();
        let (from, to) = (*month[0].0, *month[month.len() - 1].0);
        let rays: Vec<usize> = from.iter_days().take_while(|d| *d <= to).map(|d| dates.get(&d).copied().unwrap_or(0)).collect();
        let (top, of_top) = most(&mut (0..total).filter(|&i| plays[i].1.date() == best)).unwrap_or((0, 0));
        let mut body = count(n, "play");
        if of_top == n {
            body += &format!(", all of them {}.", title(top));
        } else if of_top > 1 {
            body += &format!(", {} of them {}.", num(of_top), title(top));
        } else {
            body += ".";
        }
        let second = month.iter().rev().filter(|d| *d.0 != best).max_by_key(|d| *d.1);
        if let Some((d, &m)) = second {
            let th = ordinal(d.day());
            body += &if m == n { format!(" The {th} had just as many.") } else { format!(" The {th} was next with {}.", num(m)) };
        }
        body += " Each ray is a day.";
        let say = Say { head: format!("{} was your biggest day.", date(best)), body };
        Day { say, date: best, plays: n, at: (best - from).num_days() as usize, rays, song: song(top) }
    });

    let hours_all = secs as f32 / 3600.0;
    let time = {
        let h = hours_all.round() as usize;
        let over = format!("{}, {}.", count(total, "play"), count(n_songs, "song"));
        let (d, r) = (h / 24, h % 24);
        let days = format!("{} day{}", word(d), if d == 1 { "" } else { "s" });
        let body = if d == 0 {
            over
        } else if r == 0 {
            format!("That’s {days}. {over}")
        } else {
            format!("That’s {days} and {} hour{}. {over}", word(r), if r == 1 { "" } else { "s" })
        };
        Say { head: format!("{} of music.", count(h, "hour")), body }
    };

    let both = (|| {
        let src = |i: usize| match plays[i].2.source.as_str() { "youtube" => "yt", s => s };
        let mut c: BTreeMap<&str, usize> = BTreeMap::new();
        (0..total).for_each(|i| *c.entry(src(i)).or_default() += 1);
        let mut c: Vec<(&str, usize)> = c.into_iter().collect();
        c.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let (&(a, an), &(b, bn)) = (c.first()?, c.get(1)?);
        let shared: Vec<&Track> = found.iter().filter(|s| [a, b].iter().all(|x| s.2.iter().any(|&i| src(i) == *x))).map(|s| s.1).collect();
        if bn < 20 || shared.len() < 3 {
            return None;
        }
        let (a, b) = ((source_name(a), an), (source_name(b), bn));
        let say = Say { head: format!("You play {} songs on both.", num(shared.len())), body: format!("{} on {} and {} on {}.", count(an, "play"), a.0, num(bn), b.0) };
        Some(Both { say, a, b, songs: shared.into_iter().take(6).cloned().collect() })
    })();

    // Only songs played less than the first make fair wrong answers.
    let others: Vec<usize> = (1..n_songs.min(6)).filter(|&r| found[r].2.len() < found[0].2.len()).collect();
    let quiz = (others.len() >= 3).then(|| {
        // Positions in `others`; 3 stands for the answer. Fixed, so it is the same quiz every time it is opened.
        let order: [usize; 4] = match others.len() {
            3 => [1, 0, 3, 2],
            4 => [3, 1, 0, 4],
            _ => [3, 1, 5, 4],
        };
        let answer = match others.len() { 3 => 3, 4 => 4, _ => 5 };
        order.iter().map(|&k| song(if k == answer { 0 } else { others[k] })).collect()
    });

    let began = (|| {
        let (key, _, at) = found.first()?;
        let first = plays[at[0]].1;
        let len = (((last_day - first.date()).num_days() + 1) as usize).min(30);
        let mut days = vec![0; len];
        for &i in at {
            if let Some(d) = days.get_mut((plays[i].1.date() - first.date()).num_days() as usize) {
                *d += 1;
            }
        }
        if at.len() < 5 || days.iter().filter(|&&n| n > 0).count() < 2 {
            return None;
        }
        let best = peak(&days);
        let n = days[best];
        // A song already there when the log starts was not necessarily found then.
        let new = first.date() != all[0].1.date() && !all.iter().take_while(|p| p.1.year() < year).any(|p| song_key(p.2) == *key);
        let found_at = format!("First {} on {} at {}.", if new { "played" } else { "logged" }, date(first.date()), clock(first));
        let times = match n { 1 => "once".into(), 2 => "twice".into(), n => format!("{} times", num(n)) };
        let (head, body) = if n < 2 {
            let used = days.iter().filter(|&&n| n > 0).count();
            (format!("You kept coming back to {}.", title(0)), format!("{found_at} {} since, on {used} different days.", count(at.len() - 1, "play")))
        } else if best == 0 {
            (format!("You liked {} right away.", title(0)), format!("{found_at} You played it {times} that day."))
        } else {
            let d = first.date() + Days::new(best as u64);
            let on = if d.month() == first.month() { format!("the {}", ordinal(d.day())) } else { date(d) };
            let took = if best == 1 { "a day".into() } else { format!("{} days", word(best)) };
            (format!("{} took {took} to click.", title(0)), format!("{found_at} You played it {times} on {on}."))
        };
        Some(Began { say: Say { head, body }, song: song(0), days, peak: best })
    })();

    let fates = (|| {
        let span = |r: usize| (plays[found[r].2[0]].0, plays[found[r].2[found[r].2.len() - 1]].0);
        // `found` is most played first, so the first that fits is the one.
        let heard = || (0..n_songs).take_while(|&r| found[r].2.len() >= 8);
        let burned = heard().find(|&r| {
            let (a, z) = span(r);
            let early = found[r].2.iter().filter(|&&i| plays[i].0 <= a + (log_end - a) / 2).count();
            log_end - z >= (log_end - a) / 3 && early * 2 > found[r].2.len()
        })?;
        let stayed = heard().find(|&r| {
            let (a, z) = span(r);
            r != burned && a >= log_start + (log_end - log_start) / 2 && log_end - z <= 7 * DAY
        })?;
        let times = |r: usize| found[r].2.iter().map(|&i| plays[i].1);
        let first = |r: usize| plays[found[r].2[0]].1.date();

        let from = first(burned);
        let lived = (plays[found[burned].2[found[burned].2.len() - 1]].1.date() - from).num_days() as usize + 1;
        let over = if lived == 1 { "a day".into() } else { format!("{} days", num(lived)) };
        let burned = Fate {
            say: Say { head: format!("You wore out {}.", title(burned)), body: format!("{} in {over}, then none.", count(found[burned].2.len(), "play")) },
            song: song(burned),
            bars: slices(times(burned), from, from + Days::new(lived.max(13) as u64), 13),
        };

        let end = last_day + Days::new(1);
        let since = first(stayed);
        let used: HashSet<NaiveDate> = times(stayed).map(|t| t.date()).collect();
        let body = if used.len() as i64 * 2 >= (end - since).num_days() {
            format!("First played on {}, and on most days since.", date(since))
        } else {
            format!("First played on {}. {} since.", date(since), count(found[stayed].2.len(), "play"))
        };
        let bars = slices(times(stayed), since.min(end - Days::new(10)), end, 10);
        let peak = peak(&bars);
        let stayed = Fate { say: Say { head: format!("{} stuck around.", title(stayed)), body }, song: song(stayed), bars };
        Some(Fates { burned, stayed, peak })
    })();

    let back = (|| {
        // Of every artist's pauses, the longest that had enough on both sides.
        let mut best: Option<(i64, usize, usize)> = None;
        for (a, (_, at)) in by_artist.iter().enumerate() {
            for i in 8..at.len().saturating_sub(4) {
                let pause = plays[at[i]].0 - plays[at[i - 1]].0;
                if pause >= 7 * DAY && best.is_none_or(|b| pause > b.0) {
                    best = Some((pause, a, at.len() - i));
                }
            }
        }
        let (pause, a, since) = best?;
        let (name, at) = &by_artist[a];
        let (top, _) = most(&mut at.iter().copied())?;
        let say = Say { head: format!("You went back to {name}."), body: format!("{} without a play, then {}.", count((pause / DAY) as usize, "day"), num(since)) };
        Some(Back { say, song: song(top) })
    })();

    let gap = (total >= 200).then(|| {
        let i = (1..total).rev().max_by_key(|&i| plays[i].0 - plays[i - 1].0)?;
        let mins = ((plays[i].0 - plays[i - 1].0) / 60_000) as usize;
        if mins < 12 * 60 {
            return None;
        }
        let (h, m) = (mins / 60, mins % 60);
        let long = if h >= 72 {
            count(h / 24, "day")
        } else if m == 0 {
            count(h, "hour")
        } else {
            format!("{} and {}", count(h, "hour"), count(m, "minute"))
        };
        let t = plays[i].1;
        let say = Say { head: format!("{long}\nwithout a song."), body: format!("{} ended it on {}, at {}.", title(sid[i]), date(t.date()), clock(t)) };
        Some(Gap { say, song: song(sid[i]) })
    })
    .flatten();

    let late_n: usize = hours[2..5].iter().sum();
    let late = (late_n >= 20).then(|| {
        let mut body = format!("{} plays between 2 and 5 in the morning.", num(late_n));
        // The longest run of hours without a play, which may go round midnight.
        let (len, from) = (0..24).map(|s| ((0..24).take_while(|k| hours[(s + k) % 24] == 0).count(), s)).max_by_key(|r| (r.0, 24 - r.1)).unwrap_or((0, 0));
        if len >= 4 {
            body += &format!(" None between {} and {}.", hour_name(from), hour_name(from + len));
        }
        Late { say: Say { head: "You listen at 3\u{a0}am.".into(), body } }
    });

    let week = (dates.len() >= 14).then(|| {
        const NAMES: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        let weekday = |d: NaiveDate| d.weekday().num_days_from_monday() as usize;
        let (mut n, mut of) = ([0usize; 7], [0usize; 7]);
        first_day.iter_days().take_while(|d| *d <= last_day).for_each(|d| of[weekday(d)] += 1);
        dates.iter().for_each(|(d, c)| n[weekday(*d)] += c);
        let avg: [f32; 7] = std::array::from_fn(|i| n[i] as f32 / of[i].max(1) as f32);
        let best = peak(&avg);
        let songs = std::array::from_fn(|w| most(&mut (0..total).filter(|&i| weekday(plays[i].1.date()) == w)).map(|(r, _)| song(r)));
        let rounded = (avg[best].round() as usize).max(1);
        let lead = match (0..7).find(|&i| i != best && avg[i] == avg[best]) {
            Some(i) => format!("the same as on a {}", NAMES[i]),
            None => "more than on any other day".into(),
        };
        let body = format!("About {} on a typical one, {lead}. Each cover is that day’s top song.", count(rounded, "play"));
        Week { say: Say { head: format!("{} is your music day.", NAMES[best]), body }, avg, songs }
    });

    let kind = {
        let share = |n: usize, of: usize| n as f32 / of as f32;
        let once = found.iter().filter(|s| s.2.len() == 1).count();
        let early: usize = hours[5..9].iter().sum();
        let weekend = plays.iter().filter(|p| p.1.weekday().num_days_from_monday() >= 5).count();
        let top5: usize = found.iter().take(5).map(|s| s.2.len()).sum();
        let songs = count(n_songs, "song");
        let at_night = format!("{} between midnight and 6", count(night, "play"));
        let (name, body) = if share(night, total) >= 0.2 && share(once, n_songs) >= 0.5 {
            ("Night digger", format!("{songs}, most of them played just once, and {at_night}."))
        } else if share(night, total) >= 0.3 {
            ("Night owl", format!("{at_night}, out of {}.", num(total)))
        } else if share(early, total) >= 0.25 {
            ("Early bird", format!("{} between 5 and 9 in the morning, out of {}.", count(early, "play"), num(total)))
        } else if share(top5, total) >= 0.25 {
            ("Loyalist", format!("Your top five songs made up {} of {}.", num(top5), count(total, "play")))
        } else if share(once, n_songs) >= 0.6 {
            ("Digger", format!("{songs}, {} of them played just once.", num(once)))
        } else if share(weekend, total) >= 0.45 {
            ("Weekender", format!("{} of your {} were at the weekend.", num(weekend), count(total, "play")))
        } else {
            ("All-rounder", format!("{songs} over {}, with no favourite hour or day.", count(total, "play")))
        };
        Kind { name: name.into(), body }
    };

    let more = {
        let jan = NaiveDate::from_ymd_opt(year, 1, 1)?;
        let days: Vec<usize> = jan.iter_days().take_while(|d| d.year() == year).map(|d| dates.get(&d).copied().unwrap_or(0)).collect();
        let (mut streak, mut run) = ((0, jan), 0);
        for (i, &n) in days.iter().enumerate() {
            run = if n > 0 { run + 1 } else { 0 };
            if run > streak.0 {
                streak = (run, jan + Days::new((i + 1 - run) as u64));
            }
        }
        let parts = [0, 1, 2, 3].map(|q| most(&mut (0..total).filter(|&i| plays[i].1.hour() / 6 == q)).map(|(r, n)| Song { track: found[r].1.clone(), plays: n }));
        let mut each: BTreeMap<(usize, NaiveDate), usize> = BTreeMap::new();
        (0..total).for_each(|i| *each.entry((sid[i], plays[i].1.date())).or_default() += 1);
        let spree = each.into_iter().fold(None, |best: Option<((usize, NaiveDate), usize)>, e| if best.is_none_or(|b| e.1 > b.1) { Some(e) } else { best });
        let spree = spree.filter(|s| s.1 >= 3).map(|((r, d), n)| (Song { track: found[r].1.clone(), plays: n }, d));
        // A play is logged while it runs, so the next one begins about its own length later.
        let long = |i: usize| i64::from(plays[i].2.duration_sec.unwrap_or(210)) * 1000;
        let (mut sitting, mut from) = ((0, first_day), 0);
        for i in 0..total {
            if i > 0 && plays[i].0 - plays[i - 1].0 > long(i - 1) + HOUR / 2 {
                from = i;
            }
            let ms = plays[i].0 - plays[from].0 + long(i);
            if ms > sitting.0 {
                sitting = (ms, plays[from].1.date());
            }
        }
        let mut albums: BTreeMap<String, (usize, &Track, &str)> = BTreeMap::new();
        for p in &plays {
            let Some(a) = p.2.album.as_deref().map(str::trim).filter(|a| !a.is_empty()) else { continue };
            let key = format!("{}\u{0}{}", p.2.artists.first().map_or(String::new(), |a| a.to_lowercase()), a.to_lowercase());
            let e = albums.entry(key).or_insert((0, p.2, a));
            e.0 += 1;
            if e.1.thumbnail.is_none() {
                e.1 = p.2;
            }
        }
        // A single is an album of one song: what is played most is then only the top five again.
        let mut albums: Vec<_> = albums.into_values().filter(|a| song_key(a.1) != found[0].0 || !a.2.eq_ignore_ascii_case(&a.1.title)).collect();
        albums.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(b.2)));
        More {
            active: dates.len(),
            days,
            streak,
            parts,
            songs: n_songs,
            artists: by_artist.len(),
            spree,
            sitting: ((sitting.0 / 60_000) as usize, sitting.1),
            albums: albums.into_iter().filter(|a| a.0 > 1).take(5).map(|a| (a.1.clone(), a.2.to_string(), a.0)).collect(),
        }
    };

    Some(Facts {
        year,
        total,
        hours_all,
        hours,
        top: (0..n_songs.min(5)).map(song).collect(),
        artists: by_artist.iter().take(5).map(|a| (a.0.to_string(), a.1.len())).collect(),
        day,
        time,
        both,
        quiz,
        began,
        fates,
        back,
        gap,
        late,
        week,
        kind,
        more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str) -> Track {
        Track { id: title.into(), title: title.into(), artists: vec![artist.into()], source: "yt".into(), ..Default::default() }
    }

    fn at(m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
    }

    fn run(mut v: Vec<(NaiveDateTime, Track)>) -> Option<Facts> {
        v.sort_by_key(|p| p.0);
        let all: Vec<At> = v.iter().map(|(t, s)| (t.and_utc().timestamp_millis(), *t, s)).collect();
        build(&all, 2026)
    }

    /// "Hit" is found on the 2nd and peaks on the 4th; "Old" has 9 plays, then two quiet weeks, then 5 more.
    fn log() -> Vec<(NaiveDateTime, Track)> {
        let mut v = vec![(at(12, 1, 10, 0), track("Start", "x"))];
        v.push((at(12, 2, 4, 6), track("Hit (feat. y)", "a")));
        v.extend((0..14).map(|i| (at(12, 4, 12, i), track("Hit", "a"))));
        v.extend((0..9).map(|i| (at(12, 3, 13, i), track("Old", "b"))));
        v.extend((0..5).map(|i| (at(12, 20, 23, 4 + i), track("Old", "b"))));
        for (k, name) in ["C", "D", "E", "F", "G"].iter().enumerate() {
            v.extend((0..(7 - k as u32)).map(|i| (at(12, 5, 14 + k as u32, i), track(name, name))));
        }
        v
    }

    #[test]
    fn pages() {
        let f = run(log()).unwrap();
        let day = f.day.unwrap();
        assert_eq!((day.date.day(), day.plays, day.at, day.rays.len()), (5, 25, 4, 20));
        assert_eq!(day.say.body, "25 plays, 7 of them C. The 4th was next with 14. Each ray is a day.");
        let began = f.began.unwrap();
        assert_eq!((began.peak, began.days[0], began.days[2]), (2, 1, 14));
        assert_eq!(began.say.head, "Hit took two days to click.");
        assert_eq!(began.say.body, "First played on December 2 at 4:06 in the morning. You played it 14 times on the 4th.");
        let back = f.back.unwrap();
        assert_eq!(back.say.body, "17 days without a play, then 5.");
        let quiz = f.quiz.unwrap();
        assert_eq!(quiz.len(), 4);
        assert_eq!(quiz.iter().filter(|s| s.plays == f.top[0].plays).count(), 1);
        assert_eq!(f.top[0].plays, 15);
        assert!(f.gap.is_none(), "under 200 plays");
        assert!(f.week.is_none() && f.late.is_none() && f.both.is_none());
    }

    #[test]
    fn gap_and_quiet_hours() {
        let mut v: Vec<_> = (0..200).map(|i| (at(12, 1, 2, i % 60), track(&format!("n{i}"), "n"))).collect();
        v.push((at(12, 10, 23, 4), track("Last", "z")));
        let f = run(v).unwrap();
        let gap = f.gap.unwrap();
        assert_eq!(gap.say.head, "9 days\nwithout a song.");
        assert_eq!(gap.say.body, "Last ended it on December 10, at 11:04\u{a0}pm.");
        assert_eq!(f.late.unwrap().say.body, "200 plays between 2 and 5 in the morning. None between 3\u{a0}am and 11\u{a0}pm.");
        assert_eq!(f.kind.name, "Night digger");
    }

    #[test]
    fn thresholds_and_plurals() {
        assert!(run(log().into_iter().take(29).collect()).is_none());
        let one = run(vec![(at(12, 1, 10, 0), track("a", "a")); 40]).unwrap();
        assert!(one.day.is_none() && one.quiz.is_none() && one.began.is_none() && one.fates.is_none() && one.back.is_none());
        assert_eq!(one.time.head, "2 hours of music.");
        assert_eq!(one.time.body, "40 plays, 1 song.");
        assert_eq!((count(1, "play"), num(2047), ordinal(11), ordinal(22)), ("1 play".into(), "2,047".into(), "11th".into(), "22nd".into()));
        assert_eq!(year_of(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap()), 2026);
        assert_eq!(year_of(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()), 2026);
    }

    #[test]
    #[ignore = "reads your own play log"]
    fn real_log() {
        let path = std::path::Path::new(&std::env::var("HOME").unwrap()).join(".config/serafin/plays.jsonl");
        let plays = std::fs::read_to_string(path).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let f = Facts::new(&Log::load(plays), 2026).expect("30 plays");
        let say = |name: &str, s: &Say| println!("[{name}] {}\n    {}", s.head.replace('\n', " / "), s.body);
        println!("{} plays", f.total);
        f.day.iter().for_each(|p| say("day", &p.say));
        say("time", &f.time);
        f.both.iter().for_each(|p| say("both", &p.say));
        f.quiz.iter().for_each(|q| println!("[quiz] {:?}", q.iter().map(|s| (&s.track.title, s.plays)).collect::<Vec<_>>()));
        f.began.iter().for_each(|p| say("began", &p.say));
        f.fates.iter().for_each(|p| {
            say("burned", &p.burned.say);
            println!("    {:?}", p.burned.bars);
            say("stayed", &p.stayed.say);
            println!("    {:?}", p.stayed.bars);
        });
        f.back.iter().for_each(|p| say("back", &p.say));
        f.gap.iter().for_each(|p| say("gap", &p.say));
        f.late.iter().for_each(|p| say("late", &p.say));
        f.week.iter().for_each(|p| say("week", &p.say));
        println!("[kind] {}\n    {}", f.kind.name, f.kind.body);
        let m = &f.more;
        println!("more: {} days, streak {:?}, {} songs, {} artists, spree {:?}, sitting {:?}", m.active, m.streak, m.songs, m.artists, m.spree.as_ref().map(|s| (&s.0.track.title, s.0.plays, s.1)), m.sitting);
        println!("parts {:?}", m.parts.iter().map(|p| p.as_ref().map(|s| (&s.track.title, s.plays))).collect::<Vec<_>>());
        println!("albums {:?}", m.albums.iter().map(|a| (&a.1, a.2)).collect::<Vec<_>>());
        println!("top {:?}", f.top.iter().map(|s| (&s.track.title, s.plays)).collect::<Vec<_>>());
        println!("artists {:?}", f.artists);
    }
}
