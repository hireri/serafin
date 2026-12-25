use regex::Regex;
use std::sync::LazyLock;

/// A title as lyrics sites have it, without "(Official Video)" and the like.
pub fn clean_title(title: &str) -> String {
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[(\[].*?[)\]]").unwrap());
    BRACKETS.replace_all(title, "").trim().to_string()
}

/// The lyrics without the "Written by" lines.
pub fn drop_credits(lyrics: &str) -> String {
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\[[0-9]{2}:[0-9]{2}\.[0-9]{2,3}\]|\{agent:[^}]+\}|\{bg\}|\[bg:.*\]|v[0-9]+:)").unwrap());
    let is_credit = |line: &str| {
        let mut text = line.trim();
        while let Some(m) = PREFIX.find(text) {
            text = text[m.end()..].trim();
        }
        let text = text.to_lowercase();
        ["synced by", "lyrics by", "music by", "arranged by"].iter().any(|p| text.starts_with(p))
            || (text.starts_with('[') && text.ends_with(']') && text.chars().count() < 40 && text.contains("synced by"))
    };
    lyrics.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).filter(|l| !is_credit(l)).collect::<Vec<_>>().join("\n")
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}')
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}')
}

/// Kana or CJK ideographs, so true for Chinese too: check `is_chinese` as well.
pub fn is_japanese(text: &str) -> bool {
    text.chars().any(|c| is_kana(c) || is_cjk(c))
}

/// CJK ideographs with less than a tenth of kana.
pub fn is_chinese(text: &str) -> bool {
    text.chars().any(is_cjk) && (text.chars().filter(|&c| is_kana(c)).count() as f64) / (text.encode_utf16().count() as f64) < 0.1
}
