//! The app's door to the engine, and to the Kotlin daemon behind it, which is only started once something needs it: a YouTube
//! stream or video.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serafin_engine::{routes::Song, Engine, Java};

static DAEMON: Mutex<Option<Child>> = Mutex::new(None);
static CONN: OnceLock<Result<(String, String), String>> = OnceLock::new();

#[derive(Clone)]
pub struct Lyrics {
    pub provider: String,
    /// `(start seconds, text)`; starts are all 0 when `synced` is false.
    pub lines: Vec<(f32, String)>,
    pub synced: bool,
    /// Who sings each line, parallel to `lines`.
    pub voices: Vec<Voice>,
    /// Per-word timing of each line, parallel to `lines`; empty for a line timed as a whole.
    pub words: Vec<Vec<Word>>,
    /// Romaji per line (empty string where a line is not Japanese); empty when not requested.
    pub romaji: Vec<String>,
    /// Unison's: whom they have to be credited to.
    pub credit: Option<Credit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Credit {
    pub video: String,
    /// Of who submitted them, for their page.
    pub key: String,
    pub name: String,
}

impl Lyrics {
    /// Who they are from, in parts, and where each links to.
    pub fn by(&self) -> Vec<(String, Option<String>)> {
        const UNISON: &str = "https://unison.betterlyrics.org";
        let Some(c) = &self.credit else { return vec![(format!("Lyrics by {}", self.provider), None)] };
        let mut by = vec![("Lyrics from Unison".to_string(), Some(format!("{UNISON}/song/{}", c.video)))];
        if !c.name.is_empty() {
            by.push((" · submitted by ".into(), None));
            by.push((c.name.clone(), Some(format!("{UNISON}/curator/{}", c.key))));
        }
        by
    }

    /// The line the view follows: the last one begun, background vocals aside.
    pub fn current(&self, pos: f32) -> Option<usize> {
        if !self.synced { return None }
        (0..self.lines.len()).rfind(|&i| !self.voices[i].bg && self.lines[i].0 <= pos)
    }

    /// When a word-timed line has been sung.
    fn end(&self, i: usize) -> Option<f32> {
        self.words.get(i)?.iter().map(|w| w.e).reduce(f32::max)
    }

    /// Whether line `i` is lit at `pos`, `cur` being the current one: that line, any begun earlier that is still being sung
    /// (duets overlap), and the background vocals of either.
    pub fn active(&self, i: usize, cur: Option<usize>, pos: f32) -> bool {
        if !self.synced || self.lines[i].0 > pos { return false }
        let singing = |i: usize| self.end(i).is_some_and(|e| pos < e);
        let lead = if self.voices[i].bg { (0..i).rfind(|&j| !self.voices[j].bg) } else { Some(i) };
        lead == cur || singing(i) || lead.is_some_and(singing)
    }

    /// The words of line `i` while it is to be drawn word by word: from its start until its last word has settled.
    pub fn sweeping(&self, i: usize, pos: f32) -> Option<&[Word]> {
        let on = self.synced && self.lines[i].0 <= pos && self.end(i).is_some_and(|e| pos < e + crate::gfx::WORD_TAIL);
        on.then(|| self.words[i].as_slice())
    }

    /// The first line before `cur` still being sung, which the view should keep on screen. Overlaps of a moment do not count,
    /// so that they do not hold up the scrolling.
    pub fn held(&self, cur: usize, pos: f32) -> Option<usize> {
        let next = |i: usize| (i + 1..=cur).find(|&j| !self.voices[j].bg).map_or(f32::INFINITY, |j| self.lines[j].0);
        (0..cur).find(|&i| !self.voices[i].bg && self.end(i).is_some_and(|e| pos < e && e - next(i) > 0.5))
    }
}

/// One sung word (or syllable): when it starts and ends, and which chars of its line's text it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Word {
    pub s: f32,
    pub e: f32,
    pub from: usize,
    pub to: usize,
}

type Raw = Vec<(String, f32, f32)>;
type Entry = (f32, String, Voice, Raw);

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Voice {
    /// 0 untagged, 1 first singer (or everyone), 2 second singer.
    pub agent: u8,
    /// Background vocals; they carry the agent of the line they back.
    pub bg: bool,
}

/// Same directory the daemon uses for its data (credentials, settings, webview profiles, daemon.log).
pub fn data_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("METROLIST_DATA") {
        return d.into();
    }
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
        std::path::PathBuf::from(home).join(".config")
    });
    config_dir(&base)
}

/// `<base>/serafin`, first moving over the folder's old name (`metrolist-desktop`) so settings and sign-ins survive the rename.
/// The daemon does the same on its side (shims DataStore.kt); whichever starts first wins, the other finds the new folder.
fn config_dir(base: &std::path::Path) -> std::path::PathBuf {
    let (dir, old) = (base.join("serafin"), base.join("metrolist-desktop"));
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir
}

/// The daemon's stderr (InnerTubeX/Timber output), truncated each run; the place to look when playback fails.
pub fn log_path() -> std::path::PathBuf {
    data_dir().join("daemon.log")
}

fn log_file() -> Stdio {
    let _ = std::fs::create_dir_all(data_dir());
    std::fs::File::create(log_path()).map_or_else(|_| Stdio::null(), Stdio::from)
}

/// Release layout: `daemon/` (installDist) and `jre/` sit next to the executable; dev falls back to the Gradle build tree.
pub fn exe_dir() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into))
}

/// The login helper, which the daemon also runs to send SoundCloud likes from a real browser session.
pub fn login_helper() -> std::path::PathBuf {
    // Android: the host app points this at the executable it ships in its native library directory.
    if let Some(p) = std::env::var_os("SERAFIN_LOGIN_HELPER") {
        return p.into();
    }
    exe_dir().map(|d| d.join(format!("serafin-login{}", std::env::consts::EXE_SUFFIX))).unwrap_or_default()
}

/// Hidden-webview helper the daemon uses to mint PoTokens; sits next to the executable like the login helper.
fn potoken_helper() -> std::path::PathBuf {
    exe_dir().map(|d| d.join(format!("serafin-potoken{}", std::env::consts::EXE_SUFFIX))).unwrap_or_default()
}

/// Small-footprint JVM settings; keep in step with daemon/build.gradle.kts. `-Xlog` keeps JVM warnings off stdout,
/// whose first line is the handshake. C1-only (`TieredStopAtLevel=1`) saves more but cripples TLS throughput.
// IgnoreUnrecognizedVMOptions: UseCompactObjectHeaders needs JDK 25; the release still bundles a 21 JRE, which would refuse to start on it.
const JVM_ARGS: &[&str] = &["-XX:+UseSerialGC", "-Xms16m", "-Xmx384m", "-XX:MinHeapFreeRatio=10", "-XX:MaxHeapFreeRatio=20", "-XX:+IgnoreUnrecognizedVMOptions", "-XX:+UseCompactObjectHeaders", "-XX:-UsePerfData", "-Xss512k", "-XX:ReservedCodeCacheSize=48m", "-XX:CICompilerCount=2", "-Xlog:disable", "-Xlog:all=warning:stderr"];

fn daemon_command() -> Command {
    let script = if cfg!(windows) { "daemon.bat" } else { "daemon" };
    let bundled = exe_dir().map(|d| d.join("daemon").join("bin").join(script)).filter(|p| p.exists());
    let jre = exe_dir().map(|d| d.join("jre")).filter(|p| p.exists());
    let lib = exe_dir().map(|d| d.join("daemon").join("lib")).filter(|p| p.is_dir());
    let mut cmd = match (&jre, &lib) {
        // Release layout: run java directly. daemon.bat puts every jar on one line and overflows cmd.exe's 8191-char limit
        // ("The input line is too long"); java expands `lib/*` itself. Also means kill() stops the JVM, not just a wrapper.
        (Some(jre), Some(lib)) if std::env::var_os("METROLIST_DAEMON").is_none() => {
            let mut c = Command::new(jre.join("bin").join(format!("java{}", std::env::consts::EXE_SUFFIX)));
            c.args(JVM_ARGS).arg("-cp").arg(lib.join("*")).arg("dev.metrolist.desktop.MainKt");
            c
        }
        _ => {
            let path = std::env::var_os("METROLIST_DAEMON").map(Into::into).or(bundled).unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../daemon/build/install/daemon/bin").join(script)
            });
            Command::new(path)
        }
    };
    if let Some(jre) = jre {
        cmd.env("JAVA_HOME", jre);
    }
    // The daemon's many threads otherwise each get a glibc malloc arena; two keep fragmentation down (~10 MB).
    cmd.env("MALLOC_ARENA_MAX", "2");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// The `{"port":..,"token":..}` line the daemon (on Android, its video server) announces itself with.
fn handshake(line: &str) -> Result<(String, String), String> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| format!("bad handshake {line:?}: {e}"))?;
    Ok((format!("http://127.0.0.1:{}", v["port"]), v["token"].as_str().unwrap_or_default().to_string()))
}

fn engine() -> &'static Arc<Engine> {
    static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let java = Java {
            call: Box::new(ask_daemon),
            // On Android it is part of the app and always there.
            running: Box::new(|| cfg!(target_os = "android") || CONN.get().is_some_and(Result::is_ok)),
            #[cfg(target_os = "android")]
            web: Some(Arc::new(crate::android::web)),
            #[cfg(not(target_os = "android"))]
            web: None,
        };
        Engine::new(data_dir(), login_helper(), java)
    })
}

#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(unreachable_code))]
fn ask_daemon(method: &str, path: &str, body: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "ios")]
    if let ("GET", Some(id)) = (method, path.strip_prefix("/stream/")) {
        return crate::ios::stream(id);
    }
    #[cfg(target_os = "android")]
    return crate::android::ask_daemon(method, path, body);
    let (url, token) = conn()?;
    let r = ureq::request(method, &format!("{url}{path}")).set("X-Metrolist-Token", token);
    let r = match body {
        Some(b) => r.set("Content-Type", "application/json").send_string(&b.to_string()),
        None => r.call(),
    };
    match r {
        Ok(r) if r.status() == 204 => Ok(serde_json::Value::Null),
        Ok(r) => r.into_json().map_err(|e| e.to_string()),
        Err(ureq::Error::Status(_, r)) => Err(r.into_json::<serde_json::Value>().ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| "request failed".into())),
        Err(_) => Err("The playback helper stopped. Restart Serafin.".into()),
    }
}

/// Blocking on first call: starts the daemon and reads its `{"port":..,"token":..}` handshake line.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(unreachable_code))]
fn conn() -> Result<&'static (String, String), String> {
    CONN.get_or_init(|| {
        #[cfg(target_os = "android")]
        return handshake(&crate::android::video_server()?);
        #[cfg(target_os = "ios")]
        return Err("not available on iOS".into()); // an app can't start other programs there
        let mut child = daemon_command().env("METROLIST_LOG", "1").env("SERAFIN_EXIT_ON_STDIN_EOF", "1").env("SERAFIN_POTOKEN_HELPER", potoken_helper()).env("SERAFIN_LOGIN_HELPER", login_helper()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log_file()).spawn().map_err(|e| format!("cannot start daemon: {e}"))?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            // Daemon exited before the handshake: surface its log instead of a bare JSON EOF.
            let err = std::fs::read_to_string(log_path()).unwrap_or_default();
            let tail: Vec<_> = err.lines().rev().take(6).collect();
            return Err(format!("daemon exited at startup: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | ")));
        }
        *DAEMON.lock().unwrap() = Some(child);
        handshake(&line)
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub fn stop() {
    if let Some(mut c) = DAEMON.lock().unwrap().take() {
        let _ = c.kill();
    }
}

fn song(id: &str, vid: &str, title: &str, artist: &str, duration: u32, album: &str, cover: &str) -> Song {
    let [id, video, title, artist, album, cover] = [id, vid, title, artist, album, cover].map(String::from);
    Song { id, video, title, artist, seconds: (duration > 0).then_some(duration), album, cover }
}

/// Blocking; call from a worker thread. `Ok(None)` means no provider has lyrics. `vid` is the YouTube match of another
/// source's song (`id`), for YouTube's providers.
pub fn lyrics(id: &str, vid: &str, title: &str, artist: &str, duration: u32, album: &str, cover: &str, romaji: bool) -> Result<Option<Lyrics>, String> {
    let found = engine().best_lyrics(&song(id, vid, title, artist, duration, album, cover))?;
    Ok(found.map(|(provider, lrc)| lyrics_from_lrc(&provider, &lrc, romaji)))
}

fn lyrics_cache() -> std::path::PathBuf {
    data_dir().join("cache").join("lyrics")
}

/// Asks every provider and calls `on` with the lyrics found so far, richest first (ties keep the provider order), as each
/// one answers. A complete set is cached under `key` (the song, see `data::song_key`) and answers at once next time.
/// ponytail: the cache never expires or shrinks (a few KB a song); add a size cap if it ever matters.
pub fn lyrics_all(key: &str, id: &str, vid: &str, title: &str, artist: &str, duration: u32, album: &str, cover: &str, romaji: bool, mut on: impl FnMut(Vec<Lyrics>)) -> Result<(), String> {
    type Part = (usize, String, String);
    let read = |p: &std::path::Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Vec<Part>>(&b).ok()).filter(|p| !p.is_empty());
    // Sets under the first name have syllables merged into words: they show until the providers have answered again.
    let (path, old) = (lyrics_cache().join(format!("{}.2.json", enc(key))), lyrics_cache().join(format!("{}.json", enc(key))));
    let cached = read(&path);
    let done = cached.is_some();
    let mut parts = cached.or_else(|| read(&old)).unwrap_or_default();
    let mut built: Vec<(usize, Lyrics)> = vec![];
    let mut emit = |parts: &[Part], built: &mut Vec<(usize, Lyrics)>| {
        for (i, provider, lrc) in &parts[built.len()..] {
            built.push((*i, lyrics_from_lrc(provider, lrc, romaji)));
        }
        let mut v: Vec<&(usize, Lyrics)> = built.iter().filter(|(_, l)| !l.lines.is_empty()).collect();
        v.sort_by_key(|(i, l)| (std::cmp::Reverse(richness(l)), *i));
        on(v.into_iter().map(|(_, l)| l.clone()).collect());
    };
    let stale = !parts.is_empty();
    if stale {
        emit(&parts, &mut built);
    }
    if done {
        return Ok(());
    }
    let mut heard = false;
    let asked = engine().lyrics(&song(id, vid, title, artist, duration, album, cover), |i, provider, lrc| {
        heard = true;
        if let Some(at) = parts.iter().position(|p| p.1 == provider) {
            parts.remove(at);
            built.remove(at);
        }
        parts.push((i, provider.into(), lrc));
        emit(&parts, &mut built);
        true
    });
    if !stale {
        asked?;
    }
    // Nothing heard is most likely no connection: ask again next time.
    if heard && std::fs::create_dir_all(lyrics_cache()).and_then(|_| std::fs::write(&path, serde_json::to_vec(&parts).unwrap_or_default())).is_ok() {
        let _ = std::fs::remove_file(&old);
    }
    Ok(())
}

/// Syllable timing beats word timing beats line timing beats none; separate voices break a tie.
fn richness(l: &Lyrics) -> u8 {
    let words = l.words.iter().any(|w| !w.is_empty()) as u8 * 4;
    let voices = l.voices.iter().any(|v| v.bg || v.agent > 1) as u8;
    syllables(l) as u8 * 8 + words + l.synced as u8 * 2 + voices
}

/// Whether any word is timed in parts: two timed pieces with only letters where they meet, so not "uh-" and "huh".
fn syllables(l: &Lyrics) -> bool {
    l.lines.iter().zip(&l.words).any(|((_, text), words)| {
        let chars: Vec<char> = text.chars().collect();
        words.windows(2).any(|w| w[0].to == w[1].from && w[1].from > 0 && chars[w[1].from - 1..].iter().take(2).all(|c| c.is_alphanumeric()))
    })
}

pub fn lyrics_from_lrc(provider: &str, lrc: &str, romaji: bool) -> Lyrics {
    let head = lrc.strip_prefix("[credit:").and_then(|r| r.split_once('\n'));
    let credit = head.and_then(|(c, _)| {
        let mut c = c.trim_end().strip_suffix(']')?.splitn(3, '|').map(String::from);
        Some(Credit { video: c.next()?, key: c.next()?, name: c.next()? })
    });
    let (lines, voices, words, synced) = parse_lrc(&latin_lookalikes(head.map_or(lrc, |h| h.1)));
    let romaji = if romaji { post_json("/romanize", &lines.iter().map(|l| &l.1).collect::<Vec<_>>()).unwrap_or_default() } else { vec![] };
    Lyrics { provider: provider.into(), lines, synced, voices, words, romaji, credit }
}

/// Some lyrics have Cyrillic or Greek letters in place of Latin ones that look the same, and odd spaces. The app's font has
/// neither, so they came out thin and wide from another. Puts the Latin letters back in lines that have
/// some and whose other letters are all such doubles; a line really in Cyrillic or Greek has letters that are not.
fn latin_lookalikes(lrc: &str) -> String {
    const FROM: &str = "аеорсухіјѕһԁԛԝёАВЕКМНОРСТУХІЈЅЁοΑΒΕΖΗΙΚΜΝΟΡΤΥΧ";
    const TO: &str = "aeopcyxijshdqwëABEKMHOPCTYXIJSËoABEZHIKMNOPTYX";
    let latin = |c: char| FROM.chars().position(|f| f == c).and_then(|i| TO.chars().nth(i));
    let foreign = |c: char| matches!(c, '\u{370}'..='\u{52f}') && c.is_alphabetic();
    let fix = |line: &str| {
        let swap = line.chars().any(foreign) && line.chars().any(|c| c.is_ascii_alphabetic()) && line.chars().all(|c| !foreign(c) || latin(c).is_some());
        line.chars().map(|c| if matches!(c, '\u{2000}'..='\u{200a}') { ' ' } else if swap { latin(c).unwrap_or(c) } else { c }).collect::<String>()
    };
    lrc.lines().map(fix).collect::<Vec<_>>().join("\n")
}

fn stamp(tag: &str) -> Option<f32> {
    let (a, rest) = tag.trim().split_once(':')?;
    let val = match rest.rsplit_once(':') {
        // `[mm:ss:xx]`, as some files have it; hours come with a fraction.
        Some((b, c)) if !c.contains(['.', ',']) => a.parse::<f32>().ok()? * 60. + b.parse::<f32>().ok()? + c.parse::<f32>().ok()? / 100.,
        Some((b, c)) => a.parse::<f32>().ok()? * 3600. + b.parse::<f32>().ok()? * 60. + c.replace(',', ".").parse::<f32>().ok()?,
        None => a.parse::<f32>().ok()? * 60. + rest.replace(',', ".").parse::<f32>().ok()?,
    };
    (val.is_finite() && val >= 0.).then_some(val)
}

fn agent_id(id: &str) -> u8 {
    if id == "v2" { 2 } else { 1 }
}

/// Strips the providers' voice markers (`{agent:v2}`, `{bg}`, `v2:`) off a line's text.
fn voice_tags(mut rest: &str) -> (&str, Voice) {
    let mut v = Voice::default();
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("{bg}") {
            (v.bg, rest) = (true, r);
        } else if let Some((id, r)) = rest.strip_prefix("{agent:").and_then(|r| r.split_once('}')) {
            (v.agent, rest) = (agent_id(id), r);
        } else if let Some((id, r)) = rest.split_once(':').filter(|(id, _)| id.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) {
            (v.agent, rest) = (agent_id(id), r);
        } else {
            return (rest, v);
        }
    }
}

/// LRC (`[mm:ss.xx]text`, several stamps per line allowed, `<..>` word tags parsed) or plain text, with the voice of each line.
fn parse_lrc(lrc: &str) -> (Vec<(f32, String)>, Vec<Voice>, Vec<Vec<Word>>, bool) {
    struct Parsed {
        start: f32,
        text: String,
        voice: Voice,
        words: Raw,
        timed: bool,
        end: Option<f32>,
    }
    let mut parsed: Vec<Parsed> = vec![];
    for raw in lrc.lines() {
        let (mut rest, mut stamps) = (raw.trim(), vec![]);
        // A word-timed block (`<word:start:end|..>`) belongs to the lyric line immediately before it.
        if let Some(words) = rest.strip_prefix('<').and_then(|r| r.strip_suffix('>')) {
            let raw: Raw = words
                .split('|')
                .filter_map(|w| {
                    let mut p = w.rsplitn(3, ':');
                    let (e, s): (f32, f32) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
                    (s.is_finite() && e.is_finite()).then(|| (p.next().unwrap_or_default().to_string(), s, e))
                })
                .collect();
            if let Some(l) = parsed.last_mut().filter(|l| !l.text.is_empty() && l.words.is_empty()) {
                l.end = raw.iter().filter(|(_, s, e)| e >= s).map(|(_, _, e)| *e).reduce(f32::max);
                l.words = raw;
            }
            continue;
        }
        // Paxsenix's `[bg: <mm:ss.xx>word..]` line is timed by its first word tag.
        let bg_line = rest.strip_prefix("[bg:").and_then(|r| r.strip_suffix(']'));
        if let Some(r) = bg_line {
            rest = r.trim();
            stamps.extend(rest.strip_prefix('<').and_then(|r| r.split_once('>')).and_then(|(t, _)| stamp(t)));
        }
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if let Some(s) = stamp(tag) {
                rest = after;
                stamps.push(s);
            } else if stamps.is_empty() {
                // Metadata tags like [ar:..] at the start of an untimed line carry no lyric text.
                rest = "";
                break;
            } else {
                // After a timestamp, `[Chorus]` / `[All]` etc. is lyric text, not a metadata header.
                break;
            }
        }
        let (rest, mut voice) = if stamps.is_empty() { (rest, Voice::default()) } else { voice_tags(rest) };
        voice.bg |= bg_line.is_some();
        // `<mm:ss.xx>word` tags time the words of the line inline; each word ends where the next begins.
        let mut text = String::new();
        let mut inline: Raw = vec![];
        let mut tag: Option<String> = None;
        for ch in rest.chars() {
            match (ch, &mut tag) {
                ('<', None) => tag = Some(String::new()),
                ('>', Some(t)) => {
                    if let Some(s) = stamp(t) {
                        if let Some(w) = inline.last_mut() { w.2 = s; }
                        inline.push((String::new(), s, f32::NAN));
                    }
                    tag = None;
                }
                (c, Some(t)) => t.push(c),
                (c, None) => {
                    text.push(c);
                    if let Some(w) = inline.last_mut() { w.0.push(c); }
                }
            }
        }
        let mut text = text.trim();
        if voice.bg {
            text = text.strip_prefix('(').unwrap_or(text);
            text = text.strip_suffix(')').unwrap_or(text);
        }
        let text = text.to_string();
        if stamps.is_empty() {
            parsed.push(Parsed { start: 0., text, voice, words: vec![], timed: false, end: None });
        } else {
            parsed.extend(stamps.into_iter().map(|s| Parsed { start: s, text: text.clone(), voice, words: inline.clone(), timed: true, end: None }));
        }
    }

    // Lyrics are only genuinely synced if most non-empty lines carry timestamps and (for multi-line lyrics)
    // they aren't all stuck at the exact same timestamp (e.g. `[00:00.00]` on every line from unsynced sources).
    let non_empty = parsed.iter().filter(|l| !l.text.is_empty()).count();
    let timed_non_empty = parsed.iter().filter(|l| l.timed && !l.text.is_empty()).count();
    let first_t = parsed.iter().find(|l| l.timed && !l.text.is_empty()).map(|l| l.start);
    let has_progression = non_empty <= 1 || first_t.is_some_and(|t0| parsed.iter().any(|l| l.timed && !l.text.is_empty() && (l.start - t0).abs() > 1e-3));
    let synced = timed_non_empty > 0 && timed_non_empty * 2 >= non_empty && has_progression;

    let mut out: Vec<Entry> = vec![];
    if synced {
        // Drop untimed lines in a synced track (metadata remnants / blank lines) before sorting.
        parsed.retain(|l| l.timed);
        parsed.sort_by(|a, b| a.start.total_cmp(&b.start));

        // Fill inline `<mm:ss.xx>` last-word NaN end times from the next entry strictly after that word's start.
        for i in 0..parsed.len() {
            if let Some(last_start) = parsed[i].words.last().filter(|w| w.2.is_nan()).map(|w| w.1) {
                let end = parsed[i + 1..].iter().find(|n| !n.voice.bg && n.start > last_start).map_or(last_start + 1., |n| n.start);
                for w in &mut parsed[i].words {
                    if w.2.is_nan() {
                        w.2 = end;
                    }
                }
            }
        }

        // Insert instrumental breaks (empty lines) only during genuine >= 4s silences where NO earlier
        // word-timed line (main or bg) is still singing, and a sung non-bg line follows.
        let mut covered_until: f32 = 0.;
        for i in 0..parsed.len() {
            let next_lyric = parsed[i + 1..].iter().find(|n| !n.text.is_empty()).map(|n| n.start);
            let has_next_main = parsed[i + 1..].iter().any(|n| !n.text.is_empty() && !n.voice.bg);
            if !parsed[i].text.is_empty() {
                covered_until = covered_until.max(parsed[i].start);
                if let Some(end) = parsed[i].end {
                    covered_until = covered_until.max(end);
                }
                out.push((parsed[i].start, parsed[i].text.clone(), parsed[i].voice, parsed[i].words.clone()));
                if parsed[i].end.is_some() && has_next_main && next_lyric.is_some_and(|nt| nt - covered_until >= 4.) && out.last().is_some_and(|l| !l.1.is_empty()) {
                    out.push((covered_until, String::new(), Voice::default(), vec![]));
                }
            } else {
                // Explicit bare LRC timestamp (`[mm:ss.xx]`): valid break only if nothing is still singing past it.
                let s = parsed[i].start;
                if s >= covered_until && has_next_main && next_lyric.is_some_and(|nt| nt - s >= 4.) && out.last().is_some_and(|l| !l.1.is_empty()) {
                    out.push((s, String::new(), Voice::default(), vec![]));
                }
            }
        }
        if out.first().is_some_and(|l| l.0 >= 4. && !l.1.is_empty()) {
            out.insert(0, (0., String::new(), Voice::default(), vec![]));
        }
    } else {
        for l in parsed {
            if !l.text.is_empty() {
                out.push((0., l.text, Voice::default(), vec![]));
            }
        }
    }
    let mut lead = 0;
    for l in &mut out {
        if !l.2.bg {
            lead = l.2.agent;
        } else if l.2.agent == 0 {
            l.2.agent = lead;
        }
    }
    let voices = out.iter().map(|l| l.2).collect();
    let words = out.iter().map(|l| align_words(&l.1, &l.3, l.2.bg)).collect();
    (out.into_iter().map(|l| (l.0, l.1)).collect(), voices, words, synced)
}

/// Maps each timed word onto the chars of the line's text, so the line is laid out (and wrapped) as one piece. A word runs up
/// to the next one, so punctuation stays with its word. Empty when the words do not spell the text: the line is timed whole.
fn align_words(text: &str, raw: &Raw, bg: bool) -> Vec<Word> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = vec![];
    let mut at = 0;
    for (w, s, e) in raw {
        let w: Vec<char> = w.trim().trim_matches(|c| bg && (c == '(' || c == ')')).chars().collect();
        if w.is_empty() || e < s { continue }
        let Some(i) = (at..(chars.len() + 1).saturating_sub(w.len())).find(|&i| chars[i..i + w.len()] == w[..]) else { return vec![] };
        found.push((*s, *e, i));
        at = i + w.len();
    }
    (0..found.len()).map(|k| {
        let (s, e, i) = found[k];
        let next = found.get(k + 1).map_or(chars.len(), |n| n.2);
        let to = (i..next).rfind(|&j| !chars[j].is_whitespace()).map_or(i, |j| j + 1);
        Word { s, e, from: if k == 0 { 0 } else { i }, to }
    }).collect()
}

/// Percent-encodes a query value.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn call<T: serde::de::DeserializeOwned>(method: &str, path: &str, body: &serde_json::Value) -> Result<T, String> {
    serde_json::from_value(engine().call(method, path, body)?).map_err(|e| e.to_string())
}

/// Blocking, like all of these: call from a worker thread.
pub fn get<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    call("GET", path, &serde_json::Value::Null)
}

/// URL of a song's video-only stream starting at `start_ms`, and the token its request must carry (for ffmpeg to fetch).
#[cfg(feature = "video")]
pub fn video_url(id: &str, start_ms: u64, max_height: u32) -> Result<(String, String), String> {
    let (url, token) = conn()?;
    Ok((format!("{url}/video/{}?startMs={start_ms}&maxHeight={max_height}", enc(id)), token.clone()))
}

pub fn post(path: &str) -> Result<(), String> {
    engine().call("POST", path, &serde_json::Value::Null).map(drop)
}

pub fn post_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    call("POST", path, &serde_json::to_value(body).map_err(|e| e.to_string())?)
}

pub fn delete(path: &str) -> Result<(), String> {
    engine().call("DELETE", path, &serde_json::Value::Null).map(drop)
}

pub fn delete_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    call("DELETE", path, &serde_json::Value::Null)
}

pub fn put_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    call("PUT", path, &serde_json::to_value(body).map_err(|e| e.to_string())?)
}

/// For the calls whose answer is empty.
pub fn send_json_ok<B: serde::Serialize>(method: &str, path: &str, body: &B) -> Result<(), String> {
    engine().call(method, path, &serde_json::to_value(body).map_err(|e| e.to_string())?).map(drop)
}

pub fn set_image(kind: &str, id: &str, mime: &str, bytes: &[u8]) -> Result<(), String> {
    engine().set_image(kind, id, mime, bytes)
}

/// `/auth/status`, noting whether Spotify may stream.
pub fn status() -> Result<Status, String> {
    let status: Status = get("/auth/status")?;
    // A check that couldn't reach Spotify keeps the last answer.
    if let Some(premium) = status.spotify.premium.or((!status.spotify.logged_in).then_some(true)) {
        crate::spotify::set_premium(premium);
    }
    Ok(status)
}

#[derive(serde::Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Service {
    pub logged_in: bool,
    pub user: Option<User>,
    pub error: Option<String>,
    /// Spotify only; None while unknown.
    pub premium: Option<bool>,
}

#[derive(serde::Deserialize, Clone, Default)]
#[serde(default)]
pub struct User {
    pub name: String,
    pub subtitle: Option<String>,
    #[serde(rename = "avatarUrl")]
    pub avatar_url: Option<String>,
}

#[derive(serde::Deserialize, Clone, Default)]
pub struct Status {
    pub youtube: Service,
    pub spotify: Service,
}

/// Opens a service's web page to approve this app on: the browser, or on Android the sign-in sheet.
pub fn approve_page(ctx: &eframe::egui::Context, service: &str, page: &str) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = ctx;
        let at = engine().address()?;
        return crate::host::start_login(service, page, &at.url, &at.token);
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = service;
        ctx.open_url(eframe::egui::OpenUrl::new_tab(page));
        Ok(())
    }
}

/// Blocking: opens the login helper window (the credentials go straight from it to the engine).
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(unreachable_code))]
pub fn sign_in(svc: &str) -> Result<(), String> {
    let serafin_engine::server::Address { url, token } = &engine().address()?;
    #[cfg(target_os = "android")]
    return match svc {
        "youtube" | "soundcloud" => crate::android::sign_in(svc, url, token),
        "spotify" => {
            crate::spotify::stop();
            spotify_webview_sign_in(url, token)
        }
        _ => Err("This sign-in isn't available on Android yet".into()),
    };
    #[cfg(target_os = "ios")]
    return match svc {
        "youtube" | "soundcloud" => crate::ios::sign_in(svc, url, token),
        "spotify" => {
            crate::spotify::stop();
            spotify_ios_sign_in(url, token)
        }
        _ => Err(format!("This sign-in isn't available on {} yet", crate::ios::device())),
    };
    if svc == "spotify" {
        crate::spotify::stop();
    }
    let helper = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(format!("serafin-login{}", std::env::consts::EXE_SUFFIX)))).unwrap_or_else(|| "serafin-login".into());
    let st = Command::new(&helper).arg(svc).env("METROLIST_URL", url).env("METROLIST_TOKEN", token).status().map_err(|e| format!("cannot start login helper {} (build it: cargo build -p serafin-login): {e}", helper.display()))?;
    match st.code() {
        Some(0) => Ok(()),
        // serafin-login: the Spotify browser callback port is taken (another Spotify client waiting for its own sign-in).
        Some(3) => Err("Port 8898 is in use. Close other Spotify apps and try again.".into()),
        _ => Err("sign-in cancelled".into()),
    }
}

/// Android: the helper prints librespot's "Browse to: <url>" line instead of opening a browser; the app shows that page in its own
/// WebView (LoginActivity). Spotify then calls back to the helper's localhost listener, which the same WebView loads, and the
/// page is closed when the helper exits. The helper's stderr goes to `spotify-login.log` in the data folder.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn spotify_webview_sign_in(url: &str, token: &str) -> Result<(), String> {
    let log = data_dir().join("spotify-login.log");
    let stderr = std::fs::File::create(&log).map_or_else(|_| Stdio::null(), Stdio::from);
    let mut child = Command::new(login_helper()).arg("spotify").env("METROLIST_URL", url).env("METROLIST_TOKEN", token).env("METROLIST_DATA", data_dir()).stdout(Stdio::piped()).stderr(stderr).spawn().map_err(|e| format!("cannot start the Spotify helper: {e}"))?;
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(link) = line.strip_prefix("Browse to: ") {
                let _ = tx.send(link.trim().to_string());
            }
        }
    });
    let code = loop {
        if let Ok(link) = rx.try_recv() {
            #[cfg(target_os = "android")]
            let _ = crate::android::start_login("spotify", &link, "", "");
            #[cfg(not(target_os = "android"))]
            let _ = link;
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st.code();
        }
        #[cfg(target_os = "android")]
        if crate::android::login_state() == 2 {
            let _ = child.kill(); // the page was closed before the sign-in finished
            return Err("sign-in cancelled".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    #[cfg(target_os = "android")]
    crate::android::finish_login(code == Some(0));
    match code {
        Some(0) => Ok(()),
        Some(3) => Err("Port 8898 is in use. Close other Spotify apps and try again.".into()),
        _ => {
            let why = std::fs::read_to_string(&log).ok().and_then(|t| t.lines().last().map(str::to_owned)).filter(|l| !l.is_empty());
            Err(why.map_or_else(|| "sign-in cancelled".into(), |w| format!("Spotify sign-in failed: {w}")))
        }
    }
}

/// iOS: the approval page in the app's own web view, calling back to a listener in this process.
#[cfg(target_os = "ios")]
fn spotify_ios_sign_in(url: &str, token: &str) -> Result<(), String> {
    let done = serafin_login::spotify::authorize(|| crate::ios::login_state() == 2, |page| crate::ios::start_login("spotify", page, "", ""))
        .and_then(|login| ureq::post(&format!("{url}/auth/spotify")).set("X-Metrolist-Token", token).send_json(serde_json::json!({ "login": login })).map(drop).map_err(|e| e.to_string()));
    crate::ios::finish_login(done.is_ok());
    done
}

static AVATARS: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);

/// The account picture for `key`: a fresh `url` is remembered (in `avatars.json`) and returned; without one, the last remembered
/// picture, so a service that is slow, down or has dropped the picture's source doesn't blank it. Sign-out forgets it.
pub fn avatar_for(key: &str, url: Option<&str>) -> Option<String> {
    let mut g = AVATARS.lock().unwrap();
    let path = data_dir().join("avatars.json");
    let map = g.get_or_insert_with(|| std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    match url {
        Some(u) if map.get(key).map(String::as_str) != Some(u) => {
            map.insert(key.into(), u.into());
            let _ = std::fs::write(&path, serde_json::to_vec(map).unwrap_or_default());
            Some(u.into())
        }
        Some(u) => Some(u.into()),
        None => map.get(key).cloned(),
    }
}

pub fn forget_avatar(key: &str) {
    let mut g = AVATARS.lock().unwrap();
    if let Some(map) = g.as_mut().filter(|m| m.contains_key(key)) {
        map.remove(key);
        let _ = std::fs::write(data_dir().join("avatars.json"), serde_json::to_vec(map).unwrap_or_default());
    }
}

/// Blocking: drops the stored credentials and the webview profile.
pub fn sign_out(svc: &str) -> Result<(), String> {
    forget_avatar(svc);
    if svc == "spotify" {
        crate::spotify::stop();
    }
    delete(&format!("/auth/{svc}"))?;
    let _ = std::fs::remove_dir_all(data_dir().join("webview").join(svc));
    // Android keeps sign-ins in the app's shared WebView cookie jar instead of a profile folder.
    #[cfg(target_os = "android")]
    crate::android::clear_webview(svc);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn voice_tags_become_voices_not_text() {
        let (lines, voices, _, synced) = super::parse_lrc("[00:01.00]{agent:v1}one\n<one:1:2>\n[00:02.00]{bg}(ooh)\n[00:03.00]{agent:v2}two\n[bg: <00:04.00>yeah<00:05.00>]\n[00:06.00]v1000: <00:06.00>all");
        assert!(synced);
        let got: Vec<_> = lines.iter().zip(&voices).map(|(l, v)| (l.1.as_str(), v.agent, v.bg)).collect();
        assert_eq!(got, [("one", 1, false), ("ooh", 1, true), ("two", 2, false), ("yeah", 2, true), ("all", 1, false)]);
    }

    #[test]
    fn words_map_onto_the_line_text() {
        let (lines, _, words, _) = super::parse_lrc("[00:01.00]Hello, big world\n<Hel:1:1.2|lo,:1.2:1.5|big:1.6:2|world:2:3>\n[00:05.00]<00:05.00>one <00:05.50>two");
        let span = |i: usize| words[i].iter().map(|w| (w.s, lines[i].1.chars().skip(w.from).take(w.to - w.from).collect::<String>())).collect::<Vec<_>>();
        assert_eq!(span(0), [(1., "Hel".into()), (1.2, "lo,".into()), (1.6, "big".into()), (2., "world".into())]);
        assert_eq!(span(1), [(5., "one".into()), (5.5, "two".into())]);
    }

    #[test]
    fn word_timed_silences_become_breaks() {
        let (lines, _, _, _) = super::parse_lrc("[00:01.00]one\n<one:1.0:2.5>\n[00:04.00]two\n<two:4.0:5.0>\n[00:20.00]three\n<three:20.0:21.0>");
        let got: Vec<_> = lines.iter().map(|l| (l.0, l.1.as_str())).collect();
        assert_eq!(got, [(1., "one"), (4., "two"), (5., ""), (20., "three")]);
    }

    #[test]
    fn overlapping_lines_and_bg_do_not_inject_mid_line_breaks() {
        // Main line sings 10..18 while its nested bg finishes at 12.5; next line starts at 19.
        let (lines, _, _, synced) = super::parse_lrc(
            "[00:10.00]hold long\n<hold:10.0:12.0|long:12.0:18.0>\n[00:10.00]{bg}(ooh)\n<(ooh):10.5:12.5>\n[00:19.00]next\n<next:19.0:20.0>\n[00:35.00]",
        );
        assert!(synced);
        let got: Vec<_> = lines.iter().map(|l| (l.0, l.1.as_str())).collect();
        // Intro break at 0, then NO break at 12.5 during `hold long` and NO trailing break at 20.0 before bare [00:35.00].
        assert_eq!(got, [(0., ""), (10., "hold long"), (10., "ooh"), (19., "next")]);

        // Overlapping duet: line 1 ends at 14 while line 2 sings 12..20, line 3 starts at 21 -> no break at 14.
        let (lines, _, _, _) = super::parse_lrc(
            "[00:10.00]first\n<first:10.0:14.0>\n[00:12.00]second\n<second:12.0:20.0>\n[00:21.00]third\n<third:21.0:22.0>",
        );
        let got: Vec<_> = lines.iter().map(|l| (l.0, l.1.as_str())).collect();
        assert_eq!(got, [(0., ""), (10., "first"), (12., "second"), (21., "third")]);

        // Bracketed text after a timestamp must stay lyric text instead of turning into a bare break.
        let (lines, _, _, _) = super::parse_lrc("[00:01.00][All] sing\n[00:08.00]more");
        let got: Vec<_> = lines.iter().map(|l| (l.0, l.1.as_str())).collect();
        assert_eq!(got, [(1., "[All] sing"), (8., "more")]);
    }

    #[test]
    fn overlapping_lines_stay_lit_until_their_own_end() {
        let l = super::lyrics_from_lrc(
            "x",
            "[00:01.00]{agent:v1}first\n<fir:1:3|st:3:6>\n[00:02.00]{bg}(ooh)\n<(ooh):2:3>\n[00:04.00]{agent:v2}second\n<second:4:8>\n[00:07.80]{agent:v1}third\n<third:7.8:9>",
            false,
        );
        let lit = |pos: f32| (0..l.lines.len()).filter(|&i| l.active(i, l.current(pos), pos)).map(|i| l.lines[i].1.as_str()).collect::<Vec<_>>();
        assert_eq!(lit(0.5), [""; 0]);
        assert_eq!(lit(1.5), ["first"]);
        // The second has begun and is the current line; the first is in the middle of its last syllable.
        assert_eq!(l.current(5.), Some(2));
        assert_eq!(lit(5.), ["first", "ooh", "second"]);
        assert_eq!(l.held(2, 5.), Some(0));
        assert_eq!(lit(6.), ["second"]);
        assert_eq!(l.held(2, 6.), None);
        // An overlap of a moment lights both but does not hold the scrolling.
        assert_eq!(lit(7.9), ["second", "third"]);
        assert_eq!(l.held(3, 7.9), None);
        // Without word timing nothing says when a line ends: the next one takes over.
        let l = super::lyrics_from_lrc("x", "[00:01.00]one\n[00:02.00]two", false);
        assert!(!l.active(0, l.current(2.5), 2.5) && l.active(1, l.current(2.5), 2.5));
    }

    #[test]
    fn lookalike_letters_become_latin_only_in_latin_lines() {
        let l = super::lyrics_from_lrc("x", "[00:01.00]{agent:v1}your ars\u{435}nal\n<your:1:2|ars\u{435}:2:3|nal:3:4>\n[00:05.00]I\u{2005}love\n[00:06.00]я люблю rock\n[00:07.00]осё", false);
        let lines: Vec<_> = l.lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(lines, ["your arsenal", "I love", "я люблю rock", "осё"]);
        // The timing still finds its words.
        assert_eq!(l.words[0].iter().map(|w| (w.from, w.to)).collect::<Vec<_>>(), [(0, 4), (5, 9), (9, 12)]);
        // Every letter has its double.
        assert_eq!(super::latin_lookalikes("x аеорсухіјѕһԁԛԝёАВЕКМНОРСТУХІЈЅЁοΑΒΕΖΗΙΚΜΝΟΡΤΥΧ"), "x aeopcyxijshdqwëABEKMHOPCTYXIJSËoABEZHIKMNOPTYX");
    }

    #[test]
    fn stamps_with_three_parts() {
        assert_eq!(super::stamp("00:12:50"), Some(12.5));
        assert_eq!(super::stamp("1:02:03.5"), Some(3723.5));
    }

    #[test]
    fn all_zero_timestamps_fall_back_to_unsynced() {
        let (lines, _, _, synced) = super::parse_lrc("[00:00.00]line one\n[00:00.00]line two\n[00:00.00]line three");
        assert!(!synced);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn old_config_folder_moves_to_the_new_name_once() {
        let base = std::env::temp_dir().join(format!("serafin-cfg-test-{}", std::process::id()));
        let old = base.join("metrolist-desktop");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("credentials.json"), "x").unwrap();
        let dir = super::config_dir(&base);
        assert_eq!(dir, base.join("serafin"));
        assert!(dir.join("credentials.json").exists() && !old.exists());
        std::fs::create_dir_all(&old).unwrap(); // a new folder already exists: the stray old one is left alone
        super::config_dir(&base);
        assert!(old.exists());
        let _ = std::fs::remove_dir_all(base);
    }
}

#[cfg(test)]
mod richness_tests {
    use super::*;

    #[test]
    fn syllable_timing_beats_word_timing_beats_line_timing_beats_plain() {
        let plain = lyrics_from_lrc("a", "hello\nworld", false);
        let line = lyrics_from_lrc("b", "[00:01.00]hello\n[00:02.00]world", false);
        let word = lyrics_from_lrc("c", "[00:01.00]<00:01.00>hello <00:01.50>uh-<00:01.70>huh\n[00:02.00]{agent:v2}<00:02.00>world", false);
        let syllable = lyrics_from_lrc("d", "[00:01.00]hello\n<hel:1:1.5|lo:1.5:2>\n[00:02.00]world", false);
        assert!(richness(&syllable) > richness(&word));
        assert!(richness(&word) > richness(&line) && richness(&line) > richness(&plain));
    }
}
