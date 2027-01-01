use super::Query;
use roxmltree::Node;
use std::collections::HashMap;
use std::time::Duration;

pub(super) fn fetch(q: &Query, http: &ureq::Agent) -> Option<String> {
    let mut req = http
        .get("https://api.betterlyrics.org/getLyrics")
        .timeout(Duration::from_secs(15))
        .set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
        .set("Accept", "application/json")
        .query("s", q.title)
        .query("a", q.artist);
    if let Some(d) = q.duration_sec.filter(|&d| d > 0) {
        req = req.query("d", &d.to_string());
    }
    if let Some(album) = q.album.filter(|a| !a.trim().is_empty()) {
        req = req.query("al", album);
    }
    let res = req.call().ok().filter(|r| r.status() == 200)?;
    let json: serde_json::Value = res.into_json().ok()?;
    to_text(json["ttml"].as_str()?.trim())
}

#[derive(Default)]
struct Line {
    text: String,
    start: f64,
    words: Vec<Word>,
    agent: Option<String>,
    bg: bool,
    /// Background vocals nested in another line.
    nested: bool,
}

struct Word {
    text: String,
    start: f64,
    end: f64,
    space: bool,
}

/// TTML to the app's LRC with word timing and voices; `None` when it has no lines.
pub(super) fn to_text(ttml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(ttml).ok()?;
    let root = doc.root_element();
    let offset = child(root, "head")
        .and_then(|n| child(n, "metadata"))
        .and_then(|n| child(n, "audio"))
        .and_then(|n| n.attribute("lyricOffset")?.trim().parse().ok())
        .unwrap_or(0.0);
    let mut lines = vec![];
    walk(child(root, "body")?, offset, None, &mut lines);
    (!lines.is_empty()).then(|| to_lrc(&lines))
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn spans<'a, 'i>(n: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(|c| c.is_element() && c.tag_name().name() == "span")
}

/// `ttm:agent` / `ttm:role`, whatever the prefix is bound to.
fn meta<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name && !a.value().is_empty()).map(|a| a.value())
}

/// `begin` / `end`, unprefixed or `ttp:`.
fn timing<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute(name).filter(|v| !v.is_empty()).or_else(|| n.attribute(("http://www.w3.org/ns/ttml#parameter", name)).filter(|v| !v.is_empty()))
}

fn text_of(n: Node) -> String {
    n.descendants().filter(Node::is_text).filter_map(|t| t.text()).collect()
}

fn walk<'a>(n: Node<'a, '_>, offset: f64, mut agent: Option<&'a str>, lines: &mut Vec<Line>) {
    match n.tag_name().name() {
        "div" => agent = meta(n, "agent").or(agent),
        "p" => return parse_p(n, offset, agent, lines),
        _ => {}
    }
    for c in n.children().filter(Node::is_element) {
        walk(c, offset, agent, lines);
    }
}

fn parse_p(p: Node, offset: f64, div_agent: Option<&str>, lines: &mut Vec<Line>) {
    // Some exports omit line timing: take the earliest span's.
    let begin = timing(p, "begin").map(parse_time).or_else(|| spans(p).filter_map(|s| timing(s, "begin")).map(parse_time).reduce(f64::min));
    let Some(start) = begin.map(|t| t + offset) else { return };
    let bg = meta(p, "role") == Some("x-bg");
    let (mut words, mut backgrounds) = (vec![], vec![]);
    for span in spans(p) {
        match meta(span, "role") {
            Some("x-bg") if !bg => backgrounds.push(parse_background(span, start, offset)),
            Some("x-translation" | "x-roman") => {}
            _ => words.extend(word(span, offset)),
        }
    }
    let words = tidy(words);
    let text = if words.is_empty() { direct_text(p) } else { line_text(&words) };
    let nested = !text.is_empty();
    if nested {
        let agent = meta(p, "agent").or(div_agent).map(str::to_lowercase);
        lines.push(Line { text, start, words, agent, bg, nested: false });
    }
    if !backgrounds.is_empty() {
        let text = backgrounds.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        let start = backgrounds.iter().map(|l| l.start).fold(f64::INFINITY, f64::min);
        let words = backgrounds.into_iter().flat_map(|l| l.words).collect();
        lines.push(Line { text, start, words, agent: None, bg: true, nested });
    }
}

fn word(span: Node, offset: f64) -> Option<Word> {
    let (start, end) = (parse_time(timing(span, "begin")?) + offset, parse_time(timing(span, "end")?) + offset);
    let text = text_of(span);
    let space = text.ends_with(char::is_whitespace)
        || span.next_sibling().filter(Node::is_text).and_then(|n| n.text()).is_some_and(|t| t.starts_with(char::is_whitespace));
    Some(Word { text, start, end, space })
}

fn parse_background(span: Node, parent_start: f64, offset: f64) -> Line {
    let start = timing(span, "begin").map_or(parent_start, |b| parse_time(b) + offset);
    if spans(span).next().is_none() {
        return Line { text: text_of(span).trim().to_string(), start, ..Line::default() };
    }
    let words = tidy(spans(span).filter(|s| !matches!(meta(*s, "role"), Some("x-translation" | "x-roman"))).filter_map(|s| word(s, offset)).collect());
    let text = if words.is_empty() { direct_text(span) } else { line_text(&words) };
    Line { text, start, words, ..Line::default() }
}

fn direct_text(n: Node) -> String {
    let main = |c: &Node| c.is_text() || c.tag_name().name() == "span" && !matches!(meta(*c, "role"), Some("x-bg" | "x-translation" | "x-roman"));
    n.children().filter(main).map(text_of).collect::<String>().trim().to_string()
}

/// Trims each span, noting on the one before whether a space parts them. Those with none between are syllables of one word,
/// and keep their own timing.
fn tidy(spans: Vec<Word>) -> Vec<Word> {
    let mut words: Vec<Word> = vec![];
    for mut s in spans {
        if let Some(w) = words.last_mut().filter(|_| s.text.starts_with(char::is_whitespace)) {
            w.space = true;
        }
        s.text = s.text.trim().to_string();
        if !s.text.is_empty() {
            words.push(s);
        }
    }
    words
}

fn line_text(words: &[Word]) -> String {
    let mut text = String::new();
    for (i, w) in words.iter().enumerate() {
        text.push_str(&w.text);
        if w.space && !w.text.ends_with('-') && i + 1 < words.len() {
            text.push(' ');
        }
    }
    text.trim().to_string()
}

fn to_lrc(lines: &[Line]) -> String {
    let agents = || lines.iter().filter_map(|l| l.agent.as_deref());
    // Explicit v1, v2 and v1000 keep their names; others take the free one of v1 and v2.
    let mut map: HashMap<&str, &str> = agents().filter(|a| matches!(*a, "v1" | "v2" | "v1000")).map(|a| (a, a)).collect();
    let mut next = 1;
    for a in agents() {
        if !map.contains_key(a) {
            while next <= 2 && map.iter().any(|(k, v)| [*k, *v].contains(&["v1", "v2"][next - 1])) {
                next += 1;
            }
            map.insert(a, if next == 2 { "v2" } else { "v1" });
        }
    }
    // The group (v1000) shares v2's side when there is a lead.
    if map.contains_key("v1") {
        if let Some(group) = map.get_mut("v1000") {
            *group = "v2";
        }
    }
    let multi = map.len() > 1 || map.len() == 1 && (!map.contains_key("v1") || lines.iter().any(|l| l.bg && !l.nested));

    let mut out = String::new();
    let mut last_bg = false;
    for l in lines {
        let ms = (l.start * 1000.0).max(0.0) as u64;
        out += &format!("[{:02}:{:02}.{:02}]", ms / 60000, ms % 60000 / 1000, ms % 1000 / 10);
        if l.bg {
            if !last_bg {
                out += "{bg}";
            }
        } else if let Some(id) = l.agent.as_deref().and_then(|a| map.get(a)).filter(|_| multi) {
            out += &format!("{{agent:{id}}}");
        }
        last_bg = l.bg;
        out += &l.text;
        out.push('\n');
        if !l.words.is_empty() {
            let words: Vec<String> = l.words.iter().map(|w| format!("{}:{:?}:{:?}", w.text, w.start, w.end)).collect();
            out += &format!("<{}>\n", words.join("|"));
        }
    }
    out
}

/// `h:mm:ss.s`, `mm:ss.s`, or a number with an optional `ms`, `s`, `m` or `h`.
fn parse_time(time: &str) -> f64 {
    let t = time.trim();
    let num = |s: &str| s.replace(',', ".").parse::<f64>().unwrap_or(0.0);
    let int = |s: &str| s.parse::<i32>().map_or(0.0, f64::from);
    if let Some((a, rest)) = t.split_once(':') {
        return match rest.rsplit_once(':') {
            Some((b, c)) => int(a) * 3600.0 + int(b) * 60.0 + num(c),
            None => int(a) * 60.0 + num(rest),
        };
    }
    if let Some(ms) = t.strip_suffix("ms") {
        return num(ms) / 1000.0;
    }
    for (unit, factor) in [('s', 1.0), ('m', 60.0), ('h', 3600.0)] {
        if let Some(v) = t.strip_suffix(unit) {
            return num(v) * factor;
        }
    }
    num(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tt(body: &str) -> Option<String> {
        to_text(&format!(r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body>{body}</body></tt>"#))
    }

    #[test]
    fn words_syllables_voices_and_background() {
        let body = concat!(
            r#"<div><p begin="1.5s" ttm:agent="v1"><span begin="1.5" end="2">Hel</span><span begin="2" end="2.5">lo</span> <span begin="0:02.5" end="3">there</span>"#,
            r#"<span ttm:role="x-bg"><span begin="3" end="3.5">(ooh)</span></span><span ttm:role="x-translation">no</span></p>"#,
            r#"<p begin="1:02.05" ttm:agent="v2000">plain</p></div>"#,
        );
        assert_eq!(
            tt(body).unwrap(),
            "[00:01.50]{agent:v1}Hello there\n<Hel:1.5:2.0|lo:2.0:2.5|there:2.5:3.0>\n[00:01.50]{bg}(ooh)\n<(ooh):3.0:3.5>\n[01:02.05]{agent:v2}plain\n"
        );
    }

    #[test]
    fn spaces_part_words_wherever_they_sit() {
        let body = r#"<p begin="1"><span begin="1" end="2">a</span><span begin="2" end="2"> </span><span begin="2" end="3">b</span><span begin="3" end="4"> c-</span> <span begin="4" end="5">d</span></p>"#;
        assert_eq!(tt(body).unwrap(), "[00:01.00]a b c-d\n<a:1.0:2.0|b:2.0:3.0|c-:3.0:4.0|d:4.0:5.0>\n");
    }

    #[test]
    fn one_singer_is_untagged_and_junk_is_nothing() {
        assert_eq!(tt(r#"<div ttm:agent="v1"><p><span begin="500ms" end="1">a</span></p></div>"#).unwrap(), "[00:00.50]a\n<a:0.5:1.0>\n");
        assert_eq!(tt("<div/>"), None);
        assert_eq!(to_text("<html"), None);
    }
}
