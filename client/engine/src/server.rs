//! A small HTTP server on this machine only, for what can't call the engine directly: the sign-in windows, which hand
//! over what they got, and the player, which reads an HLS song as one file.

use crate::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const MAX_BODY: usize = 1 << 20;

/// The address, and the token every request must carry as `X-Metrolist-Token`.
#[derive(Clone)]
pub struct Address {
    pub url: String,
    pub token: String,
}

pub(crate) fn start(engine: &Arc<Engine>) -> std::result::Result<Address, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Can't open a local port: {e}"))?;
    let mut key = [0; 24];
    getrandom::fill(&mut key).map_err(crate::say)?;
    let token: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let url = format!("http://{}", listener.local_addr().map_err(crate::say)?);
    let (me, expected) = (Arc::downgrade(engine), token.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Some(engine) = me.upgrade() else { return };
            let token = expected.clone();
            // The player closing a stream it no longer wants is not an error worth telling.
            std::thread::spawn(move || drop(answer(&engine, stream, &token)));
        }
    });
    Ok(Address { url, token })
}

fn answer(engine: &Arc<Engine>, stream: TcpStream, token: &str) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut input = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    let mut head = vec![];
    let mut limited = (&mut input).take(64 << 10);
    loop {
        let mut line = String::new();
        limited.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        head.push(line.to_string());
    }
    let header = |name: &str| head.iter().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim());
    let mut first = head.first().map_or("", |l| l).split(' ');
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    if header("X-Metrolist-Token") != Some(token) {
        return reply(&mut out, "401 Unauthorized", &json!({ "error": "bad token" }));
    }
    if let Some(key) = path.strip_prefix("/hls/") {
        return engine.hls.serve(key, header("Range"), &mut out);
    }
    let length = header("Content-Length").and_then(|l| l.parse().ok()).unwrap_or(0);
    if length > MAX_BODY {
        return reply(&mut out, "413 Content Too Large", &json!({ "error": "too large" }));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    match engine.call(method, path, &serde_json::from_slice(&body).unwrap_or(Value::Null)) {
        Ok(v) => reply(&mut out, "200 OK", &v),
        Err(e) => reply(&mut out, "400 Bad Request", &json!({ "error": e })),
    }
}

fn reply(out: &mut TcpStream, status: &str, body: &Value) -> Result<()> {
    let body = body.to_string();
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}
