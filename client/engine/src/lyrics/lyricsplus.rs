//! LyricsPlus and Binimum's lyrics API. The ISRC lookup is left out: a Query carries no track id.
use super::Query;
use serde_json::Value;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const SERVERS: [&str; 4] =
    ["https://lyricsplus.binimum.org", "https://lyricsplus.atomix.one", "https://lyricsplus.prjktla.my.id", "https://lyricsplus-seven.vercel.app"];
static LAST_WORKING: AtomicUsize = AtomicUsize::new(0);

fn get(http: &ureq::Agent, url: &str, params: &[(&str, &str)]) -> Option<ureq::Response> {
    let mut req = http.get(url).timeout(Duration::from_secs(15));
    for (k, v) in params {
        req = req.query(k, v);
    }
    req.call().ok().filter(|r| r.status() == 200)
}

fn params<'a>(title_key: &'static str, q: &Query<'a>, duration: &'a str) -> Vec<(&'static str, &'a str)> {
    let mut p = vec![(title_key, q.title), ("artist", q.artist)];
    p.extend(q.album.filter(|a| !a.trim().is_empty()).map(|a| ("album", a)));
    if !duration.is_empty() {
        p.push(("duration", duration));
    }
    p
}

/// Binimum's TTML as LRC, and whether it is timed by word.
fn binimum(q: &Query, duration: &str, http: &ureq::Agent) -> Option<(String, bool)> {
    let found: Value = get(http, "https://lyrics-api.binimum.org/", &params("track", q, duration))?.into_json().ok()?;
    let result = found["results"].as_array()?.iter().find(|r| r["lyricsUrl"].as_str().is_some_and(|u| !u.trim().is_empty()))?;
    let ttml = get(http, result["lyricsUrl"].as_str()?, &[])?.into_string().ok()?;
    let lrc = super::betterlyrics::to_text(&ttml)?.trim().to_string();
    let by_word = result["timing_type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("word"));
    Some((lrc, by_word)).filter(|(l, _)| !l.is_empty())
}

fn lyricsplus(q: &Query, duration: &str, http: &ureq::Agent) -> Option<Value> {
    let last = LAST_WORKING.load(Ordering::Relaxed);
    let order = std::iter::once(last).chain((0..SERVERS.len()).filter(|i| *i != last));
    for i in order {
        let url = format!("{}/v2/lyrics/get", SERVERS.get(i)?);
        let reply: Option<Value> = get(http, &url, &params("title", q, duration)).and_then(|r| r.into_json().ok());
        if let Some(reply) = reply.filter(|r| r["lyrics"].as_array().is_some_and(|l| !l.is_empty())) {
            LAST_WORKING.store(i, Ordering::Relaxed);
            return Some(reply);
        }
    }
    None
}

fn ms_of(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f.round() as i64))
        .or_else(|| v.as_str()?.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f.round() as i64))
}

fn stamp(ms: i64) -> String {
    let ms = ms.max(0);
    format!("[{:02}:{:02}.{:02}]", ms / 60000, ms % 60000 / 1000, ms % 1000 / 10)
}

/// The API keeps the spaces inside each word's text.
fn join(words: &[&Value]) -> String {
    words.iter().filter_map(|w| w["text"].as_str()).collect::<String>().trim().to_string()
}

/// `<word:start:end|..>`, in seconds.
fn word_block(words: &[&Value]) -> String {
    let timed: Vec<String> = words
        .iter()
        .filter_map(|w| {
            let text = w["text"].as_str()?.trim();
            let start = ms_of(&w["time"])?;
            let end = start.saturating_add(ms_of(&w["duration"]).unwrap_or(0).max(0));
            (!text.is_empty()).then(|| format!("{text}:{:?}:{:?}", start as f64 / 1000.0, end as f64 / 1000.0))
        })
        .collect();
    if timed.is_empty() { String::new() } else { format!("<{}>\n", timed.join("|")) }
}

fn by_word(reply: &Value) -> bool {
    reply["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("word"))
}

fn to_lrc(reply: &Value) -> Option<String> {
    let lines = reply["lyrics"].as_array()?;
    let unsynced = reply["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("static") || t.eq_ignore_ascii_case("unsynced"));
    let singer = |l: &Value| l["element"]["singer"].as_str().map(str::to_lowercase);
    // v1, v2 and v1000 are kept; any other alias takes the first of v1/v2 that is free.
    let mut agents: Vec<(String, String)> = vec![];
    for raw in lines.iter().filter_map(singer) {
        if agents.iter().any(|a| a.0 == raw) {
            continue;
        }
        let id = match raw.as_str() {
            "v1" | "v2" | "v1000" => raw.clone(),
            _ => ["v1", "v2"].into_iter().find(|v| agents.iter().all(|a| a.1 != *v)).unwrap_or("v1").to_string(),
        };
        agents.push((raw, id));
    }
    let several = agents.len() > 1 || agents.first().is_some_and(|a| a.0 != "v1");

    let (words_timed, mut out, mut last_was_bg) = (!unsynced && by_word(reply), String::new(), false);
    for line in lines {
        let syllabus = line["syllabus"].as_array().map(Vec::as_slice).unwrap_or_default();
        let (bg, main): (Vec<&Value>, Vec<&Value>) = syllabus.iter().partition(|w| w["isBackground"] == true);
        let whole = line["text"].as_str().unwrap_or("").trim();
        let text = if words_timed && !main.is_empty() {
            join(&main)
        } else if main.is_empty() && !bg.is_empty() {
            String::new()
        } else {
            whole.to_string()
        };
        if !text.is_empty() {
            last_was_bg = false;
            if unsynced {
                out += &format!("{text}\n");
            } else {
                let agent = singer(line).and_then(|s| agents.iter().find(|a| a.0 == s)).filter(|_| several);
                let tag = agent.map_or_else(String::new, |a| format!("{{agent:{}}}", a.1));
                let at = ms_of(&line["time"]).or_else(|| main.iter().filter_map(|w| ms_of(&w["time"])).min()).unwrap_or(0);
                out += &format!("{}{tag}{text}\n", stamp(at));
                if words_timed {
                    out += &word_block(&main);
                }
            }
        }
        if let Some(start) = bg.iter().filter_map(|w| ms_of(&w["time"])).min() {
            let text = if words_timed { join(&bg) } else { whole.to_string() };
            if !text.is_empty() {
                if unsynced {
                    out += &format!("{text}\n");
                } else {
                    out += &format!("{}{}{text}\n", stamp(start), if last_was_bg { "" } else { "{bg}" });
                    last_was_bg = true;
                    if words_timed {
                        out += &word_block(&bg);
                    }
                }
            }
        }
    }
    Some(out.trim_end().to_string()).filter(|l| !l.is_empty())
}

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    if q.title.trim().is_empty() || q.artist.trim().is_empty() {
        return None;
    }
    // Kotlin divides these seconds by 1000 again for LyricsPlus, sending 0; seconds are what both want.
    let duration = q.duration_sec.filter(|d| *d > 0).map(|d| d.to_string()).unwrap_or_default();
    let binimum = binimum(q, &duration, http);
    if let Some((lrc, true)) = &binimum {
        return Some(lrc.clone());
    }
    let reply = lyricsplus(q, &duration, http);
    let lrc = reply.as_ref().and_then(to_lrc);
    match binimum {
        // Line-timed TTML yields only to word timing.
        Some((plain, _)) => lrc.filter(|_| reply.as_ref().is_some_and(by_word)).or(Some(plain)),
        None => lrc,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn words_singers_and_background() {
        let w = |time, text: &str, bg| json!({"time": time, "duration": 500, "text": text, "isBackground": bg});
        let reply = json!({"type": "Word", "lyrics": [
            {"time": 1000, "element": {"singer": "v1"}, "syllabus": [w(1000, "Hel", false), w(1500, "lo ", false), w(2000, "(oh)", true)]},
            {"time": 63_450, "element": {"singer": "other"}, "syllabus": [w(63_450, "yeah", false)]},
            {"time": 70_000, "text": "(la)", "syllabus": [w(70_000, "(la)", true)]},
        ]});
        assert_eq!(
            to_lrc(&reply).unwrap(),
            "[00:01.00]{agent:v1}Hello\n<Hel:1.0:1.5|lo:1.5:2.0>\n[00:02.00]{bg}(oh)\n<(oh):2.0:2.5>\n\
             [01:03.45]{agent:v2}yeah\n<yeah:63.45:63.95>\n[01:10.00]{bg}(la)\n<(la):70.0:70.5>"
        );
        let lines = json!({"type": "Line", "lyrics": [{"time": 0, "text": " hi ", "element": {"singer": "v1"}}]});
        assert_eq!(to_lrc(&lines).unwrap(), "[00:00.00]hi");
    }
}
