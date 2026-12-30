use super::{betterlyrics, Query};
use regex::Regex;
use serde_json::Value;
use std::io::Read;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

const APP_UA: &str = "Metrolist/Unknown";
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:95.0) Gecko/20100101 Firefox/95.0";

struct Track {
    id: String,
    name: String,
    artist: String,
    duration_sec: Option<i64>,
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let title = clean_title(q.title);
    let both = format!("{title} {}", clean_artist(q.artist));
    let mut queries = vec![both.clone(), title];
    if let Some(album) = q.album.filter(|a| !a.trim().is_empty()) {
        queries.push(format!("{both} {album}"));
    }
    let tracks = queries.iter().map(|term| rank(search(term, http), q)).find(|t| !t.is_empty())?;

    let mut best = (0, None);
    for t in tracks {
        let Some(text) = lyrics_of(&t.id, http) else { continue };
        let quality = quality(&text);
        if quality > best.0 {
            best = (quality, Some(text));
        }
        if best.0 == 3 {
            break;
        }
    }
    best.1
}

fn request(http: &ureq::Agent, url: &str) -> ureq::Request {
    http.get(url).timeout(Duration::from_secs(15)).set("User-Agent", APP_UA)
}

fn page(http: &ureq::Agent, url: &str) -> Option<String> {
    let mut body = String::new();
    // Apple's script is larger than `into_string` allows.
    request(http, url).call().ok()?.into_reader().take(64 << 20).read_to_string(&mut body).ok()?;
    Some(body)
}

/// The web player's own token, read out of its script and kept until Apple refuses it.
fn token(http: &ureq::Agent) -> Option<String> {
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/assets/index~[^/]+\.js").unwrap());
    static JWT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"eyJ[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_=]+").unwrap());
    let mut cached = token_cache();
    if cached.is_none() {
        let home = page(http, "https://beta.music.apple.com")?;
        let script = page(http, &format!("https://beta.music.apple.com{}", SCRIPT.find(&home)?.as_str()))?;
        *cached = Some(JWT.find(&script)?.as_str().to_string());
    }
    cached.clone()
}

fn token_cache() -> MutexGuard<'static, Option<String>> {
    static TOKEN: Mutex<Option<String>> = Mutex::new(None);
    TOKEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn search(term: &str, http: &ureq::Agent) -> Vec<Track> {
    for _ in 0..2 {
        let Some(token) = token(http) else { break };
        let mut req = request(http, "https://amp-api.music.apple.com/v1/catalog/us/search").query("term", term);
        for (k, v) in [("types", "songs"), ("limit", "25"), ("l", "en-US"), ("platform", "web"), ("format[resources]", "map"), ("include[songs]", "artists"), ("extend", "artistUrl")] {
            req = req.query(k, v);
        }
        let req = req
            .set("Authorization", &format!("Bearer {token}"))
            .set("Origin", "https://music.apple.com")
            .set("Referer", "https://music.apple.com/")
            .set("User-Agent", BROWSER_UA)
            .set("Accept", "application/json")
            .set("Accept-Language", "en-US,en;q=0.5")
            .set("x-apple-renewal", "true");
        match req.call() {
            Ok(res) => return res.into_json().map(|v| tracks(&v)).unwrap_or_default(),
            Err(ureq::Error::Status(401, _)) => drop(token_cache().take()),
            Err(_) => break,
        }
    }
    vec![]
}

fn tracks(v: &Value) -> Vec<Track> {
    let songs = v["results"]["songs"]["data"].as_array();
    songs
        .into_iter()
        .flatten()
        .filter_map(|song| {
            let id = song["id"].as_str()?;
            let a = &v["resources"]["songs"][id]["attributes"];
            Some(Track {
                id: id.to_string(),
                name: a["name"].as_str()?.to_string(),
                artist: a["artistName"].as_str()?.to_string(),
                duration_sec: a["durationInMillis"].as_i64().map(|ms| ms / 1000),
            })
        })
        .collect()
}

fn clean_title(title: &str) -> String {
    static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        let noise = "official|video|audio|lyrics|lyric|visualizer|hd|hq|4k|remaster|remix|live|acoustic|version|edit|extended|radio|clean|explicit";
        [
            format!(r"(?i)\s*\(.*?({noise}).*?\)"),
            format!(r"(?i)\s*\[.*?({noise}).*?\]"),
            r"\s*【.*?】".into(),
            r"\s*\|.*$".into(),
            r"(?i)\s*-\s*(official|video|audio|lyrics|lyric|visualizer).*$".into(),
            r"(?i)\s*\(feat\..*?\)".into(),
            r"(?i)\s*\(ft\..*?\)".into(),
            r"(?i)\s*feat\..*$".into(),
            r"(?i)\s*ft\..*$".into(),
            r"\s*\([^)]*[0-9]{4}[^)]*\)".into(),
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    });
    PATTERNS.iter().fold(title.trim().to_string(), |t, p| p.replace_all(&t, "").into_owned()).trim().to_string()
}

/// The first of several artists.
fn clean_artist(artist: &str) -> &str {
    let artist = artist.trim();
    let lower = artist.to_ascii_lowercase();
    let separators = [" & ", " and ", ", ", " x ", " feat. ", " feat ", " ft. ", " ft ", " featuring ", " with "];
    let end = separators.iter().find_map(|s| lower.find(s)).unwrap_or(artist.len());
    artist.get(..end).unwrap_or(artist).trim()
}

/// The plausible matches, best first.
fn rank(tracks: Vec<Track>, q: &Query) -> Vec<Track> {
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(.*?\)|\s*\[.*?\]").unwrap());
    let bare = |s: &str| BRACKETS.replace_all(s, "").to_lowercase().trim().to_string();
    let title = bare(q.title);
    let artist = clean_artist(q.artist).to_lowercase();
    let lower = q.title.to_lowercase();
    let score = |t: &Track| {
        let mut score = 0;
        if let (Some(d), Some(want)) = (t.duration_sec, q.duration_sec) {
            score += match (d - i64::from(want)).abs() {
                0..=2 => 100,
                3..=5 => 50,
                6..=10 => 10,
                _ => -50,
            };
        }
        let name = bare(&t.name);
        if name == title {
            score += 80;
        } else if name.contains(&title) || title.contains(&name) {
            score += 40;
        }
        let full = t.name.to_lowercase();
        if full.contains("mixed") && !lower.contains("mixed") {
            score -= 60;
        }
        if full.contains("remix") && !lower.contains("remix") {
            score -= 40;
        }
        let by = t.artist.to_lowercase();
        if by.contains(&artist) {
            score += 50;
        } else if artist.split_whitespace().any(|w| w.chars().count() > 2 && by.contains(w)) {
            score += 25;
        }
        score
    };
    let mut scored: Vec<(i32, Track)> = tracks.into_iter().map(|t| (score(&t), t)).filter(|(s, _)| *s > 0).collect();
    scored.sort_by_key(|(s, _)| -s);
    scored.into_iter().take(10).map(|(_, t)| t).collect()
}

fn lyrics_of(id: &str, http: &ureq::Agent) -> Option<String> {
    let res = request(http, "https://lyrics.paxsenix.org/apple-music/lyrics").query("id", id).call().ok()?;
    convert(&res.into_json().ok()?).filter(|t| !t.is_empty())
}

fn convert(v: &Value) -> Option<String> {
    let field = |k: &str| v[k].as_str().filter(|s| !s.trim().is_empty());
    if let Some(text) = field("ttmlContent").and_then(betterlyrics::to_text) {
        return Some(text);
    }
    if let Some(text) = ["elrcMultiPerson", "elrc", "plain"].into_iter().find_map(field) {
        return Some(text.to_string());
    }
    let content = v["content"].as_array().filter(|c| !c.is_empty())?;
    let words = |line: &Value| line["text"].as_array().cloned().unwrap_or_default();
    let joined = |words: &[Value]| words.iter().filter_map(|w| w["text"].as_str()).collect::<Vec<_>>().join(" ");
    if v["type"] != "Syllable" {
        return Some(content.iter().map(|l| joined(&words(l))).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n"));
    }
    let mut out = String::new();
    for line in content {
        let words = words(line);
        let text = joined(&words);
        if text.trim().is_empty() {
            continue;
        }
        let ms_of = |v: &Value| v.as_u64().or_else(|| v.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f.round() as u64));
        let ms = ms_of(&line["timestamp"]).or_else(|| words.first().and_then(|w| ms_of(&w["timestamp"]))).unwrap_or(0);
        let voice = if line["background"] == true {
            "{bg}"
        } else if line["oppositeTurn"] == true {
            "{agent:v2}"
        } else {
            "{agent:v1}"
        };
        out += &format!("[{:02}:{:02}.{:02}]{voice}{text}\n", ms / 60000, ms / 1000 % 60, ms % 1000 / 10);
        let secs = |w: &Value, k: &str| w[k].as_f64().filter(|f| f.is_finite()).map(|f| f / 1000.0);
        let timed: Vec<String> = words
            .iter()
            .filter_map(|w| {
                let s = secs(w, "timestamp")?;
                let e = secs(w, "endtime").unwrap_or(s).max(s);
                Some(format!("{}:{:?}:{:?}", w["text"].as_str()?, s, e))
            })
            .collect();
        if !timed.is_empty() {
            out += &format!("<{}>\n", timed.join("|"));
        }
    }
    Some(out)
}

/// 3 word timed, 2 line timed, 1 plain.
fn quality(text: &str) -> u8 {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)\[[0-9]{2}:[0-9]{2}\.[0-9]{2,3}\]|^\[bg:.*\]").unwrap());
    if text.trim().is_empty() {
        0
    } else if text.contains('<') && text.contains('>') && text.contains(['|', ':']) {
        3
    } else if STAMP.is_match(text) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_artist_lose_their_noise() {
        assert_eq!(clean_title("Song (feat. X) [Official Video] | Label"), "Song");
        assert_eq!(clean_artist("A x B & C"), "A x B");
        assert_eq!(clean_artist("Zoë FEAT. B"), "Zoë");
    }

    #[test]
    fn ranking_prefers_the_right_length_and_drops_strangers() {
        let t = |id: &str, name: &str, artist: &str, d| Track { id: id.into(), name: name.into(), artist: artist.into(), duration_sec: Some(d) };
        let q = Query { title: "Blinding Lights", artist: "The Weeknd", duration_sec: Some(200), album: None, video: None };
        let found = vec![t("edit", "Blinding Lights", "The Weeknd", 262), t("other", "Sunflower", "Post Malone", 158), t("right", "Blinding Lights", "The Weeknd", 201)];
        assert_eq!(rank(found, &q).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["right", "edit"]);
    }

    #[test]
    fn syllable_content_becomes_timed_lines() {
        let v = serde_json::json!({"type": "Syllable", "content": [{"timestamp": 61230, "oppositeTurn": true, "text": [{"text": "hi", "timestamp": 61230, "endtime": 61500}]}]});
        let text = convert(&v).unwrap();
        assert_eq!(text, "[01:01.23]{agent:v2}hi\n<hi:61.23:61.5>\n");
        assert_eq!((quality(&text), quality("[00:01.00]a"), quality("a")), (3, 2, 1));
    }
}
