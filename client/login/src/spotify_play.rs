//! Spotify audio for the app. It lives here, not in the app, because librespot calls `exit()` on some failures.
//!
//! Prints `<port> <key>` and serves until stdin closes. A connection sends `<key> <track id> <start ms> <gain dB or ->`
//! and gets `OK` followed by 44.1 kHz stereo f32le until the track ends, or `ERR <reason>`. One connection is one
//! stream, so the app seeks by opening another. A downloaded track plays from disk without signing in to Spotify.
//!
//! `<key> download <track id>` and `<key> remove <track id>` manage downloads (see `spotify_offline.rs`) and answer
//! `OK` or `ERR <reason>`.
//!
//! Lines on stdin are the app's playback state for Spotify Connect (see `spotify_connect.rs`).

use crate::spotify::Login;
use crate::spotify_offline;
use librespot_core::{cache::Cache, session::Session, SpotifyUri};
use librespot_playback::{
    audio_backend::{Sink, SinkResult},
    config::{Bitrate, PlayerConfig},
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use std::hash::{BuildHasher, Hasher};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc::{UnboundedReceiver, UnboundedSender}, Mutex};
use tokio::task::AbortHandle;

/// Where a player's audio goes at the moment: the connection and whether `OK` has been sent on it.
#[derive(Default)]
struct Out {
    conn: Option<(TcpStream, bool)>,
    /// The app hung up.
    closed: bool,
}

struct Pipe(Arc<std::sync::Mutex<Out>>);

/// A player kept for the life of the process. Dropping one shuts down the runtime that the session's HTTP connections
/// were opened on, and the next load then fails.
struct Worker {
    gain: Option<f64>,
    session: Session,
    player: Arc<Player>,
    events: UnboundedReceiver<PlayerEvent>,
    out: Arc<std::sync::Mutex<Out>>,
}

#[derive(Default)]
struct State {
    /// The app has signed in or out: this server is finished.
    stopped: AtomicBool,
    session: Mutex<Option<Session>>,
    idle: std::sync::Mutex<Vec<Worker>>,
}

impl Sink for Pipe {
    // Never returns an error: librespot exits the process on one.
    fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        let AudioPacket::Samples(samples) = packet else { return Ok(()) };
        // Held across the write: `closed` is only read between packets, so a blocked write is ended by shutting the socket.
        let Some((mut conn, started)) = self.0.lock().unwrap().conn.as_ref().and_then(|(c, started)| Some((c.try_clone().ok()?, *started))) else { return Ok(()) };
        let mut bytes = if started { vec![] } else { b"OK\n".to_vec() };
        bytes.extend(samples.iter().flat_map(|s| (*s as f32).to_le_bytes()));
        let sent = conn.write_all(&bytes).is_ok();
        let mut out = self.0.lock().unwrap();
        match out.conn.as_mut() {
            Some((_, started)) if sent => *started = true,
            _ => (out.conn, out.closed) = (None, true),
        }
        Ok(())
    }
}

/// The saved login, read from the daemon's credential file so it never passes through the app.
fn saved_login() -> Option<Login> {
    let text = std::fs::read_to_string(crate::data()?.join("credentials.json")).ok()?;
    let mut v: serde_json::Value = serde_json::from_str(&text).ok()?;
    serde_json::from_value(v["spotify"]["login"].take()).ok()
}

/// The app's audio cache, shared with the encrypted files librespot fetches (they stay encrypted on disk).
fn audio_cache() -> Option<Cache> {
    crate::cache_mb().filter(|&mb| mb > 0)?;
    let dir = crate::data()?.join("cache").join("audio").join("spotify");
    // No limit of its own: given one, librespot deletes down to it on start. The app keeps the whole cache in bounds.
    Cache::new(None::<PathBuf>, None, Some(dir), None).ok()
}

/// One session for all streams, replaced when Spotify drops it.
pub async fn session(shared: &Mutex<Option<Session>>) -> Result<Session, String> {
    let mut current = shared.lock().await;
    if let Some(s) = current.as_ref().filter(|s| !s.is_invalid()) {
        return Ok(s.clone());
    }
    let login = saved_login().ok_or("Sign in to Spotify under Settings")?;
    let s = Session::new(crate::spotify::session_config(Some(login.device_id)), audio_cache());
    tokio::time::timeout(Duration::from_secs(20), s.connect(login.credentials, false))
        .await
        .map_err(|_| "Couldn't reach Spotify")?
        .map_err(|e| format!("Spotify: {e}"))?;
    // Only an account Spotify says is Premium may play: no answer is not a yes.
    match crate::spotify::premium(&s).await {
        Some(true) => {}
        Some(false) => return Err("Spotify needs Premium for this".into()),
        None => return Err("Couldn't check your Spotify plan. Try again.".into()),
    }
    *current = Some(s.clone());
    Ok(s)
}

async fn stream(mut conn: TcpStream, key: &str, state: &State) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    conn.set_read_timeout(Some(Duration::from_secs(5))).map_err(io)?;
    let mut line = String::new();
    BufReader::new((&conn).take(256)).read_line(&mut line).map_err(io)?;
    let words = line.split_whitespace().collect::<Vec<_>>();
    if words.first() != Some(&key) {
        return Err("bad key".into());
    }
    let fail = |conn: &mut TcpStream, why: String| {
        let _ = writeln!(conn, "ERR {why}");
        why
    };
    match words[1..] {
        ["download", id] => {
            let done = match (session(&state.session).await, saved_login()) {
                (Ok(s), Some(login)) => spotify_offline::download(&s, &login, id).await,
                (Err(e), _) => Err(e),
                (_, None) => Err("Sign in to Spotify under Settings".into()),
            };
            return match done {
                Ok(()) => writeln!(conn, "OK").map_err(io),
                Err(e) => Err(fail(&mut conn, e)),
            };
        }
        ["remove", id] => {
            spotify_offline::remove(id);
            return writeln!(conn, "OK").map_err(io);
        }
        _ => {}
    }
    let [id, start, gain] = words[1..] else { return Err(fail(&mut conn, "bad request".into())) };
    if spotify_offline::exists(id) {
        conn.set_read_timeout(None).map_err(io)?;
        return spotify_offline::play(&mut conn, saved_login().as_ref(), id, start.parse().unwrap_or(0), gain.parse().ok()).map_err(|e| fail(&mut conn, e));
    }
    let uri = match SpotifyUri::from_uri(&format!("spotify:track:{id}")) {
        Ok(u) => u,
        Err(e) => return Err(fail(&mut conn, e.to_string())),
    };
    let session = match session(&state.session).await {
        Ok(s) => s,
        Err(e) => return Err(fail(&mut conn, e)),
    };
    let gain: Option<f64> = gain.parse().ok();
    let idle = {
        let mut idle = state.idle.lock().unwrap();
        // One made for another loudness setting, or for a session since dropped, stays parked.
        idle.iter().position(|w| w.gain == gain && !w.session.is_invalid()).map(|i| idle.swap_remove(i))
    };
    let mut w = idle.unwrap_or_else(|| {
        let config = PlayerConfig {
            bitrate: Bitrate::Bitrate320,
            normalisation: gain.is_some(),
            normalisation_pregain_db: gain.unwrap_or(0.),
            ..PlayerConfig::default()
        };
        let out = Arc::new(std::sync::Mutex::new(Out::default()));
        let pipe = Pipe(out.clone());
        let player = Player::new(config, session.clone(), Box::new(NoOpVolume), move || Box::new(pipe));
        let events = player.get_player_event_channel();
        Worker { gain, session, player, events, out }
    });
    while w.events.try_recv().is_ok() {}
    *w.out.lock().unwrap() = Out { conn: Some((conn.try_clone().map_err(io)?, false)), closed: false };
    w.player.load(uri, true, start.parse().unwrap_or(0));
    while !w.out.lock().unwrap().closed && !state.stopped.load(Relaxed) {
        match tokio::time::timeout(Duration::from_millis(200), w.events.recv()).await {
            Ok(Some(PlayerEvent::Unavailable { .. })) => {
                fail(&mut conn, "Spotify can't play this track".into());
                break;
            }
            Ok(Some(PlayerEvent::EndOfTrack { .. })) => break,
            Ok(None) => return Err("the player stopped".into()),
            _ => {}
        }
    }
    // Unblocks a sink stuck writing; the player is only free again once it has stopped.
    let _ = conn.shutdown(Shutdown::Both);
    w.player.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(w.events.recv().await, Some(PlayerEvent::Stopped { .. }) | None) {}
    })
    .await;
    *w.out.lock().unwrap() = Out::default();
    state.idle.lock().unwrap().push(w);
    Ok(())
}

pub struct Server {
    pub port: u16,
    pub key: String,
    states: UnboundedSender<Value>,
    state: Arc<State>,
    connect: AbortHandle,
    finished: Arc<AtomicBool>,
}

impl Server {
    /// The app's playback state, for Spotify Connect.
    pub fn publish(&self, state: Value) -> bool {
        self.states.send(state).is_ok()
    }

    /// False once it no longer takes connections (iOS takes a suspended app's sockets away).
    pub fn running(&self) -> bool {
        !self.finished.load(Relaxed)
    }

    /// What killing the helper process does, for an app that runs the server itself.
    pub fn stop(&self) {
        self.state.stopped.store(true, Relaxed);
        self.connect.abort();
        let state = self.state.clone();
        runtime().spawn(async move {
            if let Some(session) = state.session.lock().await.take() {
                session.shutdown();
            }
            state.idle.lock().unwrap().clear();
        });
        // Wakes the accept loop so it sees it is done.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Never dropped: connection threads still running on it would panic.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime"))
}

/// Serves on a thread of its own. `emit` gets Spotify Connect's commands.
pub fn start(emit: fn(Value)) -> std::io::Result<Server> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    // Other local users can reach the port; the key keeps them off the account.
    let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let key = format!("{:016x}{:016x}", random(), random());
    let (states, rx) = tokio::sync::mpsc::unbounded_channel();
    let (state, finished) = (Arc::new(State::default()), Arc::new(AtomicBool::new(false)));
    let shared = state.clone();
    let connect = runtime().spawn(async move { crate::spotify_connect::run(&shared.session, rx, emit).await }).abort_handle();
    let server = Server { port, key: key.clone(), states, state: state.clone(), connect, finished: finished.clone() };
    std::thread::spawn(move || {
        let key = Arc::new(key);
        for conn in listener.incoming() {
            if state.stopped.load(Relaxed) {
                break;
            }
            let conn = match conn {
                Ok(conn) => conn,
                Err(_) if cfg!(target_os = "ios") => break,
                Err(_) => continue,
            };
            let (state, key) = (state.clone(), key.clone());
            // A thread each: the sink blocks.
            std::thread::spawn(move || {
                if let Err(e) = runtime().block_on(stream(conn, &key, &state)) {
                    eprintln!("spotify play: {e}");
                }
            });
        }
        finished.store(true, Relaxed);
    });
    Ok(server)
}
