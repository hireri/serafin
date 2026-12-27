//! YouTube audio streams from `serafin-resolver` (InnerTubeX built as a native program, see resolver/), in place of the
//! Java daemon. It asks back for PO tokens, which take a browser: `serafin-potoken`.

use crate::Result;
use base64::engine::{general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD}, DecodePaddingMode};
use base64::{alphabet, Engine as _};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// How long the programs outlive their last use. The web view is the big one (some 260 MB).
const RESOLVER_IDLE: Duration = Duration::from_secs(5 * 60);
const PAGE_IDLE: Duration = Duration::from_secs(2 * 60);

/// A child that speaks one JSON object per line. Killed when dropped.
struct Lines {
    child: Child,
    stdin: ChildStdin,
    out: mpsc::Receiver<Value>,
}

impl Lines {
    fn spawn(mut cmd: Command) -> Result<Lines> {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("cannot start the YouTube helper: {e}"))?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (tx, out) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                if let Ok(v) = serde_json::from_str(&line) {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Lines { child, stdin, out })
    }

    fn send(&mut self, v: &Value) -> Result<()> {
        writeln!(self.stdin, "{v}").and_then(|_| self.stdin.flush()).map_err(|_| "The YouTube helper stopped".into())
    }

    /// The next answer to request `id`.
    fn answer(&mut self, id: u64, wait: Duration) -> Result<Value> {
        let end = Instant::now() + wait;
        loop {
            let v = self.out.recv_timeout(end.saturating_duration_since(Instant::now())).map_err(|_| "The YouTube helper didn't answer")?;
            if v["id"] == id {
                return Ok(v);
            }
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct State {
    process: Option<Lines>,
    page: Option<Page>,
    used: Option<Instant>,
    next: u64,
}

pub struct Resolver {
    program: PathBuf,
    browser: PathBuf,
    // ponytail: one song at a time (about a second each); a pool of processes if prefetching ever makes a click wait.
    state: Arc<Mutex<State>>,
}

impl Resolver {
    /// None where the program isn't shipped (Android, `cargo run` without resolver/build.sh): Java resolves there.
    pub fn find(beside: &Path) -> Option<Resolver> {
        let name = |n: &str| format!("{n}{}", std::env::consts::EXE_SUFFIX);
        let program = std::env::var_os("SERAFIN_RESOLVER").map(PathBuf::from).unwrap_or_else(|| beside.with_file_name(name("serafin-resolver")));
        program.is_file().then(|| Resolver { program, browser: beside.with_file_name(name("serafin-potoken")), state: Default::default() })
    }

    /// `request` holds videoId, quality, locale and sign-in; the reply is the daemon's `StreamDto`. `http` carries the proxy.
    pub fn resolve(&self, mut request: Value, http: &ureq::Agent) -> Result<Value> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.next += 1;
        let id = state.next;
        request["id"] = id.into();
        let reply = self.ask(&mut state, id, &request, http);
        if reply.is_err() {
            state.process = None; // it may be mid-conversation
        }
        if state.used.replace(Instant::now()).is_none() {
            reap(Arc::downgrade(&self.state));
        }
        let reply = reply?;
        match reply["error"].as_str() {
            Some(e) => Err(e.into()),
            None => Ok(reply["stream"].clone()),
        }
    }

    fn ask(&self, state: &mut State, id: u64, request: &Value, http: &ureq::Agent) -> Result<Value> {
        if !state.process.as_mut().is_some_and(|p| matches!(p.child.try_wait(), Ok(None))) {
            state.process = Some(Lines::spawn(Command::new(&self.program))?);
        }
        let State { process, page, .. } = state;
        let process = process.as_mut().unwrap();
        process.send(request)?;
        loop {
            let v = process.answer(id, Duration::from_secs(120))?;
            let Some(want) = v.get("potoken") else { return Ok(v) };
            let token = self.token(page, want, http).unwrap_or_else(|e| {
                eprintln!("PO token failed: {e}");
                Value::Null
            });
            process.send(&token)?;
        }
    }

    fn token(&self, page: &mut Option<Page>, want: &Value, http: &ureq::Agent) -> Result<Value> {
        if !self.browser.is_file() {
            return Err("serafin-potoken is missing".into());
        }
        let (video, visitor) = (want["videoId"].as_str().unwrap_or_default(), want["visitorData"].as_str().unwrap_or_default());
        // A page that stopped working is made again, once.
        for again in [false, true] {
            if again || !page.as_ref().is_some_and(|p| p.visitor == visitor && Instant::now() < p.expires) {
                *page = None;
                *page = Some(Page::open(&self.browser, visitor, http)?);
            }
            let p = page.as_mut().unwrap();
            match p.mint(video) {
                Ok(player) => return Ok(json!({ "player": player, "streaming": p.streaming })),
                Err(e) if again => return Err(e),
                Err(_) => {}
            }
        }
        unreachable!()
    }
}

/// Closes what has sat unused.
fn reap(state: Weak<Mutex<State>>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(30));
        let Some(state) = state.upgrade() else { return };
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        let idle = s.used.map_or(Duration::ZERO, |t| t.elapsed());
        if idle >= PAGE_IDLE {
            s.page = None;
        }
        if idle >= RESOLVER_IDLE {
            s.process = None;
        }
    });
}

// The BotGuard page and its steps, after daemon/.../PoToken.kt and PoTokenJs.kt.

const API_KEY: &str = "AIzaSyDyT5W0Jh49F30Pqqtyfdf7pDLFKLJoAnw";
const REQUEST_KEY: &str = "O43z0dpjhgX20SCx4KAo";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.3";

/// One copy of the page, shared with the phone's Kotlin.
fn page_html() -> &'static str {
    let kotlin = include_str!("../../../daemon/src/main/kotlin/dev/metrolist/desktop/PoTokenJs.kt");
    kotlin.split("\"\"\"").nth(1).unwrap_or_default()
}

struct Page {
    js: Lines,
    next: u64,
    visitor: String,
    streaming: String,
    expires: Instant,
}

impl Page {
    fn open(browser: &Path, visitor: &str, http: &ureq::Agent) -> Result<Page> {
        let file = std::env::temp_dir().join(format!("serafin-potoken-{}.html", std::process::id()));
        std::fs::write(&file, page_html()).map_err(crate::say)?;
        let mut cmd = Command::new(browser);
        cmd.arg(&file);
        let mut js = Lines::spawn(cmd)?;
        let ready = js.answer(0, Duration::from_secs(20));
        let _ = std::fs::remove_file(&file); // read by now
        ready?;
        let mut page = Page { js, next: 0, visitor: visitor.into(), streaming: String::new(), expires: Instant::now() };
        let challenge = parse_challenge(&post(http, "Create", &format!("[ \"{REQUEST_KEY}\" ]"))?).ok_or("unreadable BotGuard challenge")?;
        let answer = page.eval(&format!("const r = await runBotGuard({challenge}); window.webPoSignalOutput = r.webPoSignalOutput; return r.botguardResponse"))?;
        let integrity = post(http, "GenerateIT", &format!("[ \"{REQUEST_KEY}\", \"{answer}\" ]"))?;
        let (token, seconds) = parse_integrity(&integrity).ok_or("unreadable integrity token")?;
        page.eval(&format!("window.integrityToken = {token}; await createPoTokenMinter(window.webPoSignalOutput, window.integrityToken); return 'ok'"))?;
        page.expires = Instant::now() + Duration::from_secs(seconds.saturating_sub(600));
        page.streaming = page.mint(visitor)?;
        Ok(page)
    }

    fn eval(&mut self, body: &str) -> Result<String> {
        self.next += 1;
        self.js.send(&json!({ "id": self.next, "js": body }))?;
        let v = self.js.answer(self.next, Duration::from_secs(30))?;
        let value = v["value"].as_str().unwrap_or_default();
        if v["ok"] != true {
            return Err(value.lines().next().unwrap_or("script failed").into());
        }
        Ok(value.into())
    }

    fn mint(&mut self, identifier: &str) -> Result<String> {
        let list = self.eval(&format!("const t = await obtainPoToken({}); return t.join(',')", uint8_array(identifier.as_bytes())))?;
        token_from_list(&list).ok_or_else(|| "unreadable PO token".into())
    }
}

fn post(http: &ureq::Agent, step: &str, body: &str) -> Result<String> {
    http.post(&format!("https://www.youtube.com/api/jnn/v1/{step}"))
        .timeout(Duration::from_secs(20))
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/json")
        .set("Content-Type", "application/json+protobuf")
        .set("x-goog-api-key", API_KEY)
        .set("x-user-agent", "grpc-web-javascript/0.1")
        .send_string(body)
        .map_err(|e| format!("botguard {step} failed: {e}"))?
        .into_string()
        .map_err(crate::say)
}

/// YouTube's base64: either alphabet, `.` for padding.
fn decode(s: &str) -> Option<Vec<u8>> {
    let forgiving = GeneralPurpose::new(&alphabet::STANDARD, GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent));
    forgiving.decode(s.replace('-', "+").replace('_', "/").replace('.', "=")).ok()
}

fn uint8_array(bytes: &[u8]) -> String {
    format!("new Uint8Array([{}])", bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
}

/// The Create reply as the object `runBotGuard` takes. A scrambled one is base64 of the JSON with 97 taken off each byte.
fn parse_challenge(raw: &str) -> Option<String> {
    let reply: Value = serde_json::from_str(raw).ok()?;
    let data: Value = match reply[1].as_str() {
        Some(s) => serde_json::from_slice(&decode(s)?.iter().map(|b| b.wrapping_add(97)).collect::<Vec<_>>()).ok()?,
        None => reply[0].clone(),
    };
    let first_string = |v: &Value| v.as_array().and_then(|a| a.iter().find(|x| x.is_string())).cloned().unwrap_or(Value::Null);
    let text = |i: usize| data[i].as_str();
    Some(
        json!({
            "messageId": text(0)?,
            "interpreterJavascript": {
                "privateDoNotAccessOrElseSafeScriptWrappedValue": first_string(&data[1]),
                "privateDoNotAccessOrElseTrustedResourceUrlWrappedValue": first_string(&data[2]),
            },
            "interpreterHash": text(3)?,
            "program": text(4)?,
            "globalName": text(5)?,
            "clientExperimentsStateBlob": text(7)?,
        })
        .to_string(),
    )
}

/// The GenerateIT reply: the token as a JavaScript array, and the seconds it lasts.
fn parse_integrity(raw: &str) -> Option<(String, u64)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    Some((uint8_array(&decode(v[0].as_str()?)?), v[1].as_u64()?))
}

/// `Uint8Array.join(',')` as the base64url YouTube takes.
fn token_from_list(list: &str) -> Option<String> {
    let bytes = list.split(',').map(|n| n.parse().ok()).collect::<Option<Vec<u8>>>()?;
    Some(STANDARD.encode(bytes).replace('+', "-").replace('/', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn botguard_replies_are_read() {
        assert!(page_html().starts_with("<!DOCTYPE html>") && page_html().contains("obtainPoToken"));
        let data = r#"["m",[null,"js"],null,"hash","program","name",null,"blob"]"#;
        let scrambled = STANDARD.encode(data.bytes().map(|b| b.wrapping_sub(97)).collect::<Vec<_>>());
        let read: Value = serde_json::from_str(&parse_challenge(&json!([null, scrambled]).to_string()).unwrap()).unwrap();
        assert_eq!(read["interpreterJavascript"]["privateDoNotAccessOrElseSafeScriptWrappedValue"], "js");
        assert_eq!(read["clientExperimentsStateBlob"], "blob");
        assert_eq!(parse_integrity(r#"["AQI.", 600]"#), Some(("new Uint8Array([1,2])".into(), 600)));
        assert_eq!(token_from_list("251,255").as_deref(), Some("-_8="));
    }
}
