use super::Query;
use base64::Engine;
use regex::Regex;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};

/// KuGou wants spaces as %20, so the URL is built by hand.
fn get(http: &ureq::Agent, url: &str, params: &[(&str, &str)]) -> Option<Value> {
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", crate::enc(v))).collect();
    http.get(&format!("{url}?{}", query.join("&"))).timeout(Duration::from_secs(10)).call().ok()?.into_json().ok()
}

fn search_lyrics(http: &ureq::Agent, extra: &[(&str, &str)]) -> Option<Value> {
    let params = [&[("ver", "1"), ("man", "yes"), ("client", "pc")], extra].concat();
    get(http, "https://lyrics.kugou.com/search", &params)?["candidates"].as_array().map(|c| c.first().cloned().unwrap_or_default())
}

/// The search words: "title - artist album", without bracketed additions.
fn keyword(q: &Query) -> String {
    static TITLE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\(.*\)|（.*）|「.*」|『.*』|<.*>|《.*》|〈.*〉|＜.*＞").ok());
    static ARTIST: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\(.*\)|（.*）").ok());
    let strip = |re: &Option<Regex>, s: &str| re.as_ref().map_or_else(|| s.to_string(), |re| re.replace_all(s, "").into_owned());
    let artist = q.artist.replace(", ", "、").replace(" & ", "、").replace('.', "").replace('和', "、");
    let mut words = format!("{} - {}", strip(&TITLE, q.title), strip(&ARTIST, &artist));
    if let Some(album) = q.album.filter(|a| !a.trim().is_empty()) {
        words = format!("{words} {album}");
    }
    words
}

fn candidate(q: &Query, http: &ureq::Agent) -> Option<Value> {
    let words = keyword(q);
    let songs = get(http, "https://mobileservice.kugou.com/api/v3/search/song", &[("version", "9108"), ("plat", "0"), ("pagesize", "8"), ("showtype", "0"), ("keyword", &words)])?;
    for song in songs["data"]["info"].as_array()? {
        let close = q.duration_sec.is_none_or(|d| (song["duration"].as_i64().unwrap_or(0) - i64::from(d)).abs() <= 8);
        if let (true, Some(hash)) = (close, song["hash"].as_str()) {
            let found = search_lyrics(http, &[("hash", hash)])?;
            if !found.is_null() {
                return Some(found);
            }
        }
    }
    let ms = q.duration_sec.map(|d| (u64::from(d) * 1000).to_string());
    let mut params = vec![("keyword", words.as_str())];
    params.extend(ms.as_deref().map(|ms| ("duration", ms)));
    search_lyrics(http, &params).filter(|c| !c.is_null())
}

/// Keeps the timed lines, and cuts the "singer: / composer:" block at the head and whatever follows one late in the song.
fn normalize(lrc: &str) -> String {
    static TIMED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\[[0-9]{2}:[0-9]{2}\.[0-9]{2,3}\].*$").ok());
    static BANNED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^.+\].+[:：].+$").ok());
    let banned = |l: &str| BANNED.as_ref().is_some_and(|re| re.is_match(l));
    const LIMIT: usize = 30;
    let lines: Vec<&str> = lrc.lines().filter(|l| TIMED.as_ref().is_some_and(|re| re.is_match(l))).collect();
    let head = lines.iter().take(LIMIT + 1).rposition(|l| banned(l)).map_or(0, |i| i + 1);
    // As in Kotlin: every line from the 30th on is looked at, and the first credit among them ends the song.
    let end = (LIMIT - 1).min(lines.len());
    let end = lines.iter().skip(end).position(|l| banned(l)).map_or(lines.len(), |i| end + i);
    lines.get(head..end).unwrap_or_default().join("\n")
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let found = candidate(q, http)?;
    let (id, key) = (found["id"].as_i64().map(|i| i.to_string()).or_else(|| found["id"].as_str().map(str::to_string))?, found["accesskey"].as_str()?);
    let params = [("fmt", "lrc"), ("charset", "utf8"), ("client", "pc"), ("ver", "1"), ("id", &id), ("accesskey", key)];
    let reply = get(http, "https://lyrics.kugou.com/download", &params)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(reply["content"].as_str()?).ok()?;
    Some(normalize(&String::from_utf8_lossy(&bytes))).filter(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lrc() {
        let song: Vec<String> = (0..40).map(|i| format!("[00:{i:02}.00]line {i}")).collect();
        let lrc = format!("[ti:x]\r\n[00:00.00]Lyrics by: someone\r\n{}\r\n[03:00.00]Producer：x\r\n[03:01.00]after", song.join("\r\n"));
        assert_eq!(normalize(&lrc), song.join("\n"));
        assert_eq!(normalize("[00:01.00]a: b\n[00:02.000]c"), "[00:02.000]c");
    }

    #[test]
    fn builds_the_keyword() {
        let q = Query { title: "Song (Live)", artist: "A. B, C & D (x)", duration_sec: None, album: Some(" "), video: None };
        assert_eq!(keyword(&q), "Song  - A B、C、D ");
    }
}
