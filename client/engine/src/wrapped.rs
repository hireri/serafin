//! Serafin Wrapped's playlists, worked out from the play log each time they are asked for. Ids `wrapped:<kind>:<year>`;
//! nothing to edit. Wrapped's overview offers them, and keeping one makes an ordinary playlist of it.

use crate::playlog::{dedup, Entry};
use crate::{namespace as ns, own, Engine};
use chrono::{Datelike, NaiveDate, TimeZone, Timelike};
use serafin_sources::{Item, ItemKind, Track};
use std::collections::{BTreeMap, HashMap};

const SIZE: usize = 100;

/// Kind, title, and how many different songs it takes.
const KINDS: [(&str, &str, usize); 5] = [("top", "Your top songs", 20), ("artist", "Mostly", 10), ("night", "After midnight", 15), ("once", "Played only once", 20), ("party", "Played together", 10)];

pub(crate) fn is(id: &str) -> bool {
    id.starts_with("wrapped:")
}

/// The same song from any source: first artist and title, made plain. Falls back to the id when the title is empty.
pub fn song_key(id: &str, title: &str, artist: Option<&str>) -> String {
    let title = plain(title);
    if title.is_empty() {
        return id.into();
    }
    format!("{}\u{0}{title}", artist.map_or(String::new(), plain))
}

/// Lowercased letters and digits of `s`, without credits and edition tags in brackets or after a dash, so the same song
/// matches across sources ("Song (feat. X)" on YouTube, "Song - Remastered 2011" on Spotify).
pub fn plain(s: &str) -> String {
    const TAGS: [&str; 12] = ["feat", "ft.", "with ", "prod", "remaster", "version", "edit", "official", "video", "audio", "lyric", "mv"];
    let lower = s.to_lowercase();
    let mut out = String::new();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find(['(', '[', '（', '【']) {
        out.push_str(&rest[..i]);
        let close = rest[i..].find([')', ']', '）', '】']).map_or(rest.len(), |j| i + j + rest[i + j..].chars().next().map_or(1, char::len_utf8));
        let inner = &rest[i..close];
        if !TAGS.iter().any(|t| inner.contains(t)) {
            out.push_str(inner);
        }
        rest = &rest[close..];
    }
    out.push_str(rest);
    if let Some(i) = out.find(" - ").filter(|&i| TAGS.iter().any(|t| out[i..].contains(t))) {
        out.truncate(i);
    }
    out.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Most played first, each song once, as the variant played most; ties go to the later one.
fn ranked<'a>(plays: impl Iterator<Item = &'a Entry>, once: bool) -> Vec<Track> {
    // Per song, per variant: plays, last play, and the track as logged then.
    let mut songs: HashMap<String, HashMap<&str, (usize, u64, &Track)>> = HashMap::new();
    for e in plays {
        let t = &e.track;
        let v = songs.entry(song_key(&t.id, &t.title, t.artists.first().map(String::as_str))).or_default().entry(&t.id).or_insert((0, 0, t));
        v.0 += 1;
        if e.at >= v.1 {
            (v.1, v.2) = (e.at, t);
        }
    }
    let mut all: Vec<_> = songs
        .into_values()
        .filter_map(|v| {
            let total: usize = v.values().map(|x| x.0).sum();
            let last = v.values().map(|x| x.1).max()?;
            (!once || total == 1).then_some(())?;
            Some((total, last, v.into_values().max_by_key(|x| (x.0, x.1))?.2))
        })
        .collect();
    all.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)).then_with(|| a.2.id.cmp(&b.2.id)));
    all.into_iter().take(SIZE).map(|x| x.2.clone()).collect()
}

/// The playlists there are on `today`, newest year first: past years always, the current one only in December.
fn lists(plays: &[Entry], today: NaiveDate) -> Vec<(Item, Vec<Track>)> {
    let mut years: BTreeMap<i32, Vec<&Entry>> = BTreeMap::new();
    for e in plays {
        if let Some(at) = chrono::Local.timestamp_millis_opt(e.at as i64).single() {
            years.entry(at.year()).or_default().push(e);
        }
    }
    let mut out = vec![];
    for (year, plays) in years.into_iter().rev().filter(|(y, _)| *y < today.year() || (*y == today.year() && today.month() == 12)) {
        let artist = |e: &Entry| e.track.artists.first().map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        plays.iter().filter_map(|e| artist(e)).for_each(|a| *by.entry(a).or_default() += 1);
        let most = by.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|a| a.0);
        for (kind, title, least) in KINDS {
            let tracks = ranked(
                plays.iter().copied().filter(|e| match kind {
                    "party" => e.party,
                    "night" => chrono::Local.timestamp_millis_opt(e.at as i64).single().is_some_and(|t| t.hour() < 6),
                    "artist" => most.is_some() && artist(e) == most,
                    _ => true,
                }),
                kind == "once",
            );
            if tracks.len() >= least {
                let title = if kind == "artist" { format!("{title} {}", most.as_deref().unwrap_or_default()) } else { title.to_string() };
                let item = Item { id: format!("wrapped:{kind}:{year}"), kind: ItemKind::Playlist, title: format!("{title} {year}"), source: Some(own::SOURCE.into()), subtitle: Some(format!("{} songs", tracks.len())), ..Default::default() };
                out.push((item, tracks));
            }
        }
    }
    out
}

impl Engine {
    /// The play log as the app sees it.
    pub(crate) fn logged_plays(&self) -> crate::Result<Vec<Entry>> {
        let known: Vec<_> = self.registry.configs()?.into_iter().map(|c| (c.id, c.kind)).collect();
        let mut plays = self.plays.all();
        plays.iter_mut().for_each(|p| ns::adopt(&mut p.track, &known));
        Ok(dedup(plays))
    }

    pub(crate) fn wrapped(&self) -> crate::Result<Vec<(Item, Vec<Track>)>> {
        Ok(lists(&self.logged_plays()?, chrono::Local::now().date_naive()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(day: (i32, u32), id: &str, title: &str, party: bool) -> Entry {
        let at = chrono::Local.with_ymd_and_hms(day.0, day.1, 15, 12, 0, 0).unwrap().timestamp_millis() as u64;
        Entry { at, track: Track { id: id.into(), title: title.into(), artists: vec!["A".into()], source: "yt".into(), ..Default::default() }, dev: None, party }
    }

    fn songs(n: usize, year: i32, party: bool) -> Vec<Entry> {
        (0..n).map(|i| play((year, 3), &format!("s{i}"), &format!("Song {i}"), party)).collect()
    }

    /// Every song here is by one artist at noon, so those lists come along: only these two kinds are looked at.
    fn ids(l: &[(Item, Vec<Track>)]) -> Vec<&str> {
        l.iter().map(|l| l.0.id.as_str()).filter(|i| i.contains(":top:") || i.contains(":party:")).collect()
    }

    #[test]
    fn the_other_kinds_take_what_they_say() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let mut plays = songs(25, 2026, false);
        plays.push(play((2026, 4), "s3", "Song 3", false));
        for i in 0..15 {
            let mut e = play((2026, 5), &format!("n{i}"), &format!("Night {i}"), false);
            e.at -= 9 * 3_600_000;
            e.track.artists = vec!["B".into()];
            plays.extend([e.clone(), Entry { at: e.at + 60_000, ..e }]);
        }
        let got = lists(&plays, today);
        let of = |kind: &str| got.iter().find(|l| l.0.id == format!("wrapped:{kind}:2026")).map(|l| (l.0.title.as_str(), l.1.len()));
        assert_eq!(of("night"), Some(("After midnight 2026", 15)));
        assert_eq!(of("once"), Some(("Played only once 2026", 24)));
        assert_eq!(of("artist"), Some(("Mostly B 2026", 15)));
    }

    #[test]
    fn top_songs_are_one_year_merged_and_most_played_first() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let mut plays = songs(19, 2026, false);
        assert!(ids(&lists(&plays, today)).is_empty());
        // The 20th song, three times over two sources; the one played twice is the one kept.
        plays.extend([play((2026, 4), "sp", "Hit - Remastered 2011", false), play((2026, 5), "yt", "Hit", false), play((2026, 6), "yt", "Hit", false)]);
        // Neighbouring years don't count.
        plays.extend([play((2025, 12), "old", "Old", false), play((2027, 1), "s0", "Song 0", false), play((2027, 1), "s0", "Song 0", false)]);
        plays.push(play((2026, 7), "s3", "Song 3", false));
        let got = lists(&plays, today);
        assert_eq!(ids(&got), ["wrapped:top:2026"]);
        let t: Vec<&str> = got[0].1.iter().map(|t| t.id.as_str()).collect();
        assert_eq!((t.len(), &t[..2]), (20, &["yt", "s3"][..]));
        assert_eq!(lists(&songs(150, 2026, false), today)[0].1.len(), 100);
        // The current year only in December.
        let mut now = songs(20, 2027, false);
        assert!(lists(&now, today).is_empty());
        now.extend(songs(20, 2026, false));
        assert_eq!(ids(&lists(&now, NaiveDate::from_ymd_opt(2027, 12, 1).unwrap())), ["wrapped:top:2027", "wrapped:top:2026"]);
    }

    #[test]
    fn party_list_takes_party_plays_only_and_ten_of_them() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let mut plays = songs(30, 2026, false);
        plays.extend((0..9).map(|i| play((2026, 3), &format!("p{i}"), &format!("Party {i}"), true)));
        assert_eq!(ids(&lists(&plays, today)), ["wrapped:top:2026"]);
        plays.push(play((2026, 3), "p9", "Party 9", true));
        let got = lists(&plays, today);
        assert_eq!(ids(&got), ["wrapped:top:2026", "wrapped:party:2026"]);
        assert!(got.iter().find(|l| l.0.id.contains("party")).unwrap().1.iter().all(|t| t.id.starts_with('p')));
    }

    #[test]
    fn a_wrapped_playlist_opens_and_cannot_be_changed() {
        let dir = std::env::temp_dir().join(format!("serafin-wrapped-{}", std::process::id()));
        let java = crate::Java { call: Box::new(|_, _, _| Err("none".into())), running: Box::new(|| false), web: None };
        let engine = Engine::new(dir.clone(), "none".into(), java);
        let year = chrono::Local::now().year() - 1;
        engine.plays.import(songs(20, year, false)).unwrap();
        let null = serde_json::Value::Null;
        let path = format!("/music/playlist/wrapped%3Atop%3A{year}");
        assert_eq!(engine.call("GET", &path, &null).unwrap()["tracks"].as_array().unwrap().len(), 20);
        // Offered by the overview, and not in the library by itself.
        let has = |path: &str| engine.call("GET", path, &null).unwrap().as_array().unwrap().iter().any(|i| i["id"] == format!("wrapped:top:{year}"));
        assert!(has("/music/wrapped") && !has("/mix/library/playlists"));
        for (method, rest) in [("PUT", ""), ("DELETE", ""), ("POST", "/add"), ("POST", "/remove"), ("POST", "/order")] {
            let got = engine.call(method, &format!("{path}{rest}"), &serde_json::json!({ "title": "x", "trackIds": ["s0"], "tracks": [] }));
            assert!(got.unwrap_err().contains("can't be changed"), "{method} {rest}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
