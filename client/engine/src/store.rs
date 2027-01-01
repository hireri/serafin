//! The logins (`credentials.json`) and settings (`settings.preferences_pb`) in the data folder. The Kotlin daemon reads
//! and writes the same files, so both are read afresh each time and keep whatever this side doesn't know.

use serafin_sources::Held;
use crate::{say, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Creds {
    /// `{cookie, visitorData, dataSyncId}`
    pub youtube: Option<Value>,
    /// `{login, spDc}`; `spDc` is always written, empty: releases from before `login` refuse the file without it.
    pub spotify: Option<Value>,
    pub lastfm: Option<LastFm>,
    pub lastfm_app: Option<AppKey>,
    pub listenbrainz: Option<ListenBrainz>,
    pub sources: Vec<SourceConfig>,
    pub source_order: Vec<String>,
    pub youtube_enabled: bool,
    pub youtube_home: bool,
    pub youtube_search: bool,
    pub youtube_shuffle: bool,
    #[serde(default)]
    pub youtube_likes_read_only: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for Creds {
    fn default() -> Self {
        Self {
            youtube: None,
            spotify: None,
            lastfm: None,
            lastfm_app: None,
            listenbrainz: None,
            sources: vec![],
            source_order: vec![],
            youtube_enabled: true,
            youtube_home: true,
            youtube_search: true,
            youtube_shuffle: true,
            youtube_likes_read_only: false,
            other: Map::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LastFm {
    pub session: String,
    pub username: String,
    #[serde(default)]
    pub avatar: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppKey {
    pub api_key: String,
    pub secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenBrainz {
    pub access: String,
    pub refresh: String,
    /// Epoch milliseconds.
    pub expires_at: u64,
    pub username: String,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConfig {
    pub id: String,
    /// youtube | navidrome | jellyfin | soundcloud | bandcamp | spotify
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// Password or token; never sent to the app.
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Who scrobbles this source's plays: "serafin", or "server" when the server already does.
    #[serde(default = "SourceConfig::serafin")]
    pub scrobble_via: String,
    #[serde(default = "yes")]
    pub home: bool,
    #[serde(default = "yes")]
    pub search: bool,
    #[serde(default = "yes")]
    pub shuffle: bool,
    /// The server's own id for the user (Jellyfin), once a sign-in has told it; `id` is made from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The account's likes are listed, but starring never changes them.
    #[serde(default)]
    pub likes_read_only: bool,
}

impl SourceConfig {
    fn serafin() -> String {
        "serafin".into()
    }

    pub fn new(id: &str, kind: &str, name: &str) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            name: name.into(),
            url: None,
            username: None,
            secret: None,
            enabled: true,
            scrobble_via: Self::serafin(),
            home: true,
            search: true,
            shuffle: true,
            account: None,
            likes_read_only: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pref {
    Bool(bool),
    Float(f32),
    Int(i32),
    Str(String),
    /// A type unused here, kept as it was.
    Other(Vec<u8>),
}

#[derive(Default, Clone)]
pub struct Prefs(pub BTreeMap<String, Pref>);

impl Prefs {
    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.0.get(key)? {
            Pref::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn float(&self, key: &str) -> Option<f32> {
        match self.0.get(key)? {
            Pref::Float(f) => Some(*f),
            _ => None,
        }
    }
    pub fn int(&self, key: &str) -> Option<i32> {
        match self.0.get(key)? {
            Pref::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            Pref::Str(s) => Some(s),
            _ => None,
        }
    }
    /// `None` leaves the setting as it is, so an update's optional fields can be passed straight in.
    pub fn set(&mut self, key: &str, value: Option<Pref>) {
        if let Some(v) = value {
            self.0.insert(key.into(), v);
        }
    }

    /// Jetpack DataStore's file: a protobuf `map<string, Value>`, where `Value` is one field numbered by type.
    pub fn decode(mut file: &[u8]) -> Option<Self> {
        let mut map = BTreeMap::new();
        while !file.is_empty() {
            varint(&mut file)?;
            let mut entry = chunk(&mut file)?;
            let (mut key, mut value) = (String::new(), None);
            while !entry.is_empty() {
                match varint(&mut entry)? >> 3 {
                    1 => key = String::from_utf8(chunk(&mut entry)?.to_vec()).ok()?,
                    _ => value = Some(Self::value(chunk(&mut entry)?)?),
                }
            }
            map.insert(key, value?);
        }
        Some(Self(map))
    }

    fn value(raw: &[u8]) -> Option<Pref> {
        let mut v = raw;
        Some(match varint(&mut v)? {
            0x08 => Pref::Bool(varint(&mut v)? != 0),
            0x15 => Pref::Float(f32::from_le_bytes(v.get(..4)?.try_into().ok()?)),
            0x18 => Pref::Int(varint(&mut v)? as i32),
            0x2a => Pref::Str(String::from_utf8(chunk(&mut v)?.to_vec()).ok()?),
            _ => Pref::Other(raw.to_vec()),
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![];
        for (key, value) in &self.0 {
            let mut v = vec![];
            match value {
                Pref::Bool(b) => v.extend([0x08, *b as u8]),
                Pref::Float(f) => {
                    v.push(0x15);
                    v.extend(f.to_le_bytes());
                }
                Pref::Int(i) => {
                    v.push(0x18);
                    // Protobuf sign-extends a negative int32 to 64 bits.
                    put_varint(&mut v, *i as i64 as u64);
                }
                Pref::Str(s) => put_chunk(&mut v, 0x2a, s.as_bytes()),
                Pref::Other(raw) => v.extend(raw),
            }
            let mut entry = vec![];
            put_chunk(&mut entry, 0x0a, key.as_bytes());
            put_chunk(&mut entry, 0x12, &v);
            put_chunk(&mut out, 0x0a, &entry);
        }
        out
    }
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&first, rest) = b.split_first()?;
        *b = rest;
        n |= u64::from(first & 0x7f) << shift;
        if first < 0x80 {
            return Some(n);
        }
    }
    None
}

fn chunk<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = usize::try_from(varint(b)?).ok()?;
    let (head, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(head)
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_chunk(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.push(tag);
    put_varint(out, bytes.len() as u64);
    out.extend(bytes);
}

pub struct Store {
    pub dir: PathBuf,
    lock: Mutex<()>,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), lock: Mutex::new(()) }
    }

    fn read(&self) -> Result<Creds> {
        let path = self.dir.join("credentials.json");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Creds::default()),
            // The file is fine; treating it as empty would sign the user out of everything.
            Err(e) => return Err(format!("Can't read your saved sign-ins: {e}")),
        };
        serde_json::from_slice(&bytes).or_else(|e| set_aside(&path, &format!("line {}, column {}", e.line(), e.column())).map(|_| Creds::default()))
    }

    pub fn creds(&self) -> Result<Creds> {
        let _guard = self.lock.held();
        self.read()
    }

    pub fn update(&self, change: impl FnOnce(&mut Creds)) -> Result<()> {
        let _guard = self.lock.held();
        let mut creds = self.read()?;
        change(&mut creds);
        replace(&self.dir.join("credentials.json"), &serde_json::to_vec(&creds).map_err(say)?)
    }

    fn read_prefs(&self) -> Result<Prefs> {
        let path = self.dir.join("settings.preferences_pb");
        match std::fs::read(&path) {
            Ok(b) => Prefs::decode(&b).map_or_else(|| set_aside(&path, "damaged").map(|_| Prefs::default()), Ok),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Prefs::default()),
            Err(e) => Err(format!("Can't read your saved settings: {e}")),
        }
    }

    pub fn prefs(&self) -> Prefs {
        let _guard = self.lock.held();
        self.read_prefs().unwrap_or_default()
    }

    pub fn update_prefs(&self, change: impl FnOnce(&mut Prefs)) -> Result<()> {
        let _guard = self.lock.held();
        let mut prefs = self.read_prefs()?;
        change(&mut prefs);
        replace(&self.dir.join("settings.preferences_pb"), &prefs.encode())
    }

    /// `name` from the environment, else from `file` (`KEY=value` lines) in the data folder, else from `bundled`.
    pub fn key(&self, name: &str, file: &str, bundled: Option<&str>) -> String {
        let find = |text: &str| {
            text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == name).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty())
        };
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| find(&std::fs::read_to_string(self.dir.join(file)).ok()?))
            .or_else(|| find(bundled?))
            .unwrap_or_default()
    }
}

/// Keeps an unreadable file under another name, so a later save can't wipe what is in it.
fn set_aside(path: &Path, why: &str) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let bad = path.with_file_name(format!("{name}.bad-{}", now_ms()));
    eprintln!("{name}: unreadable ({why}); kept as {}", bad.display());
    std::fs::rename(path, bad).map_err(say)
}

/// Writes owner-only to a temporary file and renames it over `path`, so a crash mid-write leaves the old file intact.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(say)?;
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&tmp).and_then(|mut f| f.write_all(bytes)).and_then(|_| std::fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Can't save to the data folder: {e}")
    })
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}
