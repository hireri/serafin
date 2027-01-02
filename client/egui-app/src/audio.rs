//! In-process audio engine: HTTP range source, symphonia demux + AAC decode, libopus for Opus,
//! cpal output. Decode runs on a worker thread per load; the output callback drains a bounded ring.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicI32, AtomicU32};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, SupportedStreamConfig};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase};
use symphonia::default::{get_codecs, get_probe};

const DEFAULT_CHUNK: u64 = 1 << 20;
const OPUS_RATE: u32 = 48_000;
/// 120 ms at 48 kHz, the largest Opus frame, per channel.
const OPUS_MAX_FRAME: usize = 5760;
/// Decoded audio kept ahead of the output; also what an in-buffer seek can jump within.
// Also bounds the longest crossfade: the old track's tail must still be in the ring when the next one is mixed over it.
#[cfg(target_os = "android")]
const RING_SECS: usize = 8;
#[cfg(not(target_os = "android"))]
const RING_SECS: usize = 14;
/// Every cut (skip, seek, pause) fades over this many seconds: stopping mid-wave is heard as a pop.
const CUT_SECS: f32 = 0.01;
/// How long the output device keeps running after a pause, so that what it still holds is silence and not the old song.
const IDLE_AFTER: Duration = Duration::from_millis(400);
/// How long the decode thread waits on a full ring. Seeks and loads cut the wait short, and the ring holds seconds of audio.
const POLL: Duration = Duration::from_millis(100);
/// Default loudness target, in LUFS.
const TARGET_LUFS: i8 = -14;

/// Same clamp as upstream `normalizationGainMb`: -15 dB..+3 dB.
fn normalize_gain(lufs: Option<f32>, target: f32) -> f32 {
    lufs.map_or(1., |l| 10f32.powf((target - l).clamp(-15., 3.) / 20.))
}

const PAUSED_POLL: Duration = Duration::from_millis(250);

#[derive(serde::Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    pub url: String,
    pub headers: HashMap<String, String>,
    pub mime_type: String,
    pub expires_in_seconds: i64,
    pub client: String,
    pub require_bounded_range: bool,
    pub range_chunk_size_bytes: u64,
    pub use_range_chunks: bool,
    #[serde(default)]
    pub duration_sec: Option<u32>,
    #[serde(default)]
    pub bitrate: Option<u32>,
    /// Measured loudness (LUFS) from the player response; None = unknown, no gain.
    #[serde(default)]
    pub loudness_lufs: Option<f32>,
    #[serde(default)]
    pub cache_key: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    Ended,
    /// Playback crossed into the stream handed to `Engine::queue_next`; the load is already done.
    Advanced,
    Error(String),
}

/// Inclusive byte range of the `chunk`-sized window containing `pos`, clipped to the file length.
pub fn chunk_range(pos: u64, chunk: u64, total: Option<u64>) -> (u64, u64) {
    let start = pos / chunk * chunk;
    let mut end = start + chunk - 1;
    if let Some(t) = total {
        end = end.min(t.saturating_sub(1));
    }
    (start, end)
}

/// Chunk cache budget. Opus is ~16 KB/s, so this holds minutes of audio: seeking back over what was just played is
/// served from memory.
#[cfg(target_os = "android")]
const CACHE_BYTES: u64 = 4 << 20;
#[cfg(not(target_os = "android"))]
const CACHE_BYTES: u64 = 8 << 20;

#[derive(Default)]
struct CacheState {
    chunks: HashMap<u64, Arc<Vec<u8>>>,
    inflight: HashSet<u64>,
    total: Option<u64>,
    keep: usize,
}

impl CacheState {
    /// Drops the chunks farthest from `near` until the budget holds.
    fn evict(&mut self, near: u64) {
        while self.chunks.len() > self.keep {
            let Some(far) = self.chunks.keys().copied().max_by_key(|k| k.abs_diff(near)) else { return };
            self.chunks.remove(&far);
        }
    }
}

#[derive(Default)]
struct ChunkCache {
    state: Mutex<CacheState>,
    ready: Condvar,
}

/// The daemon's proxy as ureq wants it, or `None` when it is off (or the daemon can't be asked).
fn proxy() -> Option<ureq::Proxy> {
    let d: crate::settings::Daemon = match crate::backend::get("/settings") {
        Ok(d) => d,
        Err(e) => {
            eprintln!("audio: proxy unknown, fetching direct: {e}");
            return None;
        }
    };
    let url = d.proxy_url()?;
    match ureq::Proxy::new(&url) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("audio: unusable proxy {url}: {e}");
            None
        }
    }
}

/// Agent for a stream, and for downloading one: a YouTube stream goes through the daemon's proxy, since the player
/// request that signed its URL went through it and googlevideo serves the URL only to the address that asked for it.
/// Every other source is asked directly, as the daemon does, so a local Jellyfin or Navidrome server keeps working.
fn agent(url: &str) -> ureq::Agent {
    let mut b = ureq::AgentBuilder::new().timeout(Duration::from_secs(30));
    if url.contains(".googlevideo.com") {
        if let Some(p) = proxy() {
            b = b.proxy(p);
        }
    }
    b.build()
}

/// A refused range request, with the start of the body: googlevideo's 403 names its reason (an expired URL, one signed
/// for another address, a bot check) and the status alone does not.
fn refused(status: u16, resp: ureq::Response) -> io::Error {
    if status < 400 {
        return io::Error::other(format!("unexpected HTTP {status}"));
    }
    let mut body = Vec::with_capacity(200);
    let _ = resp.into_reader().take(200).read_to_end(&mut body);
    let why = String::from_utf8_lossy(&body).split_whitespace().collect::<Vec<_>>().join(" ");
    io::Error::other(match why.is_empty() {
        true => format!("unexpected HTTP {status}"),
        false => format!("unexpected HTTP {status}: {why}"),
    })
}

/// Fetches `chunk`-sized byte ranges of the stream into a shared cache. Cheap to clone for background prefetches.
#[derive(Clone)]
struct Fetcher {
    agent: ureq::Agent,
    info: Arc<StreamInfo>,
    chunk: u64,
    cache: Arc<ChunkCache>,
}

impl Fetcher {
    /// Chunk number `idx`, from the cache, from another thread's in-flight request, or from the network.
    fn get(&self, idx: u64) -> io::Result<Arc<Vec<u8>>> {
        let mut st = self.cache.state.lock().unwrap();
        loop {
            if let Some(c) = st.chunks.get(&idx) {
                return Ok(c.clone());
            }
            if st.inflight.insert(idx) {
                break;
            }
            st = self.cache.ready.wait(st).unwrap();
        }
        let total = st.total;
        drop(st);
        let res = self.request(idx, total);
        let mut st = self.cache.state.lock().unwrap();
        st.inflight.remove(&idx);
        let out = res.map(|(body, t)| {
            st.total = st.total.or(t);
            let body = Arc::new(body);
            st.chunks.insert(idx, body.clone());
            st.evict(idx);
            body
        });
        drop(st);
        self.cache.ready.notify_all();
        out
    }

    /// Warms chunk `idx` on a background thread unless it is cached, in flight or past the end.
    fn prefetch(&self, idx: u64) {
        {
            let st = self.cache.state.lock().unwrap();
            if st.chunks.contains_key(&idx) || st.inflight.contains(&idx) || st.total.is_some_and(|t| idx * self.chunk >= t) {
                return;
            }
        }
        let f = self.clone();
        thread::spawn(move || {
            let _ = f.get(idx);
        });
    }

    fn request(&self, idx: u64, total: Option<u64>) -> io::Result<(Vec<u8>, Option<u64>)> {
        if let Some((body, t)) = crate::cache::read(self.info.cache_key(), self.chunk, idx) {
            return Ok((body, Some(t)));
        }
        let (start, end) = chunk_range(idx * self.chunk, self.chunk, total);
        let mut req = self.agent.get(&self.info.url).set("Range", &format!("bytes={start}-{end}"));
        for (k, v) in &self.info.headers {
            req = req.set(k, v);
        }
        let resp = match req.call() {
            Ok(r) => r,
            // ureq 2 reports a 4xx/5xx as this error; the response it carries still has the body that says why.
            Err(ureq::Error::Status(code, r)) => return Err(refused(code, r)),
            Err(e) => return Err(io::Error::other(e.to_string())),
        };
        if resp.status() != 206 {
            return Err(refused(resp.status(), resp));
        }
        let total = resp.header("Content-Range").and_then(|cr| cr.rsplit('/').next()).and_then(|t| t.parse().ok());
        let len = end - start + 1;
        let mut body = Vec::with_capacity(len as usize);
        resp.into_reader().take(len).read_to_end(&mut body)?;
        crate::cache::write(self.info.cache_key(), self.chunk, idx, total, &body);
        Ok((body, total))
    }
}

/// Byte-range reader over the stream URL, backed by the chunk cache; reading into a chunk prefetches the next one.
struct HttpSource {
    f: Fetcher,
    pos: u64,
    cur: Option<(u64, Arc<Vec<u8>>)>,
}

impl HttpSource {
    fn open(info: &StreamInfo) -> io::Result<Self> {
        let chunk = match info.range_chunk_size_bytes {
            0 => DEFAULT_CHUNK,
            n => n,
        };
        let cache = Arc::new(ChunkCache::default());
        cache.state.lock().unwrap().keep = (CACHE_BYTES / chunk).clamp(3, 16) as usize;
        let f = Fetcher {
            agent: agent(&info.url),
            info: Arc::new(info.clone()),
            chunk,
            cache,
        };
        // The first chunk also tells the stream length.
        let first = f.get(0)?;
        Ok(HttpSource { f, pos: 0, cur: Some((0, first)) })
    }

    fn total(&self) -> Option<u64> {
        self.f.cache.state.lock().unwrap().total
    }
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.total().is_some_and(|t| self.pos >= t) {
            return Ok(0);
        }
        let idx = self.pos / self.f.chunk;
        if self.cur.as_ref().is_none_or(|(i, _)| *i != idx) {
            self.cur = Some((idx, self.f.get(idx)?));
            self.f.prefetch(idx + 1);
        }
        let body = &self.cur.as_ref().unwrap().1;
        let off = (self.pos - idx * self.f.chunk) as usize;
        let avail = body.len().saturating_sub(off);
        if avail == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "empty range response"));
        }
        let n = avail.min(out.len());
        out[..n].copy_from_slice(&body[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let (base, delta) = match from {
            SeekFrom::Start(n) => {
                self.pos = n;
                return Ok(n);
            }
            SeekFrom::Current(d) => (self.pos, d),
            SeekFrom::End(d) => (
                self.total().ok_or_else(|| io::Error::other("unknown stream length"))?,
                d,
            ),
        };
        let np = base
            .checked_add_signed(delta)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        self.pos = np;
        Ok(np)
    }
}

impl MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.total()
    }
}

/// Seconds of audio the engine decodes from `info`.
#[cfg(test)]
pub fn probe_for_test(info: &StreamInfo) -> f32 {
    let mut s = Session::open(info).unwrap();
    let Source::Demux { reader, track_id, codec, .. } = &mut s.source else { panic!() };
    let (mut samples, mut rate, mut tmp) = (0usize, 0u32, vec![]);
    while let Ok(Some(p)) = reader.next_packet() {
        if p.track_id == *track_id {
            let (r, ch) = codec.decode(&p, &mut tmp).unwrap();
            (samples, rate) = (samples + tmp.len() / ch, r);
        }
    }
    samples as f32 / rate as f32
}

/// Blocking: the whole stream into `out`, through the audio cache. The cached copy is dropped afterwards, since the
/// caller keeps the file. `on` hears the fraction done (0..1) as it goes, when the stream's length is known.
pub fn download(info: &StreamInfo, out: &mut impl io::Write, on: impl Fn(f32)) -> io::Result<u64> {
    let mut src = HttpSource::open(info)?;
    let total = src.total();
    let (mut n, mut buf) = (0u64, vec![0u8; 64 << 10]);
    loop {
        let k = src.read(&mut buf)?;
        if k == 0 {
            break;
        }
        out.write_all(&buf[..k])?;
        n += k as u64;
        if let Some(t) = total.filter(|t| *t > 0) {
            on((n as f32 / t as f32).min(1.));
        }
    }
    if total.is_some_and(|t| t != n) {
        return Err(io::Error::other("the download stopped early"));
    }
    crate::cache::forget(info.cache_key());
    Ok(n)
}

/// Linear interpolation resampler that also maps the channel count.
/// ponytail: linear resample, swap for rubato if quality complaints.
struct Resample {
    ratio: f64,
    pos: f64,
    buf: Vec<f32>,
    out_ch: usize,
}

impl Resample {
    fn new(src_rate: u32, out_rate: u32, out_ch: usize) -> Self {
        Resample { ratio: src_rate as f64 / out_rate as f64, pos: 0.0, buf: Vec::new(), out_ch }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.pos = 0.0;
    }

    /// `src` is interleaved with `src_ch` channels; appends interleaved `out_ch` samples to `out`.
    fn process(&mut self, src: &[f32], src_ch: usize, out: &mut Vec<f32>) {
        let ch = self.out_ch;
        for f in src.chunks_exact(src_ch) {
            if ch == 1 {
                self.buf.push(f.iter().sum::<f32>() / src_ch as f32);
            } else {
                self.buf.extend((0..ch).map(|c| f[c.min(src_ch - 1)]));
            }
        }
        let frames = self.buf.len() / ch;
        while (self.pos as usize) + 1 < frames {
            let i = self.pos as usize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..ch {
                let (a, b) = (self.buf[i * ch + c], self.buf[(i + 1) * ch + c]);
                out.push(a + (b - a) * t);
            }
            self.pos += self.ratio;
        }
        let keep = (self.pos as usize).min(frames);
        self.buf.drain(..keep * ch);
        self.pos -= keep as f64;
    }
}

enum Codec {
    Opus(opus::Decoder),
    /// Anything symphonia decodes (AAC, MP3, FLAC, Vorbis, ALAC, ...); Opus goes through libopus.
    Sym(Box<dyn AudioDecoder>),
}

impl Codec {
    /// Decodes into `tmp` (interleaved f32). Returns (sample rate, channel count).
    fn decode(&mut self, packet: &Packet, tmp: &mut Vec<f32>) -> Result<(u32, usize), ()> {
        match self {
            Codec::Opus(d) => {
                tmp.clear();
                tmp.resize(OPUS_MAX_FRAME * 2, 0.0);
                let n = d.decode_float(&packet.data, tmp, false).map_err(|_| ())?;
                tmp.truncate(n * 2);
                Ok((OPUS_RATE, 2))
            }
            Codec::Sym(d) => {
                let buf = d.decode(packet).map_err(|_| ())?;
                tmp.clear();
                buf.copy_to_vec_interleaved(tmp);
                let spec = buf.spec();
                Ok((spec.rate(), spec.channels().count()))
            }
        }
    }
}

impl StreamInfo {
    pub fn cache_key(&self) -> &str {
        if self.cache_key.is_empty() { &self.url } else { &self.cache_key }
    }

    /// A file on disk: a download or local music.
    pub fn file(path: &std::path::Path, duration_sec: Option<u32>) -> StreamInfo {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        let mime_type = match ext.as_str() {
            "opus" => "audio/ogg; codecs=opus",
            "ogg" | "oga" => "audio/ogg",
            "m4a" | "mp4" | "aac" => "audio/mp4",
            "mp3" => "audio/mpeg",
            "flac" => "audio/flac",
            "wav" => "audio/wav",
            "webm" => "audio/webm",
            _ => "",
        };
        StreamInfo { url: format!("file://{}", path.display()), headers: HashMap::new(), mime_type: mime_type.into(), expires_in_seconds: 0, client: "file".into(), require_bounded_range: false, range_chunk_size_bytes: 0, use_range_chunks: false, duration_sec, bitrate: None, loudness_lufs: None, cache_key: String::new() }
    }

    /// A track the Spotify helper decodes (see `spotify.rs`); there is no URL to fetch.
    pub fn spotify(id: &str, duration_sec: Option<u32>) -> StreamInfo {
        StreamInfo { url: format!("spotify:{}", id.trim_start_matches("spotify:")), headers: HashMap::new(), mime_type: "audio/vorbis".into(), expires_in_seconds: 0, client: "spotify".into(), require_bounded_range: false, range_chunk_size_bytes: 0, use_range_chunks: false, duration_sec, bitrate: Some(320_000), loudness_lufs: None, cache_key: String::new() }
    }
}

enum Source {
    Demux { reader: Box<dyn FormatReader>, track_id: u32, time_base: Option<TimeBase>, codec: Codec },
    /// PCM from the Spotify helper. Connected on first use, so a seek is just a new connection from `from` seconds.
    Spotify { id: String, from: f32, conn: Option<std::io::BufReader<std::net::TcpStream>> },
}

/// Everything owned by one decode thread: where samples come from and the current track position.
struct Session {
    source: Source,
    tmp: Vec<f32>,
    resample: Option<Resample>,
    duration: Option<f32>,
    cache: (Arc<ChunkCache>, u64),
    /// Loudness YouTube reports for this track; the gain toward the target is derived from it.
    lufs: Option<f32>,
}

impl Session {
    fn open(info: &StreamInfo) -> Result<Session, String> {
        if let Some(id) = info.url.strip_prefix("spotify:") {
            let source = Source::Spotify { id: id.to_string(), from: 0., conn: None };
            let duration = info.duration_sec.map(|s| s as f32);
            return Ok(Session { source, tmp: Vec::new(), resample: None, duration, cache: (Arc::default(), 1), lufs: None });
        }
        let mut hint = Hint::new();
        let (mss, cache) = if let Some(path) = info.url.strip_prefix("file://") {
            let f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
            if let Some(ext) = std::path::Path::new(path).extension().and_then(|e| e.to_str()) {
                hint.with_extension(ext);
            }
            (MediaSourceStream::new(Box::new(f), MediaSourceStreamOptions::default()), (Arc::default(), 1))
        } else {
            let src = HttpSource::open(info).map_err(|e| e.to_string())?;
            let cache = (src.f.cache.clone(), src.f.chunk);
            (MediaSourceStream::new(Box::new(src), MediaSourceStreamOptions::default()), cache)
        };
        hint.mime_type(info.mime_type.split(';').next().unwrap_or_default().trim());
        let reader = get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| e.to_string())?;
        let track = reader.default_track(TrackType::Audio).ok_or("no audio track")?;
        let (track_id, time_base) = (track.id, track.time_base);
        let duration = match (track.duration, time_base) {
            (Some(d), Some(tb)) => tb.calc_duration(d).map(|t| t.as_secs_f64() as f32),
            _ => None,
        };
        // A fragmented MP4 (the stitched SoundCloud HLS) reports only its first fragment's length.
        let duration = match (duration, info.duration_sec) {
            (Some(d), Some(s)) if s as f32 > d + 2.0 => Some(s as f32),
            (d, _) => d,
        };
        let codec = if info.mime_type.contains("opus") {
            let d = opus::Decoder::new(OPUS_RATE, opus::Channels::Stereo).map_err(|e| e.to_string())?;
            Codec::Opus(d)
        } else {
            let Some(CodecParameters::Audio(params)) = track.codec_params.as_ref() else {
                return Err("no audio codec parameters".into());
            };
            let d = get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?;
            Codec::Sym(d)
        };
        Ok(Session { source: Source::Demux { reader, track_id, time_base, codec }, tmp: Vec::new(), resample: None, duration, cache, lufs: info.loudness_lufs })
    }

    /// Opens the Spotify stream if this is one and it is not open yet.
    fn connect(&mut self, shared: &Shared) -> Result<(), String> {
        if let Source::Spotify { id, from, conn: conn @ None } = &mut self.source {
            // librespot normalises to -14 LUFS; the pregain moves that to the chosen target.
            let gain = shared.normalize.load(Relaxed).then(|| (shared.target.load(Relaxed) - TARGET_LUFS as i32) as f32);
            *conn = Some(crate::spotify::open(id, *from, gain)?);
        }
        Ok(())
    }

    /// Seeks the source; returns the time it actually landed on.
    fn seek(&mut self, secs: f32) -> Result<f64, String> {
        // A playhead past the song's end (one carried over from another device or an earlier run) is the end of it,
        // and one before the start is the start: symphonia refuses either outright, which would fail the whole song.
        let secs = self.duration.map_or(secs, |d| secs.clamp(0., (d - 0.25).max(0.)));
        let base = match &mut self.source {
            Source::Spotify { from, conn, .. } => {
                (*from, *conn) = (secs, None);
                secs as f64
            }
            Source::Demux { reader, track_id, time_base, codec } => {
                let time = Time::try_from_secs_f64(secs as f64).ok_or("invalid seek position")?;
                let to = SeekTo::Time { time, track_id: Some(*track_id) };
                let landed = reader.seek(SeekMode::Accurate, to).map_err(|e| e.to_string())?;
                match codec {
                    Codec::Opus(d) => {
                        let _ = d.reset_state();
                    }
                    Codec::Sym(d) => d.reset(),
                }
                match time_base {
                    Some(tb) => tb.calc_time_saturating(landed.actual_ts).as_secs_f64(),
                    None => secs as f64,
                }
            }
        };
        if let Some(rs) = self.resample.as_mut() {
            rs.reset();
        }
        Ok(base)
    }

    /// Reads and decodes until there are samples in `pending`. Ok(false) at end of stream.
    fn decode_next(&mut self, shared: &Shared, pending: &mut Vec<f32>) -> Result<bool, String> {
        self.connect(shared)?;
        let (rate, ch) = match &mut self.source {
            Source::Spotify { conn, .. } => {
                // 50 ms of 44.1 kHz stereo f32.
                let mut bytes = Vec::with_capacity(2205 * 8);
                let conn = conn.as_mut().ok_or("Spotify stream closed")?;
                conn.take(2205 * 8).read_to_end(&mut bytes).map_err(|e| format!("Spotify stream: {e}"))?;
                if bytes.len() < 8 {
                    return Ok(false);
                }
                self.tmp.clear();
                self.tmp.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                (44_100, 2)
            }
            Source::Demux { reader, track_id, codec, .. } => loop {
                let Some(packet) = reader.next_packet().map_err(|e| e.to_string())? else {
                    return Ok(false);
                };
                if packet.track_id != *track_id {
                    continue;
                }
                if let Ok(format) = codec.decode(&packet, &mut self.tmp) {
                    break format;
                }
            },
        };
        let rs = self
            .resample
            .get_or_insert_with(|| Resample::new(rate, shared.out_rate, shared.out_ch));
        let from = pending.len();
        rs.process(&self.tmp, ch, pending);
        if shared.normalize.load(Relaxed) {
            let gain = normalize_gain(self.lufs, shared.target.load(Relaxed) as f32);
            if gain != 1. {
                pending[from..].iter_mut().for_each(|v| *v *= gain);
            }
        }
        Ok(true)
    }
}

struct Ring {
    samples: VecDeque<f32>,
    cap: usize,
    /// Output frames consumed by the cpal callback since `base`.
    played: u64,
    /// Track time (s) at which `played` was 0.
    base: f64,
    duration: Option<f32>,
    /// Chunk cache of the current stream and its chunk size, for the scrubber's buffered range.
    cache: Option<(Arc<ChunkCache>, u64)>,
    /// Bumped on load/seek/stop. Decode threads drop samples produced under an older epoch.
    epoch: u64,
    /// Bumped on load/stop only: a seek during the stream open must not stop it publishing the duration and cache.
    loads: u64,
    /// The next track already sitting in `samples` behind the current one.
    pending: Option<Boundary>,
    /// Boundaries crossed so far; lets the decode thread tell whether the old track is still the one playing.
    advances: u64,
    /// What was about to play when the sound was cut, still to be faded out over whatever plays now.
    cut: VecDeque<f32>,
    /// Samples left of the fade-in after a cut, and how long both fades are.
    rise: usize,
    fade: usize,
}

/// Where the next track starts in the ring, in `played` frames, and what describes it once it does.
struct Boundary {
    at: u64,
    duration: Option<f32>,
    cache: (Arc<ChunkCache>, u64),
}

/// A crossfade in progress on the decode side: `left` of the next track's `total` leading samples still to be added over the old tail.
#[derive(Default)]
struct Mix {
    left: usize,
    total: usize,
    ch: usize,
}

impl Ring {
    fn rebase(&mut self, base: f64) -> u64 {
        self.pending = None;
        self.samples.clear();
        self.rise = self.fade;
        self.played = 0;
        self.base = base;
        self.epoch
    }

    /// Call before the sound jumps or stops while it plays.
    fn cut(&mut self) {
        self.cut = self.samples.iter().take(self.fade).copied().collect();
        self.rise = self.fade;
    }

    fn restart(&mut self, base: f64) -> u64 {
        self.epoch += 1;
        self.rebase(base)
    }
}

/// Latest mono output samples, for the visualizer.
pub const TAP: usize = 2048;

struct Tap {
    buf: [f32; TAP],
    pos: usize,
}

struct Shared {
    ring: Mutex<Ring>,
    tap: Mutex<Tap>,
    /// Equalizer and effects; only the output callback and `Engine::set_eq` touch it.
    dsp: Mutex<crate::eq::Dsp>,
    events: Mutex<Vec<Event>>,
    playing: AtomicBool,
    volume: AtomicU32,
    /// Crossfade length in seconds (f32 bits); 0 = off. Set from the settings page, read by the decode thread.
    crossfade: AtomicU32,
    gapless: AtomicBool,
    normalize: AtomicBool,
    /// Loudness target in LUFS.
    target: AtomicI32,
    /// Stream to continue into when the current one ends; see `Engine::queue_next`.
    next: Mutex<Option<StreamInfo>>,
    out_rate: u32,
    out_ch: usize,
    /// The output device went away (set from cpal's error callback).
    lost: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    /// Wait between ring checks. Paused, nothing drains the ring, so back off; the ring covers the resume latency.
    // ponytail: polling backoff; a Condvar woken by the output callback would make it zero-wake if this still shows up in profiles.
    fn poll(&self) -> Duration {
        if self.playing.load(Relaxed) { POLL } else { PAUSED_POLL }
    }

    fn emit(&self, ev: Event) {
        self.events.lock().unwrap().push(ev);
        (self.wake)();
    }

    /// Moves `pending` into the ring once there is room. While `mix` is open the samples are added over the old track's
    /// faded-out tail instead of appended. False means full; retry later.
    fn try_push(&self, epoch: u64, pending: &mut Vec<f32>, mix: &mut Mix) -> bool {
        let mut r = self.ring.lock().unwrap();
        if r.epoch != epoch {
            pending.clear();
            mix.left = 0;
            return true;
        }
        let n = mix.left.min(pending.len());
        if n > 0 {
            let frames = (mix.total / mix.ch).max(1) as f32;
            for (k, b) in pending.drain(..n).enumerate() {
                let i = mix.total - mix.left + k;
                // The tail's front may already have played out; those samples of the new track are simply dropped.
                if let Some(idx) = (r.samples.len() + k).checked_sub(mix.left) {
                    let g = ((i / mix.ch) as f32 / frames * std::f32::consts::FRAC_PI_2).sin();
                    r.samples[idx] += b * g;
                }
            }
            mix.left -= n;
        }
        if pending.is_empty() {
            return true;
        }
        if !r.samples.is_empty() && r.samples.len() + pending.len() > r.cap {
            return false;
        }
        r.samples.extend(pending.drain(..));
        true
    }

    /// At the end of a stream: opens the queued next one and lines it up behind the old tail (fading that out under a
    /// crossfade). `None` means nothing to chain into, and the caller ends normally.
    fn chain(&self, epoch: u64, mix: &mut Mix) -> Option<(Session, StreamInfo, u64)> {
        let cf = f32::from_bits(self.crossfade.load(Relaxed));
        if !(self.gapless.load(Relaxed) || cf > 0.) {
            return None;
        }
        let loads = {
            let r = self.ring.lock().unwrap();
            if r.epoch != epoch || r.pending.is_some() {
                return None;
            }
            r.loads
        };
        let info = self.next.lock().unwrap().take()?;
        let mut next = Session::open(&info).ok()?;
        // Now, so a track that cannot play is never chained into.
        next.connect(self).ok()?;
        let mut r = self.ring.lock().unwrap();
        if r.epoch != epoch {
            // A seek came in while the stream opened; the old track is still the one playing, so keep this for its real end.
            // After another load it would be that track's next instead.
            if r.loads == loads {
                drop(r);
                *self.next.lock().unwrap() = Some(info);
            }
            return None;
        }
        let ch = self.out_ch;
        let avail = r.samples.len() / ch;
        let n = ((cf * self.out_rate as f32) as usize).min(avail);
        let len = r.samples.len();
        for k in 0..n {
            let g = (k as f32 / n as f32 * std::f32::consts::FRAC_PI_2).cos();
            for c in 0..ch {
                r.samples[len - (n - k) * ch + c] *= g;
            }
        }
        *mix = Mix { left: n * ch, total: n * ch, ch };
        r.pending = Some(Boundary { at: r.played + (avail - n) as u64, duration: next.duration, cache: next.cache.clone() });
        let adv = r.advances;
        Some((next, info, adv))
    }

    fn drained(&self, epoch: u64) -> bool {
        let r = self.ring.lock().unwrap();
        r.epoch != epoch || r.samples.is_empty()
    }

    fn finish(&self, epoch: u64) {
        if self.ring.lock().unwrap().epoch != epoch {
            return;
        }
        self.playing.store(false, Relaxed);
        self.emit(Event::Ended);
    }

    fn fail(&self, load: u64, msg: String) {
        if self.ring.lock().unwrap().loads != load {
            return;
        }
        self.playing.store(false, Relaxed);
        self.emit(Event::Error(msg));
    }
}

fn run(shared: &Shared, rx: &Receiver<f32>, info: &StreamInfo, mut epoch: u64, load: u64) -> Result<(), String> {
    let mut s = Session::open(info)?;
    {
        let mut r = shared.ring.lock().unwrap();
        if r.loads == load {
            r.duration = s.duration;
            r.cache = Some(s.cache.clone());
        }
    }
    let mut pending = Vec::new();
    let (mut eos, mut ended) = (false, false);
    // While the ring still holds the end of the track before this one: its session, its stream and the advance count at the hand-over.
    let mut prev: Option<(Session, StreamInfo, u64)> = None;
    let mut mix = Mix::default();
    // A seek that arrived while waiting on the ring.
    let mut woke = None;
    loop {
        let cmd = match woke.take().map(Ok).unwrap_or_else(|| rx.try_recv()) {
            Ok(secs) => Some(secs),
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) if ended => match rx.recv() {
                Ok(secs) => Some(secs),
                Err(_) => return Ok(()),
            },
            Err(TryRecvError::Empty) => None,
        };
        if cmd.is_some() && shared.ring.lock().unwrap().loads != load {
            return Ok(());
        }
        if cmd.is_some_and(f32::is_nan) {
            // `clear_next` cut the next track out of the ring: the old one is fully decoded, so just let it drain.
            if let Some((old, _, adv)) = prev.take() {
                if shared.ring.lock().unwrap().advances == adv {
                    s = old;
                    eos = true;
                    ended = false;
                }
            }
            pending.clear();
            mix.left = 0;
            epoch = shared.ring.lock().unwrap().epoch;
        } else if let Some(secs) = cmd {
            if let Some((old, info, adv)) = prev.take() {
                if shared.ring.lock().unwrap().advances == adv {
                    // Still inside the old track: seek that one, and chain into the next again when it ends.
                    s = old;
                    *shared.next.lock().unwrap() = Some(info);
                }
            }
            mix.left = 0;
            let base = s.seek(secs)?;
            let mut r = shared.ring.lock().unwrap();
            if r.loads != load {
                // Another track was loaded meanwhile, and the ring is its.
                return Ok(());
            }
            epoch = r.rebase(base);
            drop(r);
            pending.clear();
            eos = false;
            ended = false;
        } else {
            if let Some((_, _, adv)) = prev {
                if shared.ring.lock().unwrap().advances != adv {
                    prev = None;
                }
            }
            if !pending.is_empty() {
                if !shared.try_push(epoch, &mut pending, &mut mix) {
                    woke = rx.recv_timeout(shared.poll()).ok();
                }
            } else if eos {
                if shared.drained(epoch) {
                    shared.finish(epoch);
                    ended = true;
                } else {
                    woke = rx.recv_timeout(shared.poll()).ok();
                }
            } else if !s.decode_next(shared, &mut pending)? {
                match shared.chain(epoch, &mut mix) {
                    Some((next, info, adv)) => prev = Some((std::mem::replace(&mut s, next), info, adv)),
                    None => eos = true,
                }
            }
        }
    }
}

fn build_stream(dev: &cpal::Device, cfg: &SupportedStreamConfig, shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    let c = cfg.config();
    match cfg.sample_format() {
        SampleFormat::F32 => build::<f32>(dev, c, shared),
        SampleFormat::I16 => build::<i16>(dev, c, shared),
        SampleFormat::U16 => build::<u16>(dev, c, shared),
        f => Err(format!("unsupported sample format {f:?}")),
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    dev: &cpal::Device,
    cfg: cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let s = shared.clone();
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _| fill(&shared, data),
        move |e| {
            eprintln!("audio output: {e}");
            if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
                s.lost.store(true, Relaxed);
                (s.wake)();
            }
        },
        None,
    )
    .map_err(|e| e.to_string())
}

fn fill<T: FromSample<f32>>(shared: &Shared, data: &mut [T]) {
    let vol = f32::from_bits(shared.volume.load(Relaxed));
    let playing = shared.playing.load(Relaxed);
    let mut r = shared.ring.lock().unwrap();
    let mut got = 0usize;
    // Pop into a scratch buffer first so the equalizer can filter whole frames before the volume and the tap.
    let mut raw = [0f32; 8192];
    let mut tap = shared.tap.try_lock().ok();
    let mut dsp = shared.dsp.lock().unwrap();
    for block in data.chunks_mut(raw.len() - raw.len() % shared.out_ch) {
        let raw = &mut raw[..block.len()];
        for v in raw.iter_mut() {
            *v = if playing { r.samples.pop_front().inspect(|_| got += 1).unwrap_or(0.) } else { 0. };
            let fade = r.fade as f32;
            if playing && r.rise > 0 {
                *v *= 1. - r.rise as f32 / fade;
                r.rise -= 1;
            }
            if let Some(old) = r.cut.pop_front() {
                *v += old * (r.cut.len() + 1) as f32 / fade;
            }
        }
        dsp.process(raw);
        let mut acc = 0.;
        // try_lock: the callback must never wait on the UI thread reading the tap; a missed block is invisible.
        for (i, (s, v)) in block.iter_mut().zip(raw.iter()).enumerate() {
            acc += v;
            *s = T::from_sample_(v * vol);
            if (i + 1) % shared.out_ch == 0 {
                if let Some(t) = tap.as_mut() {
                    let p = t.pos;
                    t.buf[p] = acc / shared.out_ch as f32;
                    t.pos = (p + 1) % TAP;
                }
                acc = 0.;
            }
        }
    }
    drop(dsp);
    drop(tap);
    r.played += (got / shared.out_ch) as u64;
    let crossed = r.pending.as_ref().is_some_and(|b| r.played >= b.at);
    if crossed {
        let b = r.pending.take().unwrap();
        r.played -= b.at;
        r.base = 0.;
        r.duration = b.duration;
        r.cache = Some(b.cache);
        r.advances += 1;
    }
    drop(r);
    if crossed {
        shared.emit(Event::Advanced);
    }
}

/// Name to list `d` under, or None for ALSA plumbing (rate converters, surround/hw/plughw variants, one entry per HDMI jack...).
/// Only the sound servers and each card's `sysdefault` survive; other platforms report no driver and keep everything.
fn listed(d: &cpal::Device) -> Option<String> {
    let desc = d.description().ok()?;
    let keep = desc.driver().is_none_or(|k| matches!(k, "pipewire" | "pulse" | "jack") || k.starts_with("sysdefault:"));
    keep.then(|| desc.name().to_string())
}

/// Names of the output devices, for the settings picker.
pub fn output_names() -> Vec<String> {
    cpal::default_host().output_devices().into_iter().flatten().filter_map(|d| listed(&d)).collect()
}

fn best_config(dev: cpal::Device) -> Option<(cpal::Device, SupportedStreamConfig)> {
    let cfg = dev
        .supported_output_configs()
        .ok()?
        .filter_map(|r| r.try_with_sample_rate(OPUS_RATE))
        // PipeWire's ALSA plug-in lists every channel count up to 64; the max of an F32-only key picked the last of them.
        .max_by_key(|c| (c.channels() == 2, c.sample_format() == SampleFormat::F32))
        .or_else(|| dev.default_output_config().ok())?;
    Some((dev, cfg))
}

/// The device called `name`, or the default one when `name` is empty or no longer exists.
pub(crate) fn output_device(name: &str) -> Option<(cpal::Device, SupportedStreamConfig)> {
    let host = cpal::default_host();
    let named = || host.output_devices().ok()?.find(|d| listed(d).is_some_and(|n| n == name));
    let dev = Some(name).filter(|n| !n.is_empty()).and_then(|_| named()).or_else(|| host.default_output_device())?;
    best_config(dev)
}

#[cfg(target_os = "android")]
fn output_device_by_id(id: Option<i32>) -> Option<(cpal::Device, SupportedStreamConfig)> {
    let host = cpal::default_host();
    let dev = id
        .and_then(|n| host.device_by_id(&cpal::DeviceId::new(cpal::HostId::AAudio, n.to_string())))
        .or_else(|| host.default_output_device())?;
    best_config(dev)
}

/// Clamps to 0..=1, sorts and joins overlapping or touching ranges.
fn merge_ranges(mut v: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    v.retain_mut(|r| {
        r.0 = r.0.clamp(0., 1.);
        r.1 = r.1.clamp(0., 1.);
        r.1 > r.0
    });
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(v.len());
    for (s, e) in v {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

pub struct Engine {
    shared: Arc<Shared>,
    device: Option<(cpal::Device, SupportedStreamConfig)>,
    /// Opened and started by the first play: PipeWire counts even a never-started stream as running, which keeps the card awake.
    stream: Arc<OnceLock<Option<cpal::Stream>>>,
    /// The thread that starts and pauses `stream`.
    ctl: OnceLock<Sender<(Arc<OnceLock<Option<cpal::Stream>>>, bool)>>,
    /// Whether the device stream was last told to run.
    stream_on: AtomicBool,
    /// See [`Engine::hold`].
    #[cfg(target_os = "ios")]
    held: AtomicBool,
    tx: Mutex<Option<Sender<f32>>>,
}

impl Engine {
    /// `wake` is called (from any thread) whenever state changes or an event is queued, so the UI can repaint.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Engine {
        Engine::on(wake, "")
    }

    /// Like `new`, on the output device called `device` (the default one when empty or gone).
    pub fn on(wake: impl Fn() + Send + Sync + 'static, device: &str) -> Engine {
        Engine::with_device(wake, output_device(device))
    }

    /// Android: opens the AAudio stream on a specific `AudioDeviceInfo` id (or system default when `None`).
    #[cfg(target_os = "android")]
    pub fn on_device_id(wake: impl Fn() + Send + Sync + 'static, id: Option<i32>) -> Engine {
        Engine::with_device(wake, output_device_by_id(id))
    }

    fn with_device(wake: impl Fn() + Send + Sync + 'static, device: Option<(cpal::Device, SupportedStreamConfig)>) -> Engine {
        let (out_rate, out_ch) = match &device {
            Some((_, c)) => (c.sample_rate(), c.channels() as usize),
            None => (OPUS_RATE, 2),
        };
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring {
                samples: VecDeque::new(),
                cap: out_rate as usize * out_ch * RING_SECS,
                played: 0,
                base: 0.0,
                duration: None,
                cache: None,
                epoch: 0,
                loads: 0,
                pending: None,
                advances: 0,
                cut: VecDeque::new(),
                rise: 0,
                fade: (out_rate as f32 * CUT_SECS) as usize * out_ch,
            }),
            tap: Mutex::new(Tap { buf: [0.; TAP], pos: 0 }),
            dsp: Mutex::new(crate::eq::Dsp::new(out_rate, out_ch)),
            events: Mutex::new(Vec::new()),
            playing: AtomicBool::new(false),
            volume: AtomicU32::new(1f32.to_bits()),
            crossfade: AtomicU32::new(0f32.to_bits()),
            gapless: AtomicBool::new(true),
            normalize: AtomicBool::new(true),
            target: AtomicI32::new(TARGET_LUFS as i32),
            next: Mutex::new(None),
            out_rate,
            out_ch,
            lost: AtomicBool::new(false),
            wake: Arc::new(wake),
        });
        Engine { shared, device, stream: Arc::default(), ctl: OnceLock::new(), stream_on: AtomicBool::new(false), #[cfg(target_os = "ios")] held: AtomicBool::new(false), tx: Mutex::new(None) }
    }

    /// True once the output device has disappeared; the engine is then silent and should be replaced.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
    }

    /// Stop whatever plays, open `s`, seek to `start_secs`, start playing.
    pub fn load(&self, s: StreamInfo, start_secs: f32) {
        if self.stream().is_none() {
            return self.shared.emit(Event::Error("no audio output device".into()));
        }
        let (epoch, load) = {
            let mut r = self.shared.ring.lock().unwrap();
            r.duration = None;
            r.cache = None;
            r.loads += 1;
            *self.shared.next.lock().unwrap() = None;
            if self.is_playing() {
                r.cut();
            }
            (r.restart(start_secs as f64), r.loads)
        };
        let (tx, rx) = mpsc::channel();
        if start_secs > 0.0 {
            let _ = tx.send(start_secs);
        }
        // Dropping the previous sender ends its decode thread.
        *self.tx.lock().unwrap() = Some(tx);
        self.shared.playing.store(true, Relaxed);
        self.resume_stream();
        let shared = self.shared.clone();
        thread::spawn(move || {
            if let Err(e) = run(&shared, &rx, &s, epoch, load) {
                shared.fail(load, e);
            }
        });
        (self.shared.wake)();
    }

    pub fn play(&self) {
        self.shared.playing.store(true, Relaxed);
        self.resume_stream();
        (self.shared.wake)();
    }

    /// Pausing the device stream stops the output callback and lets the sound server idle the node. `played` only advances
    /// in the callback, so the position stays put. Errors are ignored: where a backend can't pause, the `playing` flag still silences it.
    pub fn pause(&self) {
        {
            let mut r = self.shared.ring.lock().unwrap();
            if self.shared.playing.swap(false, Relaxed) {
                r.cut();
            }
        }
        if self.stream.get().is_some_and(|s| s.is_some()) && self.stream_on.swap(false, Relaxed) {
            self.drive(false);
        }
        (self.shared.wake)();
    }

    /// Keeps the device stream running on silence while nothing plays here.
    #[cfg(target_os = "ios")]
    pub fn hold(&self, on: bool) {
        if on {
            self.held.store(true, Relaxed);
            self.resume_stream();
        } else if self.held.swap(false, Relaxed) && !self.is_playing() && self.stream_on.swap(false, Relaxed) {
            self.drive(false);
        }
    }

    /// Opens the device stream ahead of the first [`Engine::load`], off the calling thread: it took 0.2 s of a frame there.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn warm(&self) {
        let (cell, Some((dev, cfg))) = (self.stream.clone(), self.device.clone()) else { return };
        if cell.get().is_some() {
            return;
        }
        let shared = self.shared.clone();
        thread::spawn(move || {
            cell.get_or_init(|| build_stream(&dev, &cfg, shared).map_err(|e| eprintln!("audio: {e}")).ok());
        });
    }

    fn stream(&self) -> Option<&cpal::Stream> {
        self.stream
            .get_or_init(|| {
                let (dev, cfg) = self.device.as_ref()?;
                build_stream(dev, cfg, self.shared.clone()).map_err(|e| eprintln!("audio: {e}")).ok()
            })
            .as_ref()
    }

    fn resume_stream(&self) {
        if self.stream().is_some() && !self.stream_on.swap(true, Relaxed) {
            self.drive(true);
        }
    }

    /// Starts or pauses the opened device stream, on a worker and in order: AAudio blocks 100-400 ms in the call, and a pause
    /// waits until the device has played out what it holds. Paused with that still in it, it would open the next song with it.
    fn drive(&self, on: bool) {
        let tx = self.ctl.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<(Arc<OnceLock<Option<cpal::Stream>>>, bool)>();
            let shared = self.shared.clone();
            thread::spawn(move || {
                // Redundant play() calls on a running ALSA stream raise I/O errors.
                let mut running = false;
                for (cell, on) in rx {
                    if !on {
                        thread::sleep(IDLE_AFTER);
                        if shared.playing.load(Relaxed) {
                            continue;
                        }
                    }
                    if on == running {
                        continue;
                    }
                    if let Some(Some(s)) = cell.get() {
                        if let Err(e) = if on { s.play() } else { s.pause() } {
                            eprintln!("audio: {e}");
                        }
                        running = on;
                    }
                }
            });
            tx
        });
        let _ = tx.send((self.stream.clone(), on));
    }

    pub fn seek(&self, secs: f32) {
        {
            let mut r = self.shared.ring.lock().unwrap();
            let per_sec = (self.shared.out_rate as usize * self.shared.out_ch) as f64;
            let cursor = r.base + r.played as f64 / self.shared.out_rate as f64;
            let mut ahead = r.samples.len() as f64 / per_sec;
            // The next track's samples sit past the boundary and are not on this track's timeline.
            if let Some(b) = &r.pending {
                ahead = ahead.min(b.at.saturating_sub(r.played) as f64 / self.shared.out_rate as f64);
            }
            // Already decoded: drop the samples in between instead of re-seeking the stream.
            if !r.samples.is_empty() && (secs as f64) >= cursor && (secs as f64) < cursor + ahead {
                let frames = ((secs as f64 - cursor) * self.shared.out_rate as f64) as usize;
                if self.is_playing() {
                    r.cut();
                }
                r.samples.drain(..frames * self.shared.out_ch);
                r.played += frames as u64;
                drop(r);
                return (self.shared.wake)();
            }
            if self.is_playing() {
                r.cut();
            }
            r.restart(secs as f64);
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(secs);
        }
        (self.shared.wake)();
    }

    /// Seeks the active decode thread back to 0 and resumes playback; returns false if no decode thread is alive.
    pub fn restart(&self) -> bool {
        if self.tx.lock().unwrap().is_none() {
            return false;
        }
        {
            let mut r = self.shared.ring.lock().unwrap();
            if self.is_playing() {
                r.cut();
            }
            r.restart(0.0);
        }
        self.shared.events.lock().unwrap().retain(|e| !matches!(e, Event::Ended));
        if self.tx.lock().unwrap().as_ref().is_none_or(|tx| tx.send(0.0).is_err()) {
            return false;
        }
        self.shared.playing.store(true, Relaxed);
        self.resume_stream();
        (self.shared.wake)();
        true
    }

    /// Slider position 0..=1. Loudness is heard logarithmically, so the gain is its cube (the curve PulseAudio uses):
    /// a linear gain puts nearly all the audible change in the bottom tenth of the slider.
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.0).powi(3).to_bits(), Relaxed);
    }

    /// 0 turns crossfading off; clamped to 0..=12 s.
    pub fn set_crossfade(&self, secs: f32) {
        self.shared.crossfade.store(secs.clamp(0., 12.).to_bits(), Relaxed);
    }

    /// Continue into `s` without a gap (or crossfaded) when the current stream ends. Taken once; the player re-queues after each advance.
    pub fn queue_next(&self, s: StreamInfo) {
        *self.shared.next.lock().unwrap() = Some(s);
    }

    /// Forgets the queued next track, even if its samples are already behind the current one in the ring.
    pub fn clear_next(&self) {
        *self.shared.next.lock().unwrap() = None;
        {
            let mut r = self.shared.ring.lock().unwrap();
            let Some(b) = r.pending.take() else { return };
            let keep = b.at.saturating_sub(r.played) as usize * self.shared.out_ch;
            r.samples.truncate(keep);
            // Makes the decode thread's in-flight samples for the next track stale.
            r.epoch += 1;
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(f32::NAN);
        }
        (self.shared.wake)();
    }

    pub fn set_eq(&self, eq: crate::eq::Eq) {
        self.shared.dsp.lock().unwrap().set(eq);
    }

    pub fn set_normalize(&self, on: bool) {
        self.shared.normalize.store(on, Relaxed);
    }

    pub fn set_target(&self, lufs: i8) {
        self.shared.target.store(lufs as i32, Relaxed);
    }

    pub fn set_gapless(&self, on: bool) {
        self.shared.gapless.store(on, Relaxed);
    }

    pub fn stop(&self) {
        *self.tx.lock().unwrap() = None;
        *self.shared.next.lock().unwrap() = None;
        {
            let mut r = self.shared.ring.lock().unwrap();
            if self.shared.playing.swap(false, Relaxed) {
                r.cut();
            }
            r.duration = None;
            r.cache = None;
            r.loads += 1;
            r.restart(0.0);
        }
        (self.shared.wake)();
    }

    pub fn out_rate(&self) -> u32 {
        self.shared.out_rate
    }

    /// Copies the most recent `TAP` mono output samples, oldest first; false when nothing is playing.
    pub fn tap(&self, out: &mut [f32; TAP]) -> bool {
        if !self.is_playing() {
            return false;
        }
        let t = self.shared.tap.lock().unwrap();
        let (a, b) = t.buf.split_at(t.pos);
        out[..b.len()].copy_from_slice(b);
        out[b.len()..].copy_from_slice(a);
        true
    }

    /// Seconds actually played out (output-callback frames since the last load/seek, plus the base).
    pub fn position(&self) -> f32 {
        let r = self.shared.ring.lock().unwrap();
        (r.base + r.played as f64 / self.shared.out_rate as f64) as f32
    }

    pub fn duration(&self) -> Option<f32> {
        self.shared.ring.lock().unwrap().duration
    }

    /// Buffered parts of the song as sorted, merged fractions of `dur` (the caller's: WebM streams often carry none):
    /// downloaded chunks plus the decoded-ahead span.
    pub fn cached(&self, dur: f32) -> Vec<(f32, f32)> {
        if dur <= 0. {
            return Vec::new();
        }
        let (cache, chunk, dur, play, ahead) = {
            let r = self.shared.ring.lock().unwrap();
            let Some((c, n)) = r.cache.clone() else { return Vec::new() };
            let rate = self.shared.out_rate as f64;
            let play = r.base + r.played as f64 / rate;
            (c, n, dur as f64, play, r.samples.len() as f64 / (rate * self.shared.out_ch as f64))
        };
        let st = cache.state.lock().unwrap();
        let Some(total) = st.total.filter(|t| *t > 0) else { return Vec::new() };
        // ponytail: assumes roughly constant bitrate and ignores the container header, so bytes map linearly to time.
        let mut ranges: Vec<(f32, f32)> = st
            .chunks
            .iter()
            .map(|(i, b)| {
                let start = i * chunk;
                ((start as f64 / total as f64) as f32, ((start + b.len() as u64) as f64 / total as f64) as f32)
            })
            .collect();
        drop(st);
        ranges.push(((play / dur) as f32, ((play + ahead) / dur) as f32));
        merge_ranges(ranges)
    }

    /// Playing but the decoded ring is empty: the output is silent while the stream catches up.
    /// Decoded audio is waiting to play, paused or not.
    pub fn primed(&self) -> bool {
        !self.shared.ring.lock().unwrap().samples.is_empty()
    }

    pub fn starved(&self) -> bool {
        self.is_playing() && self.shared.ring.lock().unwrap().samples.is_empty()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Relaxed)
    }

    pub fn poll_events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.shared.events.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::{chunk_range, merge_ranges, CacheState, Mix, Ring, Shared, Tap, TAP};
    use std::sync::Arc;

    #[test]
    fn normalize_gain_targets_minus_14_and_clamps() {
        assert_eq!(super::normalize_gain(None, -14.), 1.);
        assert!((super::normalize_gain(Some(-14.), -14.) - 1.).abs() < 1e-6);
        assert!((super::normalize_gain(Some(-8.), -14.) - 0.501).abs() < 0.01);
        assert!((super::normalize_gain(Some(-40.), -14.) - 1.413).abs() < 0.01);
    }

    #[test]
    fn try_push_blends_the_head_of_the_next_track_over_the_old_tail() {
        use std::sync::atomic::{AtomicBool, AtomicU32};
        use std::sync::Mutex;
        let shared = Shared {
            ring: Mutex::new(Ring { samples: [1.; 4].into(), cap: 100, played: 0, base: 0., duration: None, cache: None, epoch: 0, loads: 0, pending: None, advances: 0, cut: Default::default(), rise: 0, fade: 0 }),
            events: Mutex::new(vec![]),
            playing: AtomicBool::new(true),
            volume: AtomicU32::new(0),
            crossfade: AtomicU32::new(0),
            gapless: AtomicBool::new(true),
            normalize: AtomicBool::new(true),
            target: std::sync::atomic::AtomicI32::new(-14),
            next: Mutex::new(None),
            out_rate: 4,
            out_ch: 1,
            lost: AtomicBool::new(false),
            tap: Mutex::new(Tap { buf: [0.; TAP], pos: 0 }),
            dsp: Mutex::new(crate::eq::Dsp::new(4, 1)),
            wake: Arc::new(|| {}),
        };
        let mut mix = Mix { left: 4, total: 4, ch: 1 };
        let mut pending = vec![1.; 6];
        assert!(shared.try_push(0, &mut pending, &mut mix));
        let r = shared.ring.lock().unwrap();
        assert_eq!(r.samples.len(), 6);
        assert!((r.samples[0] - 1.).abs() < 1e-6 && r.samples[3] > 1.9 && r.samples[5] == 1.);
        assert_eq!(mix.left, 0);
    }

    #[test]
    fn merge_ranges_joins_and_clamps() {
        let m = merge_ranges(vec![(0.5, 0.7), (0., 0.2), (0.1, 0.3), (0.7, 0.8), (0.9, 1.2), (0.4, 0.4)]);
        assert_eq!(m, [(0., 0.3), (0.5, 0.8), (0.9, 1.)]);
    }

    #[test]
    fn cache_evicts_farthest_chunk() {
        let mut st = CacheState { keep: 3, ..Default::default() };
        for i in [0, 1, 2, 9] {
            st.chunks.insert(i, Arc::new(vec![]));
        }
        st.evict(9);
        let mut left: Vec<_> = st.chunks.keys().copied().collect();
        left.sort();
        assert_eq!(left, [1, 2, 9]);
    }

    #[test]
    fn chunk_range_math() {
        let mib = 1u64 << 20;
        assert_eq!(chunk_range(2_500_000, mib, None), (2 * mib, 3 * mib - 1));
        assert_eq!(chunk_range(0, mib, Some(100)), (0, 99));
        assert_eq!(chunk_range(mib - 1, mib, Some(5 * mib)), (0, mib - 1));
        assert_eq!(chunk_range(4_500_000, mib, Some(4_600_000)), (4 * mib, 4_599_999));
    }

    /// Live and muted: saved Spotify login + network + sound device. Needs the helper beside the test binary:
    /// (`cargo test --no-run` prints where): `cargo test -p serafin live_spotify -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_spotify() {
        let sleep = |s| std::thread::sleep(std::time::Duration::from_secs(s));
        let info = super::StreamInfo::spotify("4PTG3Z6ehGkBFwjybzWkR8", Some(213));
        let e = super::Engine::new(|| {});
        e.set_volume(0.);
        e.load(info.clone(), 0.);
        sleep(6);
        let a = e.position();
        e.seek(200.);
        e.queue_next(info);
        sleep(6);
        let b = e.position();
        sleep(12);
        let c = e.position();
        let events = e.poll_events();
        crate::spotify::stop();
        println!("after 6s {a:.1}, after seek {b:.1}, after the end {c:.1}, events {events:?}");
        assert!(a > 2. && b > 202. && c < 30. && matches!(events[..], [super::Event::Advanced]));
    }

    /// Live: daemon + network + sound device. `cargo test -p serafin live_playback -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_playback() {
        let id = std::env::var("VIDEO_ID").unwrap_or_else(|_| "dQw4w9WgXcQ".into());
        let info: super::StreamInfo = crate::backend::get(&format!("/music/stream/{id}")).expect("resolve");
        println!("mime {} client {}", info.mime_type, info.client);
        let e = super::Engine::new(|| {});
        e.load(info, 0.);
        std::thread::sleep(std::time::Duration::from_secs(5));
        let p = e.position();
        e.seek(90.);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let events = e.poll_events();
        let errs: Vec<_> = events.iter().filter_map(|v| if let super::Event::Error(s) = v { Some(s.clone()) } else { None }).collect();
        println!("pos after 5s {p:.2}, after seek {:.2}, duration {:?}, errors {errs:?}", e.position(), e.duration());
        crate::backend::stop();
        assert!(errs.is_empty() && p > 3. && e.position() > 90.5);
    }

    /// Live: the position freezes while paused (also across a seek) and moves again after resume.
    #[test]
    #[ignore]
    fn live_pause_resume() {
        let sleep = |s| std::thread::sleep(std::time::Duration::from_secs(s));
        let id = std::env::var("VIDEO_ID").unwrap_or_else(|_| "dQw4w9WgXcQ".into());
        let info: super::StreamInfo = crate::backend::get(&format!("/music/stream/{id}")).expect("resolve");
        let e = super::Engine::new(|| {});
        e.load(info, 0.);
        sleep(3);
        e.pause();
        sleep(1);
        let (a, b) = (e.position(), { sleep(3); e.position() });
        e.seek(60.);
        sleep(2);
        let c = e.position();
        e.play();
        sleep(3);
        let d = e.position();
        crate::backend::stop();
        println!("playing {a:.2} paused {b:.2} after seek (paused) {c:.2} resumed {d:.2}");
        assert!(a > 2. && (b - a).abs() < 0.05 && (c - 60.).abs() < 1.5 && d > c + 2.);
    }
    #[test]
    fn a_cut_fades_instead_of_stopping_mid_wave() {
        let e = super::Engine::with_device(|| {}, None);
        e.shared.ring.lock().unwrap().samples = [1.; 48_000].into();
        e.shared.playing.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut out = vec![];
        let mut pump = |e: &super::Engine| {
            let mut b = [0f32; 2048];
            super::fill(&e.shared, &mut b);
            out.extend(b);
        };
        pump(&e);
        e.pause();
        pump(&e);
        e.play();
        pump(&e);
        e.stop();
        pump(&e);
        assert_eq!((out[2047], out[4095], out[6143], out[8191]), (1., 0., 1., 0.));
        assert!(out.windows(3).all(|w| (w[2] - w[0]).abs() < 0.01));
    }
}
