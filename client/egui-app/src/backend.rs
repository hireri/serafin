//! Daemon client: spawns the JVM daemon on first use and drives the local Metrolist/Serafin daemon HTTP API.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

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

/// The Kotlin daemon runs inside this process (DaemonService) and publishes its port and token in a file.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn android_handshake() -> Result<(String, String), String> {
    let path = data_dir().join("daemon.json");
    for _ in 0..300 {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let v: serde_json::Value = serde_json::from_str(text.trim()).map_err(|e| format!("bad handshake {text:?}: {e}"))?;
            return Ok((format!("http://127.0.0.1:{}", v["port"]), v["token"].as_str().unwrap_or_default().to_string()));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("the daemon service did not start".into())
}

/// Blocking on first call: starts the daemon and reads its `{"port":..,"token":..}` handshake line.
fn conn() -> Result<&'static (String, String), String> {
    CONN.get_or_init(|| {
        if cfg!(target_os = "android") {
            return android_handshake();
        }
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
        let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| format!("bad handshake {line:?}: {e}"))?;
        Ok((format!("http://127.0.0.1:{}", v["port"]), v["token"].as_str().unwrap_or_default().to_string()))
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub fn stop() {
    if let Some(mut c) = DAEMON.lock().unwrap().take() {
        let _ = c.kill();
    }
}

/// Blocking; call from a worker thread. `Ok(None)` means no provider has lyrics. `vid` is the YouTube match of another
/// source's song (`id`), for YouTube's providers.
pub fn lyrics(id: &str, vid: &str, title: &str, artist: &str, duration: u32, album: &str, cover: &str, romaji: bool) -> Result<Option<Lyrics>, String> {
    let (url, token) = conn()?;
    let r = ureq::get(&format!("{url}/lyrics")).set("X-Metrolist-Token", token)
        .query("id", id).query("vid", vid).query("title", title).query("artist", artist).query("duration", &duration.to_string()).query("album", album).query("cover", cover).call();
    match r {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
            let (provider, lrc) = (v["provider"].as_str().unwrap_or_default(), v["lrc"].as_str().unwrap_or_default());
            Ok(Some(lyrics_from_lrc(provider, lrc, romaji)))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn lyrics_cache() -> std::path::PathBuf {
    data_dir().join("cache").join("lyrics")
}

/// Asks every provider and calls `on` with the lyrics found so far, richest first (ties keep the provider order), as each
/// one answers. A complete set is cached under `key` (the song, see `data::song_key`) and answers at once next time.
/// ponytail: the cache never expires or shrinks (a few KB a song); add a size cap if it ever matters.
pub fn lyrics_all(key: &str, id: &str, vid: &str, title: &str, artist: &str, duration: u32, album: &str, cover: &str, romaji: bool, mut on: impl FnMut(Vec<Lyrics>)) -> Result<(), String> {
    let path = lyrics_cache().join(format!("{}.json", enc(key)));
    let mut parts: Vec<(usize, String, String)> = vec![];
    let cached: Option<Vec<(usize, String, String)>> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|p: &Vec<_>| !p.is_empty());
    let mut built: Vec<(usize, Lyrics)> = vec![];
    let mut emit = |parts: &[(usize, String, String)], built: &mut Vec<(usize, Lyrics)>| {
        for (i, provider, lrc) in &parts[built.len()..] {
            built.push((*i, lyrics_from_lrc(provider, lrc, romaji)));
        }
        let mut v: Vec<&(usize, Lyrics)> = built.iter().filter(|(_, l)| !l.lines.is_empty()).collect();
        v.sort_by_key(|(i, l)| (std::cmp::Reverse(richness(l)), *i));
        on(v.into_iter().map(|(_, l)| l.clone()).collect());
    };
    if let Some(p) = cached {
        emit(&p, &mut built);
        return Ok(());
    }
    let (url, token) = conn()?;
    let r = ureq::get(&format!("{url}/lyrics")).set("X-Metrolist-Token", token)
        .query("all", "1").query("id", id).query("vid", vid).query("title", title).query("artist", artist).query("duration", &duration.to_string()).query("album", album).query("cover", cover)
        .call().map_err(|e| e.to_string())?;
    for line in BufReader::new(r.into_reader()).lines() {
        let Ok(v) = line.map_err(|e| e.to_string()).and_then(|l| serde_json::from_str::<serde_json::Value>(&l).map_err(|e| e.to_string())) else { return if parts.is_empty() { Err("lyrics stream broke".into()) } else { Ok(()) } };
        parts.push((v["i"].as_u64().unwrap_or(0) as usize, v["provider"].as_str().unwrap_or_default().into(), v["lrc"].as_str().unwrap_or_default().into()));
        emit(&parts, &mut built);
    }
    if !parts.is_empty() {
        let _ = std::fs::create_dir_all(lyrics_cache()).and_then(|_| std::fs::write(&path, serde_json::to_vec(&parts).unwrap_or_default()));
    }
    Ok(())
}

/// Word timing beats line timing beats none; separate voices break a tie.
fn richness(l: &Lyrics) -> u8 {
    let words = l.words.iter().any(|w| !w.is_empty()) as u8 * 4;
    let voices = l.voices.iter().any(|v| v.bg || v.agent > 1) as u8;
    words + l.synced as u8 * 2 + voices
}

pub fn lyrics_from_lrc(provider: &str, lrc: &str, romaji: bool) -> Lyrics {
    let (lines, voices, words, synced) = parse_lrc(lrc);
    let romaji = if romaji { post_json("/romanize", &lines.iter().map(|l| &l.1).collect::<Vec<_>>()).unwrap_or_default() } else { vec![] };
    Lyrics { provider: provider.into(), lines, synced, voices, words, romaji }
}

fn stamp(tag: &str) -> Option<f32> {
    tag.split_once(':').and_then(|(m, s)| Some(m.parse::<f32>().ok()? * 60. + s.parse::<f32>().ok()?))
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

/// LRC (`[mm:ss.xx]text`, several stamps per line allowed, `<..>` word tags dropped) or plain text, with the voice of each line.
fn parse_lrc(lrc: &str) -> (Vec<(f32, String)>, Vec<Voice>, Vec<Vec<Word>>, bool) {
    let mut out: Vec<Entry> = vec![];
    let mut synced = false;
    for raw in lrc.lines() {
        let (mut rest, mut stamps) = (raw.trim(), vec![]);
        // A word-timed line (`<word:start:end|..>`) ends where its last word does: a bare stamp there, so a long silence
        // before the next line becomes a break like an LRC one.
        if let Some(words) = rest.strip_prefix('<').and_then(|r| r.strip_suffix('>')) {
            let raw: Raw = words.split('|').filter_map(|w| {
                let mut p = w.rsplitn(3, ':');
                let (e, s) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
                Some((p.next()?.to_string(), s, e))
            }).collect();
            if let Some(l) = out.last_mut().filter(|l| !l.1.is_empty() && l.3.is_empty()) {
                l.3 = raw;
            }
            out.extend(words.rsplit(':').next().and_then(|e| e.parse::<f32>().ok()).map(|end| (end, String::new(), Voice::default(), vec![])));
            continue;
        }
        // Paxsenix's `[bg: <mm:ss.xx>word..]` line is timed by its first word tag.
        let bg_line = rest.strip_prefix("[bg:").and_then(|r| r.strip_suffix(']'));
        if let Some(r) = bg_line {
            rest = r.trim();
            stamps.extend(rest.strip_prefix('<').and_then(|r| r.split_once('>')).and_then(|(t, _)| stamp(t)));
        }
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let stamp = stamp(tag);
            // Metadata tags like [ar:..] carry no lyric text.
            rest = if stamp.is_some() { after } else { "" };
            stamps.extend(stamp);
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
            out.push((0., text, voice, vec![]));
        } else {
            synced = true;
            out.extend(stamps.into_iter().map(|s| (s, text.clone(), voice, inline.clone())));
        }
    }
    if synced {
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        // A bare timestamp marks an instrumental break (BitChord's `withInstrumentalGaps`): breaks under 4s, repeated ones and
        // ones with no line after them are dropped, and a long run-up before the first line gets its own.
        let all = std::mem::take(&mut out);
        for (i, (s, t, v, w)) in all.iter().enumerate() {
            let gap = t.is_empty() && all.get(i + 1).is_some_and(|n| n.0 - s >= 4.) && out.last().is_some_and(|l: &Entry| !l.1.is_empty());
            if !t.is_empty() || gap {
                // The last inline word has no tag after it: it ends with the line.
                let end = all.get(i + 1).map_or(s + 1., |n| n.0);
                out.push((*s, t.clone(), *v, w.iter().map(|(x, a, b)| (x.clone(), *a, if b.is_nan() { end } else { *b })).collect()));
            }
        }
        if out.first().is_some_and(|l| l.0 >= 4. && !l.1.is_empty()) {
            out.insert(0, (0., String::new(), Voice::default(), vec![]));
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

/// Blocking GET of a daemon JSON endpoint; call from a worker thread.
pub fn get<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let (url, token) = conn()?;
    match ureq::get(&format!("{url}{path}")).set("X-Metrolist-Token", token).call() {
        Ok(r) => r.into_json().map_err(|e| e.to_string()),
        Err(e) => Err(failure(e)),
    }
}

/// URL of a song's video-only stream starting at `start_ms`, and the token its request must carry (for ffmpeg to fetch).
#[cfg(feature = "video")]
pub fn video_url(id: &str, start_ms: u64, max_height: u32) -> Result<(String, String), String> {
    let (url, token) = conn()?;
    Ok((format!("{url}/video/{}?startMs={start_ms}&maxHeight={max_height}", enc(id)), token.clone()))
}

/// Blocking POST with no body (the daemon answers 204); call from a worker thread.
pub fn post(path: &str) -> Result<(), String> {
    let (url, token) = conn()?;
    ureq::post(&format!("{url}{path}")).set("X-Metrolist-Token", token).call().map(drop).map_err(failure)
}

/// Blocking POST of a JSON body; call from a worker thread.
pub fn post_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    send_json("POST", path, body)
}

/// Blocking DELETE with no body (the daemon answers 204); call from a worker thread.
pub fn delete(path: &str) -> Result<(), String> {
    let (url, token) = conn()?;
    ureq::delete(&format!("{url}{path}")).set("X-Metrolist-Token", token).call().map(drop).map_err(failure)
}

/// Blocking DELETE answered with JSON; call from a worker thread.
pub fn delete_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let (url, token) = conn()?;
    match ureq::delete(&format!("{url}{path}")).set("X-Metrolist-Token", token).call() {
        Ok(r) => r.into_json().map_err(|e| e.to_string()),
        Err(e) => Err(failure(e)),
    }
}

/// Blocking PUT of a JSON body; call from a worker thread.
pub fn put_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    send_json("PUT", path, body)
}

fn send_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(method: &str, path: &str, body: &B) -> Result<T, String> {
    let (url, token) = conn()?;
    let body = serde_json::to_string(body).map_err(|e| e.to_string())?;
    match ureq::request(method, &format!("{url}{path}")).set("X-Metrolist-Token", token).set("Content-Type", "application/json").send_string(&body) {
        Ok(r) => r.into_json().map_err(|e| e.to_string()),
        Err(e) => Err(failure(e)),
    }
}

/// Blocking JSON request whose answer is empty (the daemon answers 204); call from a worker thread.
pub fn send_json_ok<B: serde::Serialize>(method: &str, path: &str, body: &B) -> Result<(), String> {
    let (url, token) = conn()?;
    let body = serde_json::to_string(body).map_err(|e| e.to_string())?;
    ureq::request(method, &format!("{url}{path}")).set("X-Metrolist-Token", token).set("Content-Type", "application/json").send_string(&body).map(drop).map_err(failure)
}

/// Blocking PUT of raw bytes (an image) with its content type; the daemon answers 204.
pub fn put_bytes(path: &str, mime: &str, bytes: &[u8]) -> Result<(), String> {
    let (url, token) = conn()?;
    ureq::put(&format!("{url}{path}")).set("X-Metrolist-Token", token).set("Content-Type", mime).send_bytes(bytes).map(drop).map_err(failure)
}

/// The daemon's `error` message for an HTTP failure, else the transport error.
fn failure(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(_, r) => r.into_json::<serde_json::Value>().ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| "request failed".into()),
        e => e.to_string(),
    }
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
    #[cfg(target_os = "android")]
    {
        let _ = ctx;
        let (url, token) = conn()?;
        return crate::android::start_login(service, page, url, token);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = service;
        ctx.open_url(eframe::egui::OpenUrl::new_tab(page));
        Ok(())
    }
}

/// Blocking: opens the login helper window (the credentials go straight from it to the daemon).
#[cfg_attr(target_os = "android", allow(unreachable_code))]
pub fn sign_in(svc: &str) -> Result<(), String> {
    let (url, token) = conn()?;
    #[cfg(target_os = "android")]
    return match svc {
        "youtube" | "soundcloud" => crate::android::sign_in(svc, url, token),
        "spotify" => {
            crate::spotify::stop();
            spotify_webview_sign_in(url, token)
        }
        _ => Err("This sign-in isn't available on Android yet".into()),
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
    let (url, token) = conn()?;
    if svc == "spotify" {
        crate::spotify::stop();
    }
    ureq::delete(&format!("{url}/auth/{svc}")).set("X-Metrolist-Token", token).call().map_err(|e| e.to_string())?;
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
    fn word_timing_beats_line_timing_beats_plain() {
        let plain = lyrics_from_lrc("a", "hello\nworld", false);
        let line = lyrics_from_lrc("b", "[00:01.00]hello\n[00:02.00]world", false);
        let word = lyrics_from_lrc("c", "[00:01.00]<00:01.00>hel<00:01.50>lo\n[00:02.00]<00:02.00>wor<00:02.50>ld", false);
        assert!(richness(&word) > richness(&line) && richness(&line) > richness(&plain));
    }
}
