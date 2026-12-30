//! Unison, the community's own lyrics. Its terms ask for a linked credit to it and to who submitted them, which goes along as
//! a `[credit:<video>|<submitter's key>|<their name>]` line on top.
use super::Query;
use serde_json::Value;
use std::time::Duration;

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let get = || http.get("https://unison.betterlyrics.org/lyrics").timeout(Duration::from_secs(10)).set("Accept", "application/json");
    let ask = |req: ureq::Request| read(&req.call().ok()?.into_json().ok()?);
    // The video is an exact match; a song goes by its name, and its length when known tells its recordings apart.
    q.video.and_then(|v| ask(get().query("v", v))).or_else(|| {
        let mut req = get().query("song", q.title).query("artist", q.artist);
        if let Some(d) = q.duration_sec.filter(|&d| d > 0) {
            req = req.query("duration", &d.to_string());
        }
        ask(req)
    })
}

fn read(json: &Value) -> Option<String> {
    let d = &json["data"];
    let text = d["lyrics"].as_str().map(str::trim).filter(|t| !t.is_empty())?;
    let text = if d["format"] == "ttml" { super::betterlyrics::to_text(text)? } else { text.to_string() };
    // The two ids end up in links.
    let id = |v: &Value| v.as_str().unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect::<String>();
    let name: String = d["submitter"]["displayName"].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
    Some(format!("[credit:{}|{}|{}]\n{text}", id(&d["videoId"]), id(&d["submitter"]["keyId"]), name.trim()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn credit_goes_on_top() {
        let j = serde_json::json!({ "success": true, "data": { "videoId": "a-B_1/?", "format": "lrc", "lyrics": "[00:01.00]hi", "submitter": { "keyId": "k1", "displayName": "An\nna" } } });
        assert_eq!(super::read(&j).unwrap(), "[credit:a-B_1|k1|Anna]\n[00:01.00]hi");
        assert_eq!(super::read(&serde_json::json!({ "success": false })), None);
    }
}
