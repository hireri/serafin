use super::Query;
use regex::Regex;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};

static CLEANUP: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    const WORDS: &str = "official|video|audio|lyrics|lyric|visualizer|hd|hq|4k|remaster|remix|live|acoustic|version|edit|extended|radio|clean|explicit";
    [
        format!(r"(?i)\s*\(.*?({WORDS}).*?\)"),
        format!(r"(?i)\s*\[.*?({WORDS}).*?\]"),
        r"\s*【.*?】".into(),
        r"\s*\|.*$".into(),
        r"(?i)\s*-\s*(official|video|audio|lyrics|lyric|visualizer).*$".into(),
        r"(?i)\s*\(feat\..*?\)".into(),
        r"(?i)\s*\(ft\..*?\)".into(),
        r"(?i)\s*feat\..*$".into(),
        r"(?i)\s*ft\..*$".into(),
    ]
    .iter()
    .filter_map(|p| Regex::new(p).ok())
    .collect()
});

fn clean_title(title: &str) -> String {
    CLEANUP.iter().fold(title.trim().to_string(), |t, re| re.replace_all(&t, "").into_owned()).trim().to_string()
}

/// The first artist of a list.
fn clean_artist(artist: &str) -> &str {
    let artist = artist.trim();
    let lower = artist.to_ascii_lowercase();
    let seps = [" & ", " and ", ", ", " x ", " feat. ", " feat ", " ft. ", " ft ", " featuring ", " with "];
    seps.iter().find_map(|s| lower.find(s)).map_or(artist, |i| artist[..i].trim())
}

fn search(http: &ureq::Agent, params: &[(&str, &str)]) -> Vec<Value> {
    let mut req = http.get("https://lrclib.net/api/search").timeout(Duration::from_secs(10));
    for (k, v) in params {
        req = req.query(k, v);
    }
    let found: Vec<Value> = req.call().ok().and_then(|r| r.into_json().ok()).unwrap_or_default();
    found.into_iter().filter(|t| t["syncedLyrics"].is_string() || t["plainLyrics"].is_string()).collect()
}

/// Each search is wider than the last; the first with any lyrics wins.
fn tracks(q: &Query, http: &ureq::Agent) -> Vec<Value> {
    let (title, artist) = (clean_title(q.title), clean_artist(q.artist));
    let both = format!("{artist} {title}");
    let mut first = vec![("track_name", title.as_str()), ("artist_name", artist)];
    first.extend(q.album.map(|a| ("album_name", a)));
    let mut tries = vec![first, vec![("track_name", title.as_str())], vec![("q", both.as_str())], vec![("q", title.as_str())]];
    if title != q.title.trim() {
        tries.push(vec![("track_name", q.title.trim()), ("artist_name", q.artist.trim())]);
    }
    tries.iter().map(|p| search(http, p)).find(|r| !r.is_empty()).unwrap_or_default()
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(diagonal + usize::from(x != y));
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let contains = if a.contains(&b) || b.contains(&a) { 0.8 } else { 0.0 };
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    f64::max(contains, 1.0 - distance(&x, &y) as f64 / x.len().max(y.len()) as f64)
}

/// By runtime when it is known (synced first, within 5s), else by name.
fn pick<'a>(tracks: &'a [Value], title: &str, artist: &str, duration: Option<u32>) -> Option<&'a Value> {
    if let Some(d) = duration {
        let off = |t: &Value| (t["duration"].as_f64().unwrap_or(0.0) as i64 - i64::from(d)).abs();
        let closest = |synced: bool| tracks.iter().filter(|t| !synced || t["syncedLyrics"].is_string()).min_by_key(|t| off(t)).filter(|t| off(t) <= 5);
        return closest(true).or_else(|| closest(false));
    }
    let score = |t: &Value| (similarity(title, t["trackName"].as_str().unwrap_or("")) + similarity(artist, t["artistName"].as_str().unwrap_or(""))) / 2.0;
    let ranked = |t: &Value| score(t) + if t["syncedLyrics"].is_string() { 0.1 } else { 0.0 };
    // `rev`, so that the first of equals wins.
    tracks.iter().rev().max_by(|a, b| ranked(a).total_cmp(&ranked(b))).filter(|t| score(t) > 0.6)
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let tracks = tracks(q, http);
    let track = pick(&tracks, &clean_title(q.title), clean_artist(q.artist), q.duration_sec)?;
    track["syncedLyrics"].as_str().or_else(|| track["plainLyrics"].as_str()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_the_right_track() {
        let t = |id, name, secs: f64, synced: Option<&str>| json!({"id": id, "trackName": name, "artistName": "Band", "duration": secs, "syncedLyrics": synced, "plainLyrics": "x"});
        let found = [t(1, "Other", 200.0, None), t(2, "Song", 204.0, Some("s")), t(3, "Song", 230.0, Some("s"))];
        let id = |d| pick(&found, "Song", "Band", d).map(|t| t["id"].as_i64().unwrap());
        assert_eq!(id(Some(200)), Some(2), "synced beats a closer plain one");
        assert_eq!(id(Some(100)), None);
        assert_eq!(id(None), Some(2), "first of the equally named synced ones");
        assert!(pick(&found, "Nothing alike", "Nobody", None).is_none());
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_title("Song (Official Video) | Label"), "Song");
        assert_eq!(clean_artist("Ärtist FEAT. Other"), "Ärtist");
    }
}
