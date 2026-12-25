//! NetEase Cloud Music's public web API: search, then the song's LRC.
use super::Query;
use regex::Regex;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};

fn get(http: &ureq::Agent, path: &str, params: &[(&str, &str)]) -> Option<Value> {
    let mut req = http.get(&format!("https://music.163.com/api/{path}")).set("Referer", "https://music.163.com").timeout(Duration::from_secs(10));
    for (k, v) in params {
        req = req.query(k, v);
    }
    // The replies are JSON labelled text/plain.
    serde_json::from_str(&req.call().ok()?.into_string().ok()?).ok()
}

fn norm(s: &str) -> String {
    static BRACKETS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\(.*?\)|\[.*?\]|（.*?）").ok());
    let s = s.to_lowercase();
    let s = BRACKETS.as_ref().map_or_else(|| s.clone(), |re| re.replace_all(&s, "").into_owned());
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn overlap(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.contains(b) || b.contains(a))
}

/// The title must match, and so must the runtime or, when it is unknown, the artist: search always returns something.
fn pick<'a>(songs: &'a [Value], q: &Query) -> Option<&'a Value> {
    let (wanted, by) = (norm(q.title), norm(q.artist));
    let same_artist = |s: &Value| s["artists"].as_array().is_some_and(|a| a.iter().any(|a| overlap(&norm(a["name"].as_str().unwrap_or("")), &by)));
    let off = |s: &Value| q.duration_sec.filter(|d| *d > 0).map(|d| (s["duration"].as_i64().unwrap_or(0) / 1000 - i64::from(d)).abs());
    songs
        .iter()
        .filter(|s| overlap(&norm(s["name"].as_str().unwrap_or("")), &wanted))
        .filter(|s| off(s).map_or_else(|| same_artist(s), |o| o <= if same_artist(s) { 5 } else { 2 }))
        .min_by_key(|s| (!same_artist(s), off(s)))
}

/// Drops the JSON metadata rows, the composer credits and the "instrumental, enjoy" placeholder.
fn clean(lrc: &str) -> String {
    static CREDIT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^(\[[0-9:.]+\])*\s*(作词|作詞|作曲|编曲|編曲|制作人|混音|母带)\s*[:：]").ok());
    let keep = |l: &&str| !(l.starts_with('{') || CREDIT.as_ref().is_some_and(|re| re.is_match(l)) || l.contains("纯音乐，请欣赏"));
    lrc.lines().filter(keep).collect::<Vec<_>>().join("\n").trim().to_string()
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let found = get(http, "search/get", &[("s", &format!("{} {}", q.title, q.artist)), ("type", "1"), ("limit", "10")])?;
    let id = pick(found["result"]["songs"].as_array()?, q)?["id"].as_i64()?.to_string();
    let reply = get(http, "song/lyric", &[("id", &id), ("lv", "1")])?;
    Some(clean(reply["lrc"]["lyric"].as_str()?)).filter(|l| !l.is_empty())
}
