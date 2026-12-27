//! Romaji for Japanese lyrics, from `LyricsUtils.romanizeJapanese` (Kuromoji), on Lindera with the same IPADIC.

use lindera::dictionary::load_dictionary;
use lindera::mode::Mode;
use lindera::segmenter::Segmenter;
use std::borrow::Cow;
use std::sync::OnceLock;

/// The reading of each word, space separated. Empty if the dictionary can't be loaded.
pub fn romanize(text: &str) -> String {
    // The dictionary is inside the binary; nothing of it is read until the first Japanese line.
    static SEGMENTER: OnceLock<Option<Segmenter>> = OnceLock::new();
    let segmenter = SEGMENTER.get_or_init(|| {
        // Kuromoji keeps spaces as words of their own and doesn't break at "・".
        Some(Segmenter::new(Mode::Normal, load_dictionary("embedded://ipadic").ok()?, None).keep_whitespace(true).break_characters("").unknown_word_ladder(false))
    });
    let Some(mut tokens) = segmenter.as_ref().and_then(|s| s.segment(Cow::Borrowed(text)).ok()) else { return String::new() };
    let readings: Vec<String> = tokens
        .iter_mut()
        .map(|t| {
            // Particles are written は and へ but said "wa" and "e".
            if t.get_detail(0) == Some("助詞") {
                match t.surface.as_ref() {
                    "は" => return "ワ".to_owned(),
                    "へ" => return "エ".to_owned(),
                    _ => {}
                }
            }
            let reading = t.get_detail(7).filter(|r| !r.is_empty() && *r != "*").map(str::to_owned);
            reading.unwrap_or_else(|| t.surface.to_string())
        })
        .collect();
    let next = readings.iter().skip(1).map(|r| r.chars().next()).chain([None]);
    let mut out = String::new();
    for (r, next) in readings.iter().zip(next) {
        out.push_str(&to_romaji(r, next));
        // A word cut at its っ ("negat|te") goes on in the next one.
        if !(r.ends_with('ッ') && next.is_some_and(|n| single(n).is_some())) {
            out.push(' ');
        }
    }
    out.trim_end_matches(' ').to_owned()
}

/// `next` starts the following word, for a っ that ends this one.
fn to_romaji(kana: &str, next: Option<char>) -> String {
    let chars: Vec<char> = kana.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(r) = chars.get(i + 1).and_then(|&b| digraph(chars[i], b)) {
            out.push_str(r);
            i += 2;
            continue;
        }
        match chars[i] {
            'ッ' => {
                if let Some(n) = chars.get(i + 1).copied().or(next) {
                    // "ー" has no letters to double and stays as it is.
                    out.extend(single(n).and_then(|r| r.chars().next()).or(Some(n)).filter(|c| !c.is_whitespace()));
                }
            }
            c => match single(c) {
                Some(r) => out.push_str(r),
                None => out.push(c),
            },
        }
        i += 1;
    }
    out.to_lowercase()
}

fn digraph(a: char, b: char) -> Option<&'static str> {
    let y = match b {
        'ャ' => 0,
        'ュ' => 1,
        'ョ' => 2,
        _ => return None,
    };
    let row = match a {
        'キ' => ["kya", "kyu", "kyo"],
        'シ' => ["sha", "shu", "sho"],
        'チ' => ["cha", "chu", "cho"],
        'ニ' => ["nya", "nyu", "nyo"],
        'ヒ' => ["hya", "hyu", "hyo"],
        'ミ' => ["mya", "myu", "myo"],
        'リ' => ["rya", "ryu", "ryo"],
        'ギ' => ["gya", "gyu", "gyo"],
        'ジ' | 'ヂ' => ["ja", "ju", "jo"],
        'ビ' => ["bya", "byu", "byo"],
        'ピ' => ["pya", "pyu", "pyo"],
        _ => return None,
    };
    Some(row[y])
}

fn single(c: char) -> Option<&'static str> {
    Some(match c {
        'ア' => "a", 'イ' => "i", 'ウ' => "u", 'エ' => "e", 'オ' => "o",
        'カ' => "ka", 'キ' => "ki", 'ク' => "ku", 'ケ' => "ke", 'コ' => "ko",
        'サ' => "sa", 'シ' => "shi", 'ス' => "su", 'セ' => "se", 'ソ' => "so",
        'タ' => "ta", 'チ' => "chi", 'ツ' => "tsu", 'テ' => "te", 'ト' => "to",
        'ナ' => "na", 'ニ' => "ni", 'ヌ' => "nu", 'ネ' => "ne", 'ノ' => "no",
        'ハ' => "ha", 'ヒ' => "hi", 'フ' => "fu", 'ヘ' => "he", 'ホ' => "ho",
        'マ' => "ma", 'ミ' => "mi", 'ム' => "mu", 'メ' => "me", 'モ' => "mo",
        'ヤ' => "ya", 'ユ' => "yu", 'ヨ' => "yo",
        'ラ' => "ra", 'リ' => "ri", 'ル' => "ru", 'レ' => "re", 'ロ' => "ro",
        'ワ' => "wa", 'ヲ' => "o", 'ン' => "n",
        'ガ' => "ga", 'ギ' => "gi", 'グ' => "gu", 'ゲ' => "ge", 'ゴ' => "go",
        'ザ' => "za", 'ジ' => "ji", 'ズ' => "zu", 'ゼ' => "ze", 'ゾ' => "zo",
        'ダ' => "da", 'ヂ' => "ji", 'ヅ' => "zu", 'デ' => "de", 'ド' => "do",
        'バ' => "ba", 'ビ' => "bi", 'ブ' => "bu", 'ベ' => "be", 'ボ' => "bo",
        'パ' => "pa", 'ピ' => "pi", 'プ' => "pu", 'ペ' => "pe", 'ポ' => "po",
        'ー' => "",
        _ => return None,
    })
}
