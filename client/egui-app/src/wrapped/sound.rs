//! The Wrapped theme: its own small mixer on its own cpal stream. Ported from the sound part of `design/wrapped-flow.html`.
//! An intro, then the keys and beat layers looping in step, filtered and echoed as each page asks. Everything glides.

use std::f64::consts::{PI, TAU};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub(crate) const BAR: f32 = 2.22222;
pub(crate) const HITS: [f32; 4] = [0.0, 0.417, 0.833, 1.111];

/// Time constants, seconds.
const FADE: f32 = 0.9;
const MUTE: f32 = 0.08;
const HUSH: f32 = 0.09;
/// The loop files carry this much before the loop point, and the loop itself is 40 bars.
const PRE_ROLL: f64 = 0.25;
const LOOP_SECS: f64 = 800.0 / 9.0;
/// AAC encoder delay of the three files (their edit list), which symphonia does not trim.
const PRIMING: usize = 1024;
const EAR_N: usize = 1024;

type Pcm = Vec<[f32; 2]>;

/// How much of the theme a page hears. The four of these glide, nothing ever jumps.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Mix {
    pub keys: f32,
    pub beat: f32,
    /// Low-pass, Hz.
    pub low: f32,
    /// The empty room: high-pass at 260 Hz and reverb at .55.
    pub air: bool,
}

impl Mix {
    pub const FULL: Mix = Mix { keys: 0.72, beat: 0.72, low: 20000.0, air: false };
    pub const OFF: Mix = Mix { keys: 0.0, beat: 0.0, low: 2500.0, air: false };
}

fn load_f(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}

fn store_f(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Relaxed);
}

/// What the UI, the decoders and the callback share.
struct Shared {
    intro: OnceLock<Arc<Pcm>>,
    /// Keys and beat together, so that they can only start together.
    loops: OnceLock<[Arc<Pcm>; 2]>,
    keys: AtomicU32,
    beat: AtomicU32,
    low: AtomicU32,
    air: AtomicBool,
    muted: AtomicBool,
    volume: AtomicU32,
    failed: AtomicBool,
    closing: AtomicBool,
    /// Counters: the callback acts when one moves.
    opens: AtomicU32,
    jumps: AtomicU32,
    bursts: AtomicU32,
    lead: AtomicU32,
    /// When the intro's first sample left (or leaves), in microseconds since `epoch`.
    origin: AtomicI64,
    epoch: Instant,
    /// The last output samples before the volume, mono, and where the next one goes.
    tap: Mutex<([f32; EAR_N], usize)>,
}

impl Shared {
    fn new(volume: f32) -> Arc<Shared> {
        Arc::new(Shared {
            intro: OnceLock::new(),
            loops: OnceLock::new(),
            keys: AtomicU32::new(0),
            beat: AtomicU32::new(0),
            low: AtomicU32::new(Mix::OFF.low.to_bits()),
            air: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(volume.clamp(0., 1.).to_bits()),
            failed: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            opens: AtomicU32::new(0),
            jumps: AtomicU32::new(0),
            bursts: AtomicU32::new(0),
            lead: AtomicU32::new(0),
            origin: AtomicI64::new(0),
            epoch: Instant::now(),
            tap: Mutex::new(([0.; EAR_N], 0)),
        })
    }

    fn now_us(&self) -> i64 {
        self.epoch.elapsed().as_micros() as i64
    }
}

// ---------- decoding

/// Decodes an embedded m4a to stereo, cut to what its edit list says is audio.
fn decode(bytes: &'static [u8]) -> Result<(Pcm, u32), String> {
    let err = |e: symphonia::core::errors::Error| e.to_string();
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut reader = symphonia::default::get_probe()
        .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(err)?;
    let track = reader.default_track(TrackType::Audio).ok_or("no audio track")?;
    let track_id = track.id;
    let Some(CodecParameters::Audio(params)) = track.codec_params.as_ref() else { return Err("no audio codec parameters".into()) };
    let mut codec = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(err)?;
    let (mut out, mut rate, mut tmp) = (Pcm::new(), 0, Vec::<f32>::new());
    while let Some(p) = reader.next_packet().map_err(err)? {
        if p.track_id != track_id {
            continue;
        }
        let buf = codec.decode(&p).map_err(err)?;
        tmp.clear();
        buf.copy_to_vec_interleaved(&mut tmp);
        rate = buf.spec().rate();
        let ch = buf.spec().channels().count().max(1);
        out.extend(tmp.chunks_exact(ch).map(|f| [f[0], f[1.min(ch - 1)]]));
    }
    // elst: type, version/flags, entry count, then the segment duration (movie timescale, here the sample rate).
    let len = bytes.windows(4).rposition(|w| w == b"elst").and_then(|i| bytes.get(i + 12..i + 16)).map(|d| u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize);
    out.drain(..PRIMING.min(out.len()));
    out.truncate(len.unwrap_or(usize::MAX));
    Ok((out, rate))
}

/// Windowed-sinc resampling. `wrap` reads the input as a circle, so a loop stays seamless.
fn resample(x: &[[f32; 2]], from: u32, to: u32, wrap: bool) -> Pcm {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    const HALF: usize = 16;
    const PHASES: usize = 512;
    let cut = 0.95 * (to as f64 / from as f64).min(1.);
    let table: Vec<[f32; 2 * HALF]> = (0..=PHASES)
        .map(|p| {
            let mut k = [0f32; 2 * HALF];
            for (i, k) in k.iter_mut().enumerate() {
                let d = i as f64 - (HALF - 1) as f64 - p as f64 / PHASES as f64;
                let sinc = if d == 0. { cut } else { (PI * cut * d).sin() / (PI * d) };
                let w = PI * d / HALF as f64;
                *k = (sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2. * w).cos())) as f32;
            }
            let sum: f32 = k.iter().sum();
            k.map(|v| v / sum)
        })
        .collect();
    let len = (x.len() as f64 * to as f64 / from as f64).round() as usize;
    let step = x.len() as f64 / len as f64;
    let n = x.len() as isize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * step;
            let at = pos as usize;
            let ph = (pos - at as f64) * PHASES as f64;
            let (p, f) = (ph as usize, ph.fract() as f32);
            let mut o = [0f32; 2];
            for j in 0..2 * HALF {
                let s = at as isize + j as isize - (HALF as isize - 1);
                let s = if wrap { x[s.rem_euclid(n) as usize] } else if s >= 0 && s < n { x[s as usize] } else { [0.; 2] };
                let k = table[p][j] + (table[p + 1][j] - table[p][j]) * f;
                o = [o[0] + s[0] * k, o[1] + s[1] * k];
            }
            o
        })
        .collect()
}

/// The 40 bars between the loop points.
fn cut_loop(x: &[[f32; 2]], rate: u32) -> &[[f32; 2]] {
    let a = ((PRE_ROLL * rate as f64).round() as usize).min(x.len());
    let b = (a + (LOOP_SECS * rate as f64).round() as usize).min(x.len());
    &x[a..b]
}

/// Decodes everything to `out_rate`: the intro first, then the two layers side by side.
// ponytail: about 70 MB of f32 while Wrapped is open; i16 would halve it.
fn load(shared: &Shared, out_rate: u32) {
    fn asset(name: &str, bytes: &'static [u8]) -> (Pcm, u32) {
        decode(bytes).unwrap_or_else(|e| {
            eprintln!("wrapped sound {name}: {e}");
            (Pcm::new(), 48_000)
        })
    }
    let (x, rate) = asset("intro", include_bytes!("../../assets/wrapped/intro.m4a"));
    let _ = shared.intro.set(Arc::new(resample(&x, rate, out_rate, false)));
    let layer = |name, bytes| {
        let (x, rate) = asset(name, bytes);
        Arc::new(resample(cut_loop(&x, rate), rate, out_rate, true))
    };
    let loops = thread::scope(|s| {
        let beat = s.spawn(|| layer("beat", include_bytes!("../../assets/wrapped/beat.m4a")));
        let keys = layer("keys", include_bytes!("../../assets/wrapped/keys.m4a"));
        [keys, beat.join().unwrap_or_default()]
    });
    let _ = shared.loops.set(loops);
}

// ---------- DSP

#[derive(Clone, Copy)]
enum Filter {
    Low,
    High,
    Band,
}

/// The Web Audio biquads, stereo. Low and high pass take Q in dB there, band pass does not.
#[derive(Default)]
struct Biquad {
    c: [f32; 5],
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn set(&mut self, kind: Filter, freq: f32, q: f32, rate: f32) {
        let w = std::f32::consts::TAU * freq.clamp(1., rate * 0.49) / rate;
        let (sin, cos) = w.sin_cos();
        let q = if matches!(kind, Filter::Band) { q } else { 10f32.powf(q / 20.) };
        let al = sin / (2. * q);
        let (b0, b1, b2) = match kind {
            Filter::Low => ((1. - cos) / 2., 1. - cos, (1. - cos) / 2.),
            Filter::High => ((1. + cos) / 2., -(1. + cos), (1. + cos) / 2.),
            Filter::Band => (al, 0., -al),
        };
        self.c = [b0, b1, b2, -2. * cos, 1. - al].map(|v| v / (1. + al));
    }

    fn run(&mut self, x: [f32; 2]) -> [f32; 2] {
        let [b0, b1, b2, a1, a2] = self.c;
        let mut y = [0.; 2];
        for i in 0..2 {
            let z = &mut self.z[i];
            y[i] = b0 * x[i] + z[0];
            z[0] = b1 * x[i] - a1 * y[i] + z[1];
            z[1] = b2 * x[i] - a2 * y[i];
        }
        y
    }

    /// Denormals are slow; silence is zero.
    fn flush(&mut self) {
        self.z.iter_mut().flatten().filter(|v| v.abs() < 1e-18).for_each(|v| *v = 0.);
    }
}

/// A delay line: comb (with a low-pass in the loop) or all-pass.
struct Line {
    buf: Vec<f32>,
    at: usize,
    low: f32,
    feedback: f32,
}

impl Line {
    fn new(samples: usize, feedback: f32) -> Line {
        Line { buf: vec![0.; samples.max(1)], at: 0, low: 0., feedback }
    }

    fn push(&mut self, v: f32) {
        self.buf[self.at] = if v.abs() < 1e-18 { 0. } else { v };
        self.at = (self.at + 1) % self.buf.len();
    }

    fn comb(&mut self, x: f32) -> f32 {
        let y = self.buf[self.at];
        self.low = y * 0.6 + self.low * 0.4;
        self.push(x + self.low * self.feedback);
        y
    }

    fn allpass(&mut self, x: f32) -> f32 {
        let y = self.buf[self.at];
        self.push(x + y * 0.5);
        y - x
    }
}

/// Freeverb with its feedback set for a tail of about two seconds.
struct Reverb {
    combs: [[Line; 8]; 2],
    passes: [[Line; 4]; 2],
    used: bool,
}

impl Reverb {
    fn new(rate: f32) -> Reverb {
        let len = |n: usize, side: usize| ((n + side * 23) as f32 * rate / 44100.) as usize;
        let comb = |side| [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617].map(|n| Line::new(len(n, side), 10f32.powf(-3. * len(n, side) as f32 / (rate * 2.))));
        let pass = |side| [556, 441, 341, 225].map(|n| Line::new(len(n, side), 0.));
        Reverb { combs: [comb(0), comb(1)], passes: [pass(0), pass(1)], used: false }
    }

    fn run(&mut self, x: [f32; 2]) -> [f32; 2] {
        self.used = true;
        let input = (x[0] + x[1]) * 0.05;
        std::array::from_fn(|side| {
            let y = self.combs[side].iter_mut().map(|c| c.comb(input)).sum();
            self.passes[side].iter_mut().fold(y, |y, p| p.allpass(y))
        })
    }

    fn clear(&mut self) {
        if !std::mem::take(&mut self.used) {
            return;
        }
        for l in self.combs.iter_mut().flatten().chain(self.passes.iter_mut().flatten()) {
            l.buf.fill(0.);
            l.low = 0.;
        }
    }
}

/// Everything the callback computes. Allocates only in `new`.
struct Dsp {
    shared: Arc<Shared>,
    rate: f32,
    /// Frames since the intro's first sample; None until opened.
    t: Option<i64>,
    loop_at: i64,
    seen: [u32; 3],
    keys: f32,
    beat: f32,
    send: f32,
    mute: f32,
    volume: f32,
    intro: f32,
    intro_to: f32,
    low: f32,
    high: f32,
    lowpass: Biquad,
    highpass: Biquad,
    reverb: Reverb,
    /// Frames into the balloon pop.
    pop: Option<u32>,
    noise: u32,
    band: Biquad,
}

impl Dsp {
    fn new(shared: Arc<Shared>, rate: u32) -> Dsp {
        let rate = rate as f32;
        let mut band = Biquad::default();
        band.set(Filter::Band, 1100., 0.5, rate);
        Dsp {
            rate,
            t: None,
            loop_at: 0,
            seen: [0; 3],
            keys: 0.,
            beat: 0.,
            send: 0.,
            mute: if shared.muted.load(Relaxed) { 0. } else { 1. },
            volume: load_f(&shared.volume),
            intro: 1.,
            intro_to: 1.,
            low: load_f(&shared.low),
            high: 10.,
            lowpass: Biquad::default(),
            highpass: Biquad::default(),
            reverb: Reverb::new(rate),
            pop: None,
            noise: 0x2545_f491,
            band,
            shared,
        }
    }

    fn commands(&mut self) {
        let s = &self.shared;
        let now = [s.opens.load(Relaxed), s.jumps.load(Relaxed), s.bursts.load(Relaxed)];
        let was = std::mem::replace(&mut self.seen, now);
        if now[0] != was[0] {
            self.t = Some(-((load_f(&s.lead).max(0.) * self.rate).round() as i64));
            self.loop_at = (BAR * self.rate).round() as i64;
            (self.intro, self.intro_to) = (1., 1.);
        }
        if let Some(t) = self.t.as_mut().filter(|_| now[1] != was[1]) {
            *t = (*t).max(0);
            self.loop_at = self.loop_at.min(*t);
            self.intro_to = 0.;
        }
        if now[2] != was[2] {
            self.pop = Some(0);
        }
    }

    /// `out` is interleaved stereo.
    fn render(&mut self, out: &mut [f32]) {
        self.commands();
        let shared = self.shared.clone();
        let (intro, loops) = (shared.intro.get(), shared.loops.get());
        let closing = shared.closing.load(Relaxed);
        let to_keys = load_f(&shared.keys);
        let to_beat = load_f(&shared.beat);
        let to_low = load_f(&shared.low);
        let air = shared.air.load(Relaxed);
        let (to_send, to_high) = if air { (0.55, 260.) } else { (0., 10.) };
        let to_mute = if closing || shared.muted.load(Relaxed) { 0. } else { 1. };
        let to_volume = load_f(&shared.volume);
        let rate = self.rate;
        let k = |tau: f32| 1. - (-1. / (tau * rate)).exp();
        let (kf, km, ki, kv) = (k(FADE), k(if closing { HUSH } else { MUTE }), k(HUSH), k(0.02));
        let pop_len = (0.14 * rate) as u32;
        // The UI thread only holds the tap to copy it; a missed block is invisible.
        let mut tap = shared.tap.try_lock().ok();
        for block in out.chunks_mut(64) {
            let frames = block.len() / 2;
            let kb = 1. - (-(frames as f32) / (FADE * rate)).exp();
            self.low += (to_low - self.low) * kb;
            self.high += (to_high - self.high) * kb;
            self.lowpass.set(Filter::Low, self.low, 0.6, rate);
            self.highpass.set(Filter::High, self.high, 1., rate);
            for frame in block.chunks_exact_mut(2) {
                self.keys += (to_keys - self.keys) * kf;
                self.beat += (to_beat - self.beat) * kf;
                self.send += (to_send - self.send) * kf;
                self.mute += (to_mute - self.mute) * km;
                self.volume += (to_volume - self.volume) * kv;
                self.intro += (self.intro_to - self.intro) * ki;
                let (mut music, mut head) = ([0f32; 2], [0f32; 2]);
                if let Some(t) = self.t {
                    let from_loop = t - self.loop_at;
                    if let (Some([keys, beat]), true) = (loops, from_loop >= 0) {
                        for (pcm, gain) in [(keys, self.keys), (beat, self.beat)] {
                            if !pcm.is_empty() {
                                let s = pcm[from_loop as usize % pcm.len()];
                                music = [music[0] + s[0] * gain, music[1] + s[1] * gain];
                            }
                        }
                    }
                    if let Some(s) = intro.filter(|_| t >= 0).and_then(|p| p.get(t as usize)) {
                        head = [s[0] * self.intro, s[1] * self.intro];
                    }
                    self.t = Some(t + 1);
                }
                let mut y = self.highpass.run(self.lowpass.run(music));
                if self.send >= 0.001 {
                    let wet = self.reverb.run(y);
                    y = [y[0] + wet[0] * self.send, y[1] + wet[1] * self.send];
                } else {
                    self.reverb.clear();
                }
                if let Some(i) = self.pop {
                    let mut n = 0.;
                    if i < pop_len {
                        self.noise ^= self.noise << 13;
                        self.noise ^= self.noise >> 17;
                        self.noise ^= self.noise << 5;
                        n = (self.noise as f32 / u32::MAX as f32 * 2. - 1.) * (-9. * i as f32 / pop_len as f32).exp();
                    }
                    let p = self.band.run([n, n]);
                    head = [head[0] + p[0], head[1] + p[1]];
                    // The filter rings a little after the noise ends.
                    self.pop = (i < pop_len * 2).then_some(i + 1);
                }
                let g = 0.8 * self.mute;
                let y = [(y[0] + head[0]) * g, (y[1] + head[1]) * g];
                if let Some(t) = tap.as_mut() {
                    let p = t.1;
                    t.0[p] = (y[0] + y[1]) / 2.;
                    t.1 = (p + 1) % EAR_N;
                }
                frame[0] = (y[0] * self.volume).clamp(-1., 1.);
                frame[1] = (y[1] * self.volume).clamp(-1., 1.);
            }
            self.lowpass.flush();
            self.highpass.flush();
            self.band.flush();
        }
    }

    /// Fills a device buffer of `ch` channels, and keeps `origin` true to what has been handed over.
    fn fill<T: FromSample<f32>>(&mut self, data: &mut [T], ch: usize) {
        let now = self.shared.now_us();
        let mut stereo = [0f32; 1024];
        let mut first = None;
        for block in data.chunks_mut(512 * ch) {
            let frames = block.len() / ch;
            let s = &mut stereo[..frames * 2];
            self.render(s);
            first = first.or(self.t.map(|t| t - frames as i64));
            for (out, f) in block.chunks_exact_mut(ch).zip(s.chunks_exact(2)) {
                for (i, o) in out.iter_mut().enumerate() {
                    *o = T::from_sample_(match (ch, i) {
                        (1, _) => (f[0] + f[1]) / 2.,
                        (_, 0 | 1) => f[i],
                        _ => 0.,
                    });
                }
            }
        }
        if let Some(t) = first {
            let new = now - (t as f64 * 1e6 / self.rate as f64) as i64;
            let old = self.shared.origin.load(Relaxed);
            // Callbacks come unevenly: follow slowly, unless it is really off.
            let next = if (new - old).abs() > 100_000 { new } else { old + (new - old) / 16 };
            self.shared.origin.store(next, Relaxed);
        }
    }
}

// ---------- output

fn build<T: SizedSample + FromSample<f32>>(dev: &cpal::Device, cfg: cpal::StreamConfig, mut dsp: Dsp) -> Result<cpal::Stream, String> {
    let ch = cfg.channels.max(1) as usize;
    dev.build_output_stream(cfg, move |data: &mut [T], _| dsp.fill(data, ch), |e| eprintln!("wrapped audio output: {e}"), None).map_err(|e| e.to_string())
}

fn open_stream(device: &str, shared: &Arc<Shared>) -> Result<(cpal::Stream, u32), String> {
    let (dev, cfg) = crate::audio::output_device(device).ok_or("no output device")?;
    let (c, rate) = (cfg.config(), cfg.sample_rate());
    let dsp = Dsp::new(shared.clone(), rate);
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => build::<f32>(&dev, c, dsp),
        SampleFormat::I16 => build::<i16>(&dev, c, dsp),
        SampleFormat::U16 => build::<u16>(&dev, c, dsp),
        f => Err(format!("unsupported sample format {f:?}")),
    }?;
    Ok((stream, rate))
}

// ---------- the ears

/// Level of bins `a..=b` as an AnalyserNode's byte data would give it (Blackman window, -85..-20 dB), 0..=1.
fn band_level(x: &[f32; EAR_N], a: usize, b: usize) -> f32 {
    let sum: f64 = (a..=b)
        .map(|k| {
            // Goertzel: a hundred bins a frame is not worth an FFT.
            let c = 2. * (TAU * k as f64 / EAR_N as f64).cos();
            let (mut s1, mut s2) = (0f64, 0f64);
            for &v in x {
                (s1, s2) = (v as f64 + c * s1 - s2, s1);
            }
            let mag = (s1 * s1 + s2 * s2 - c * s1 * s2).max(0.).sqrt() / EAR_N as f64;
            ((20. * (mag + 1e-12).log10() + 85.) / 65.).clamp(0., 1.)
        })
        .sum();
    (sum / (b - a + 1) as f64) as f32
}

fn blackman(x: &mut [f32; EAR_N]) {
    for (i, v) in x.iter_mut().enumerate() {
        let a = std::f32::consts::TAU * i as f32 / EAR_N as f32;
        *v *= 0.42 - 0.5 * a.cos() + 0.08 * (2. * a).cos();
    }
}

pub(crate) struct Sound {
    shared: Arc<Shared>,
    /// Tells the stream's thread to play; dropped to end it.
    play: Option<Sender<()>>,
    calm: [f32; 3],
    swell: [f32; 3],
    song: [f32; EAR_N],
    /// Seconds since `hear` was last called.
    song_age: f32,
}

impl Sound {
    /// Starts decoding on a thread and returns at once; silent until `open`. `device` is the app's chosen output name
    /// ("" = default), `volume` 0..=1.
    pub fn new(device: &str, volume: f32) -> Sound {
        let shared = Shared::new(volume);
        let (tx, rx) = mpsc::channel();
        let (s, device) = (shared.clone(), device.to_string());
        // The stream lives on this thread: opening and starting one can block for hundreds of milliseconds.
        thread::spawn(move || match open_stream(&device, &s) {
            Ok((stream, rate)) => {
                let decoding = s.clone();
                thread::spawn(move || load(&decoding, rate));
                for () in rx {
                    if let Err(e) = stream.play() {
                        eprintln!("wrapped audio: {e}");
                        s.failed.store(true, Relaxed);
                    }
                }
                // The callback is fading out.
                thread::sleep(Duration::from_millis(700));
            }
            Err(e) => {
                eprintln!("wrapped audio: {e}");
                s.failed.store(true, Relaxed);
                let _ = s.intro.set(Arc::default());
            }
        });
        Sound::on(shared, Some(tx))
    }

    /// For a page that is only drawn.
    pub fn silent() -> Sound {
        let shared = Shared::new(0.);
        let _ = shared.intro.set(Arc::default());
        Sound::on(shared, None)
    }

    fn on(shared: Arc<Shared>, play: Option<Sender<()>>) -> Sound {
        Sound { shared, play, calm: [0.; 3], swell: [0.; 3], song: [0.; EAR_N], song_age: f32::INFINITY }
    }

    /// Intro decoded (or given up on).
    pub fn ready(&self) -> bool {
        self.shared.intro.get().is_some()
    }

    /// Plays the intro `lead` seconds from now and the loop on the next bar. False when there is no output, and the
    /// picture then goes alone.
    pub fn open(&self, lead: f32) -> bool {
        let Some(play) = self.play.as_ref().filter(|_| !self.shared.failed.load(Relaxed)) else { return false };
        store_f(&self.shared.lead, lead);
        self.shared.origin.store(self.shared.now_us() + (lead.max(0.) * 1e6) as i64, Relaxed);
        self.shared.opens.fetch_add(1, Relaxed);
        play.send(()).is_ok()
    }

    /// Skips what is left of the intro: the loop starts now.
    pub fn jump(&self) {
        self.shared.jumps.fetch_add(1, Relaxed);
    }

    /// Seconds since the intro's first sample left the mixer (negative during the lead), None when nothing was opened.
    pub fn clock(&self) -> Option<f32> {
        let opened = self.shared.opens.load(Relaxed) > 0 && !self.shared.failed.load(Relaxed);
        opened.then(|| (self.shared.now_us() - self.shared.origin.load(Relaxed)) as f32 / 1e6)
    }

    pub fn mix(&self, m: Mix) {
        store_f(&self.shared.keys, m.keys);
        store_f(&self.shared.beat, m.beat);
        store_f(&self.shared.low, m.low);
        self.shared.air.store(m.air, Relaxed);
    }

    pub fn mute(&self, on: bool) {
        self.shared.muted.store(on, Relaxed);
    }

    pub fn set_volume(&self, v: f32) {
        store_f(&self.shared.volume, v.clamp(0., 1.));
    }

    /// The balloon pop.
    pub fn burst(&self) {
        self.shared.bursts.fetch_add(1, Relaxed);
    }

    /// Mono samples at 48 kHz of a song played elsewhere, heard by `ear` instead of the theme while the theme is off.
    pub fn hear(&mut self, samples: &[f32]) {
        let s = &samples[samples.len().saturating_sub(EAR_N)..];
        self.song.copy_within(s.len().., 0);
        self.song[EAR_N - s.len()..].copy_from_slice(s);
        self.song_age = 0.;
    }

    /// Kick and bass, chords, melody: how hard each is hitting right now, eased 0..=1. Call once a frame.
    pub fn ear(&mut self, dt: f32) -> [f32; 3] {
        self.song_age += dt;
        if self.shared.muted.load(Relaxed) || self.shared.closing.load(Relaxed) {
            self.swell = [0.; 3];
            return self.swell;
        }
        let theme_off = load_f(&self.shared.keys) < 0.05 && load_f(&self.shared.beat) < 0.05;
        let mut x = if theme_off && self.song_age.is_finite() {
            if self.song_age < 0.25 { self.song } else { [0.; EAR_N] }
        } else {
            let t = self.shared.tap.lock().unwrap_or_else(|e| e.into_inner());
            std::array::from_fn(|i| t.0[(t.1 + i) % EAR_N])
        };
        blackman(&mut x);
        for (j, (a, b)) in [(1, 3), (6, 26), (28, 110)].into_iter().enumerate() {
            let v = band_level(&x, a, b);
            let hit = ((v - self.calm[j]) * 4.).clamp(0., 1.);
            self.calm[j] += (v - self.calm[j]) * (1. - (-dt * 2.2).exp());
            let speed = if hit > self.swell[j] { 18. } else { 5. };
            self.swell[j] += (hit - self.swell[j]) * (1. - (-dt * speed).exp());
        }
        self.swell
    }

    /// Fades out over about .6 s and then stops the stream.
    pub fn close(&self) {
        self.shared.closing.store(true, Relaxed);
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // Dropping `play` ends the stream's thread, after the fade.
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// The real assets, decoded once for all tests. No device is opened anywhere here.
    fn assets() -> &'static (Arc<Pcm>, [Arc<Pcm>; 2]) {
        static A: OnceLock<(Arc<Pcm>, [Arc<Pcm>; 2])> = OnceLock::new();
        A.get_or_init(|| {
            let s = Shared::new(1.);
            load(&s, RATE);
            (s.intro.get().unwrap().clone(), s.loops.get().unwrap().clone())
        })
    }

    fn rig(intro: Arc<Pcm>, loops: [Arc<Pcm>; 2]) -> (Sound, Dsp) {
        let s = Shared::new(1.);
        let _ = (s.intro.set(intro), s.loops.set(loops));
        (Sound::on(s.clone(), None), Dsp::new(s, RATE))
    }

    fn real() -> (Sound, Dsp) {
        rig(assets().0.clone(), assets().1.clone())
    }

    fn sine(hz: f32) -> Arc<Pcm> {
        Arc::new((0..RATE).map(|i| [(std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin() * 0.5; 2]).collect())
    }

    /// Opened with the intro skipped and the mix already settled.
    fn playing(snd: &Sound, dsp: &mut Dsp, m: Mix) {
        snd.mix(m);
        snd.shared.opens.fetch_add(1, Relaxed);
        snd.jump();
        dsp.commands();
        (dsp.keys, dsp.beat, dsp.low, dsp.intro) = (m.keys, m.beat, m.low, 0.);
        (dsp.send, dsp.high) = if m.air { (0.55, 260.) } else { (0., 10.) };
    }

    fn render(dsp: &mut Dsp, frames: usize) -> Vec<f32> {
        let mut out = vec![0.; frames * 2];
        dsp.render(&mut out);
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn assets_decode_to_the_loop() {
        for (name, bytes) in [("keys", &include_bytes!("../../assets/wrapped/keys.m4a")[..]), ("beat", include_bytes!("../../assets/wrapped/beat.m4a"))] {
            let (x, rate) = decode(bytes).unwrap();
            let end = ((PRE_ROLL + LOOP_SECS) * rate as f64).round() as usize;
            println!("{name}: {} frames at {rate}, loop ends at {end}", x.len());
            assert!(x.len() >= end);
        }
        let (intro, [keys, beat]) = assets();
        println!("at {RATE}: intro {} keys {} beat {}", intro.len(), keys.len(), beat.len());
        assert_eq!(keys.len(), beat.len());
        assert_eq!(keys.len(), (LOOP_SECS * RATE as f64).round() as usize);
        assert!((intro.len() as f32 / RATE as f32 - 5.222).abs() < 0.01);
    }

    #[test]
    fn loop_seam_is_smooth() {
        let (snd, mut dsp) = real();
        playing(&snd, &mut dsp, Mix::FULL);
        let len = assets().1[0].len() as i64;
        dsp.t = Some(dsp.loop_at + len - 4800);
        let out = render(&mut dsp, 9600);
        let steps: Vec<f32> = out.chunks(2).map(|f| f[0]).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        let seam = steps[4796..4804].iter().fold(0f32, |m, v| m.max(*v));
        let usual = steps[2000..].iter().fold(0f32, |m, v| m.max(*v));
        println!("seam step {seam}, largest step around it {usual}");
        assert!(seam <= usual * 1.01 && usual > 0.);
    }

    #[test]
    fn off_fades_out_without_steps() {
        let (snd, mut dsp) = rig(Arc::default(), [sine(200.), sine(300.)]);
        playing(&snd, &mut dsp, Mix::FULL);
        render(&mut dsp, RATE as usize);
        let full = rms(&render(&mut dsp, 4800));
        snd.mix(Mix::OFF);
        let mut last = full;
        let mut worst = 0f32;
        for _ in 0..80 {
            let now = rms(&render(&mut dsp, 4800));
            worst = worst.max(1. - now / last);
            assert!(now <= last * 1.01);
            last = now;
        }
        println!("full {full}, after 8 s {last}, largest drop per 100 ms {worst}");
        assert!(worst < 0.15 && last < full * 0.001);
    }

    #[test]
    fn air_thins_the_low_end() {
        let level = |air| {
            let (snd, mut dsp) = rig(Arc::default(), [sine(80.), sine(80.)]);
            playing(&snd, &mut dsp, Mix { air, ..Mix::FULL });
            render(&mut dsp, RATE as usize * 2);
            rms(&render(&mut dsp, 9600))
        };
        let (full, air) = (level(false), level(true));
        println!("80 Hz: full {full}, air {air}");
        assert!(air < full * 0.5);
    }

    #[test]
    fn loop_starts_one_bar_after_the_intro() {
        let mut tick = vec![[0.; 2]; RATE as usize * 4];
        tick[0] = [1.; 2];
        let tick = Arc::new(tick);
        let (snd, mut dsp) = rig(tick.clone(), [tick.clone(), Arc::default()]);
        snd.mix(Mix::FULL);
        dsp.keys = 0.72;
        dsp.low = 20000.;
        store_f(&snd.shared.lead, 0.1);
        snd.shared.opens.fetch_add(1, Relaxed);
        let out = render(&mut dsp, RATE as usize * 3);
        let loud: Vec<usize> = out.chunks(2).enumerate().filter(|(_, f)| f[0].abs() > 0.3).map(|(i, _)| i).collect();
        assert_eq!(loud[0], 4800);
        let next = *loud.iter().find(|&&i| i > 4900).unwrap();
        assert_eq!(next - loud[0], (BAR * RATE as f32).round() as usize);
    }

    #[test]
    fn ear_follows_the_beat() {
        let (mut snd, mut dsp) = real();
        playing(&snd, &mut dsp, Mix { keys: 0., ..Mix::FULL });
        let heard: Vec<[f32; 3]> = (0..60 * 20)
            .map(|_| {
                render(&mut dsp, 800);
                snd.ear(1. / 60.)
            })
            .collect();
        for band in 0..3 {
            let v = || heard[60..].iter().map(|h| h[band]);
            let (lo, hi, mean) = (v().fold(1f32, f32::min), v().fold(0f32, f32::max), v().sum::<f32>() / v().count() as f32);
            println!("band {band}: {lo:.3}..{hi:.3}, mean {mean:.3}");
            assert!((0. ..=1.).contains(&lo) && hi <= 1.);
        }
        let kick = || heard[60..].iter().map(|h| h[0]);
        assert!(kick().fold(0f32, f32::max) > 0.5 && kick().fold(1f32, f32::min) < 0.2);
        snd.mute(true);
        assert_eq!(snd.ear(1. / 60.), [0.; 3]);
    }

    #[test]
    fn renders_far_faster_than_real_time() {
        let (snd, mut dsp) = real();
        playing(&snd, &mut dsp, Mix { air: true, ..Mix::FULL });
        let mut out = vec![0.; 1024];
        let t = Instant::now();
        for _ in 0..RATE as usize * 10 / 512 {
            dsp.render(&mut out);
        }
        println!("10 s with reverb rendered in {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}
