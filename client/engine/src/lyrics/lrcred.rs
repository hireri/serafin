//! lrc.red: community word-timed TTML, keyed by ISRC, which is found by searching.
use super::Query;
use regex::Regex;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};

fn norm(s: &str) -> String {
    static EXTRAS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s*[(\[].*?[)\]]").ok());
    static SUFFIX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+-\s+.*$").ok());
    [&EXTRAS, &SUFFIX].iter().filter_map(|re| re.as_ref()).fold(s.to_lowercase(), |s, re| re.replace_all(&s, "").into_owned()).trim().to_string()
}

/// Same artist, within 5s; the plain title beats remasters and remixes.
fn pick<'a>(hits: &'a [Value], q: &Query) -> Option<&'a Value> {
    let artist = q.artist.to_lowercase();
    let artist = artist.split([',', '&']).next().unwrap_or("").trim();
    let title = |h: &Value| h["title"].as_str().unwrap_or("").to_string();
    let fits = |h: &&Value| {
        h["artist"].as_str().is_some_and(|a| a.to_lowercase().contains(artist))
            && q.duration_sec.filter(|d| *d > 0).is_none_or(|d| (h["duration"].as_f64().unwrap_or(0.0) - f64::from(d)).abs() <= 5.0)
            && norm(&title(h)) == norm(q.title)
    };
    let exact = q.title.to_lowercase();
    hits.iter().filter(fits).min_by_key(|h| title(h).to_lowercase() != exact)
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let timeout = Duration::from_secs(15);
    let search = http.get("https://lrc.red/search.json").query("q", &format!("{} {}", q.title, q.artist)).timeout(timeout);
    let found: Value = search.call().ok()?.into_json().ok()?;
    let isrc = pick(found["hits"].as_array()?, q)?["isrc"].as_str()?;
    let ttml = http.get(&format!("https://lrc.red/s/{}.ttml", crate::enc(isrc))).timeout(timeout).call().ok()?.into_string().ok()?;
    super::betterlyrics::to_text(&ttml)
}
