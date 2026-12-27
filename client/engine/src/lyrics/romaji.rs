//! Romaji for Japanese lyrics, from `LyricsUtils.romanizeJapanese` (Kuromoji), on Lindera with the same IPADIC.
//! The iPhone asks iOS instead (`apple`).

#[cfg(not(target_os = "ios"))]
use lindera::{dictionary::load_dictionary, mode::Mode, segmenter::Segmenter};
#[cfg(not(target_os = "ios"))]
use std::{borrow::Cow, sync::OnceLock};

#[cfg(target_os = "ios")]
pub use apple::romanize;

/// The reading of each word, space separated. Empty if the dictionary can't be loaded.
#[cfg(not(target_os = "ios"))]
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

#[cfg(not(target_os = "ios"))]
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

#[cfg(not(target_os = "ios"))]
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

#[cfg(not(target_os = "ios"))]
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

/// Words of `text` (UTF-16) as (start, length, latin) back into one line, keeping what stands between them.
#[cfg(any(target_os = "ios", test))]
fn assemble(text: &[u16], words: impl IntoIterator<Item = (usize, usize, String)>) -> String {
    let (mut out, mut at) = (Vec::new(), 0);
    let gap = |from: usize, to: usize| Some(String::from_utf16_lossy(&text[from..to]).trim().to_owned()).filter(|g| !g.is_empty());
    for (start, len, latin) in words {
        out.extend(gap(at, start));
        out.push(match String::from_utf16_lossy(&text[start..start + len]).as_str() {
            // Particles are written は and へ but said "wa" and "e".
            "は" => "wa".to_owned(),
            "へ" => "e".to_owned(),
            _ => latin.to_lowercase(),
        });
        at = start + len;
    }
    out.extend(gap(at, text.len()));
    out.join(" ")
}

#[cfg(target_os = "ios")]
mod apple {
    use std::ffi::{c_char, c_void, CStr};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Range {
        at: isize,
        len: isize,
    }
    type Ref = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCharacters(a: Ref, chars: *const u16, n: isize) -> Ref;
        fn CFLocaleCreate(a: Ref, name: Ref) -> Ref;
        fn CFStringTokenizerCreate(a: Ref, s: Ref, range: Range, unit: usize, locale: Ref) -> Ref;
        fn CFStringTokenizerAdvanceToNextToken(t: Ref) -> usize;
        fn CFStringTokenizerGetCurrentTokenRange(t: Ref) -> Range;
        fn CFStringTokenizerCopyCurrentTokenAttribute(t: Ref, attribute: usize) -> Ref;
        fn CFStringGetCString(s: Ref, out: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(r: Ref);
    }

    /// The reading of each word, space separated.
    pub fn romanize(text: &str) -> String {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let ja: Vec<u16> = "ja".encode_utf16().collect();
        let mut words = Vec::new();
        // All of these are released below; a null from any of them ends in an empty answer.
        unsafe {
            let string = CFStringCreateWithCharacters(std::ptr::null(), wide.as_ptr(), wide.len() as isize);
            let name = CFStringCreateWithCharacters(std::ptr::null(), ja.as_ptr(), 2);
            if string.is_null() || name.is_null() {
                return String::new();
            }
            let locale = CFLocaleCreate(std::ptr::null(), name);
            // 0 is the word unit.
            let t = CFStringTokenizerCreate(std::ptr::null(), string, Range { at: 0, len: wide.len() as isize }, 0, locale);
            while !t.is_null() && CFStringTokenizerAdvanceToNextToken(t) != 0 {
                let r = CFStringTokenizerGetCurrentTokenRange(t);
                // kCFStringTokenizerAttributeLatinTranscription.
                let latin = CFStringTokenizerCopyCurrentTokenAttribute(t, 1 << 16);
                let mut buf = [0 as c_char; 256];
                // 0x08000100 is UTF-8.
                let said = if !latin.is_null() && CFStringGetCString(latin, buf.as_mut_ptr(), buf.len() as isize, 0x0800_0100) != 0 {
                    CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
                } else {
                    String::from_utf16_lossy(&wide[r.at as usize..(r.at + r.len) as usize])
                };
                if !latin.is_null() {
                    CFRelease(latin);
                }
                words.push((r.at as usize, r.len as usize, said));
            }
            for owned in [t, locale, name, string] {
                if !owned.is_null() {
                    CFRelease(owned);
                }
            }
        }
        super::assemble(&wide, words)
    }
}

#[cfg(test)]
mod apple_tests {
    #[test]
    fn keeps_punctuation_and_says_particles() {
        let text: Vec<u16> = "君は、空".encode_utf16().collect();
        let words = [(0, 1, "Kimi".to_owned()), (1, 1, "ha".to_owned()), (3, 1, "sora".to_owned())];
        assert_eq!(super::assemble(&text, words), "kimi wa 、 sora");
    }
}
