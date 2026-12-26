// Status test for Discord sign-in presence: signs in on this PC, connects to the gateway and takes commands.
// Needs "Public Client" on and http://127.0.0.1:53134/callback listed under OAuth2 redirects in the developer portal.
// cargo run -p serafin --example discord_probe

#[path = "../src/discord_web.rs"]
#[allow(dead_code)]
mod discord_web;

use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{channel, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

use discord_web::{hide, presence, show, Gateway, Login};
use serde_json::{json, Value};

const APP_ID: &str = "1572980024091345097";
const REDIRECT: &str = "http://127.0.0.1:53134/callback";
const HELP: &str = "commands: play (what the phone does) | stop | gateway [idle|dnd|invisible] (Metrolist's way, only if play shows nothing) | off | quit";

fn song() -> Value {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    json!({ "name": "Serafin", "type": 2, "platform": "android", "application_id": APP_ID, "details": "Status test song", "state": "Serafin", "timestamps": { "start": now, "end": now + 180_000 } })
}

/// Metrolist's identify: no presence in it (Discord answers that with 4000), so it is sent after READY.
fn connect(access: &str, p: Value) -> Result<Gateway, String> {
    let mut g = Gateway::connect(access, json!({ "intents": 0, "compress": false, "properties": { "os": "android", "browser": "Serafin", "device": "Serafin" } }))?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        if let Some((t, d)) = g.poll()? {
            if t == "READY" {
                println!("READY; sessions: {}", sessions(&d["sessions"]));
                g.set_presence(p)?;
                return Ok(g);
            }
        }
    }
    Err("no READY in 10 s".into())
}

/// Waits for the browser to come back to the redirect and returns the code.
fn callback(l: std::net::TcpListener, state: &str) -> Result<String, String> {
    for s in l.incoming() {
        let mut s = s.map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).map_err(|e| e.to_string())?;
        let path = line.split_whitespace().nth(1).unwrap_or_default();
        let Some(query) = path.strip_prefix("/callback?") else { continue };
        let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('='));
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nDone, you can close this tab.");
        if get("state") != Some(state) {
            return Err("state mismatch".into());
        }
        return get("code").map(str::to_owned).ok_or_else(|| format!("sign-in refused: {query}"));
    }
    Err("listener closed".into())
}

/// Only the fields that say how Discord sees each session.
fn sessions(v: &Value) -> String {
    v.as_array().map_or_else(|| "none sent".into(), |a| {
        a.iter().map(|s| format!("\n  session {} status={} client={} activities={}", s["session_id"].as_str().unwrap_or("?"), s["status"].as_str().unwrap_or("?"), s["client_info"], s["activities"].as_array().map_or(0, Vec::len))).collect()
    })
}

fn main() -> Result<(), String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:53134").map_err(|e| e.to_string())?;
    let login = Login::new(APP_ID, REDIRECT)?;
    println!("Sign in here:\n{}\n", login.url);
    let _ = std::process::Command::new("xdg-open").arg(&login.url).spawn();
    let code = callback(listener, &login.state)?;
    let token = login.exchange(APP_ID, REDIRECT, &code).map_err(|e| format!("{e:?}"))?;
    println!("signed in (token lasts {} s, refresh token: {})\n{HELP}", token.expires_in, !token.refresh.is_empty());

    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut gw: Option<Gateway> = None;
    let mut session: Option<String> = None;
    loop {
        match rx.try_recv() {
            Ok(line) => {
                let mut w = line.split_whitespace();
                let (cmd, status) = (w.next().unwrap_or(""), w.next().unwrap_or("idle"));
                match cmd {
                    "play" => match show(&token.access, session.as_deref(), &song()) {
                        Ok(id) => {
                            println!("shown");
                            session = Some(id);
                        }
                        Err(e) => println!("play failed: {e:?}"),
                    },
                    "stop" => match session.take() {
                        Some(id) => println!("stop: {:?}", hide(&token.access, &id)),
                        None => println!("nothing is shown"),
                    },
                    "gateway" => match connect(&token.access, presence(status, vec![song()])) {
                        Ok(g) => {
                            println!("sent: {status}");
                            gw = Some(g);
                        }
                        Err(e) => println!("gateway failed: {e}"),
                    },
                    "off" => {
                        if let Some(g) = gw.take() {
                            g.close();
                        }
                        println!("closed");
                    }
                    "quit" => break,
                    _ => println!("{HELP}"),
                }
            }
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        match gw.as_mut().map(Gateway::poll) {
            Some(Ok(Some((name, d)))) => match name.as_str() {
                "SESSIONS_REPLACE" => println!("sessions changed: {}", sessions(&d)),
                _ => println!("event: {name}"),
            },
            Some(Err(e)) => {
                println!("{e}");
                gw = None;
            }
            Some(Ok(None)) => {}
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
    if let Some(id) = session {
        let _ = hide(&token.access, &id);
    }
    if let Some(g) = gw {
        g.close();
    }
    Ok(())
}
