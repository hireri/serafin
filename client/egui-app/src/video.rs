//! Music videos: an `ffmpeg` child process decodes the daemon's video-only stream (`/video/{id}`, WebM/MP4 from YouTube's SABR) into RGBA
//! frames. A frame is shown once the audio engine's playhead reaches its timestamp, so audio stays the master clock and
//! video needs no sync of its own; while audio is paused nothing is pulled and backpressure stalls the stream.

use crate::app::App;
use eframe::egui::{self, Color32, ColorImage, Context, TextureHandle, TextureOptions};
#[cfg(not(target_os = "android"))]
use std::io::{BufRead, BufReader, Read};
#[cfg(not(target_os = "android"))]
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

/// How far behind the playhead a frame may be and still be shown; older ones are dropped.
const MAX_LATE: f32 = 0.15;
/// Seconds a stream may go without its first frame before it is reopened; a first open (fresh extraction) can take ~10.
const STALL: f64 = 20.;
/// How far past the newest decoded frame a seek may land and still be caught up by draining instead of reopening.
const AHEAD: f32 = 10.;
/// Seconds a forward seek may take to drain before the stream is reopened instead.
const CATCH_UP: f64 = 0.4;

/// A decoded frame, ready to upload, and its presentation time. `glow` is its ambient copy, made every ~0.1s while asked for.
struct Raw {
    pts: f32,
    img: ColorImage,
    glow: Option<ColorImage>,
}

/// The ffmpeg process and its frame queue; the queue is bounded, so a full one stalls ffmpeg and with it the HTTP stream.
struct Stream {
    #[cfg(not(target_os = "android"))]
    child: Child,
    /// Android: the decoder's id in [`native::SINKS`].
    #[cfg(target_os = "android")]
    id: i32,
    rx: Receiver<Raw>,
    ambient: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        #[cfg(target_os = "android")]
        native::close(self.id);
    }
}

pub struct Video {
    pub id: String,
    height: u32,
    stream: Option<Stream>,
    /// Set when the stream failed (no ffmpeg, no decoder, network); the thumbnail shows instead and it is not retried.
    error: Option<String>,
    /// The stream could not even be started (no ffmpeg, no URL); retrying is pointless.
    fatal: bool,
    /// `ctx` time the pipeline was opened; restarts wait for it to warm up.
    opened: f64,
    ended: bool,
    /// Next decoded frame, waiting for the playhead: (pts seconds, image).
    next: Option<(f32, ColorImage)>,
    /// Timestamp of the frame on screen.
    shown: Option<f32>,
    tex: Option<TextureHandle>,
    pub aspect: Option<f32>,
    /// The player's seek count this stream was opened for.
    seeks: u32,
    /// Drain deadline (`ctx` time) for a forward seek; past it the stream is reopened at the playhead.
    catch_up: Option<f64>,
    /// The fullscreen player's ambient light: a tiny copy of the playing frame as shown, the newest copy it is easing towards,
    /// and when it last eased.
    glow: Option<(TextureHandle, ColorImage, ColorImage, f64)>,
}

impl Video {
    fn open(id: &str, at: f32, now: f64, height: u32, seeks: u32) -> Video {
        let mut v = Video { id: id.to_string(), height, stream: None, error: None, fatal: false, opened: now, ended: false, next: None, shown: None, tex: None, aspect: None, seeks, catch_up: None, glow: None };
        match spawn(id, at, height) {
            Ok(st) => v.stream = Some(st),
            Err(e) => {
                eprintln!("video: {e}");
                v.error = Some(e);
                v.fatal = true;
            }
        }
        v
    }

    /// Pulls frames due at `pos` and uploads the latest; returns the texture (once one was shown) and seconds until the next frame.
    fn frame(&mut self, ctx: &Context, pos: f32, ambient: bool) -> (Option<TextureHandle>, Option<f32>) {
        let Some(st) = &self.stream else { return (self.tex.clone(), None) };
        if self.error.is_some() {
            self.stream = None;
            return (self.tex.clone(), None);
        }
        st.ambient.store(ambient, Ordering::Relaxed);
        if !ambient {
            self.glow = None;
        }
        let mut due: Option<(f32, ColorImage)> = None;
        let mut glow = None;
        let mut gone = false;
        // Bounded so catching up after a stall can't stall the UI.
        for _ in 0..256 {
            let (pts, img) = match self.next.take() {
                Some(n) => n,
                None => match st.rx.try_recv() {
                    Ok(r) => {
                        glow = r.glow.or(glow);
                        // Stale frames (a reopened stream decodes from the keyframe before the playhead) are skipped.
                        if r.pts < pos - MAX_LATE {
                            continue;
                        }
                        (r.pts, r.img)
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone = true;
                        break;
                    }
                },
            };
            if pts > pos + 0.01 {
                self.next = Some((pts, img));
                break;
            }
            if pts >= pos - MAX_LATE {
                due = Some((pts, img));
            }
        }
        let now = ctx.input(|i| i.time);
        if let Some(small) = glow.filter(|_| ambient) {
            match &mut self.glow {
                Some(g) if g.1.size == small.size => g.2 = small,
                _ => self.glow = Some((ctx.load_texture("video-glow", small.clone(), TextureOptions::LINEAR), small.clone(), small, now)),
            }
        }
        // Eased every frame towards the newest copy (made every ~0.1s), so the light crossfades continuously and cuts wash over.
        if let Some((tex, shown, target, at)) = &mut self.glow {
            let k = 1. - (-((now - *at) as f32) / 0.15).exp();
            *at = now;
            let mut changed = false;
            for (o, n) in shown.pixels.iter_mut().zip(&target.pixels) {
                let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
                let c = Color32::from_rgba_premultiplied(l(o.r(), n.r()), l(o.g(), n.g()), l(o.b(), n.b()), l(o.a(), n.a()));
                changed |= c != *o;
                *o = c;
            }
            if changed {
                tex.set(shown.clone(), TextureOptions::LINEAR);
            }
        }
        if let Some((pts, img)) = due {
            self.catch_up = None;
            self.aspect = Some(img.width() as f32 / img.height().max(1) as f32);
            self.shown = Some(pts);
            match &mut self.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("video", img, TextureOptions::LINEAR)),
            }
        }
        if gone {
            if self.shown.is_none() && self.next.is_none() {
                eprintln!("video {}: decoder ended without a frame", self.id);
                self.error = Some("decoder ended without a frame".into());
            } else {
                self.ended = true;
            }
        }
        (self.tex.clone(), self.next.as_ref().map(|(pts, _)| pts - pos))
    }

    /// The ambient copy of the playing frame, once one was made (see [`crate::gfx::ambient_image`]).
    pub fn glow(&self) -> Option<egui::TextureId> {
        self.glow.as_ref().map(|g| g.0.id())
    }

    /// Takes a seek just past the newest decoded frame by draining the stream, which is cheaper than reopening it.
    fn forward(&mut self, pos: f32, now: f64, seeks: u32) -> bool {
        let latest = self.next.as_ref().map(|n| n.0).or(self.shown);
        let ok = self.stream.is_some() && self.error.is_none() && !self.ended && latest.is_some_and(|t| pos > t && pos <= t + AHEAD);
        if ok {
            self.seeks = seeks;
            self.catch_up = Some(now + CATCH_UP);
        }
        ok
    }

    /// No frame is available for the playhead: the stream is opening, catching up after a seek, starved, or about to be reopened.
    pub fn waiting(&self, pos: f32, dur: f32) -> bool {
        !self.fatal && pos < dur - 1.5 && self.next.is_none() && self.shown.is_none_or(|s| pos - s > 0.3)
    }

    /// The stream no longer covers the playhead, or never delivered a frame (the daemon can hang a stream after its header);
    /// reopening at `pos` is cheaper than seeking a live HTTP stream.
    fn lost(&self, pos: f32, now: f64, dur: f32) -> bool {
        if self.error.is_some() || self.ended {
            // A stream that died before the song's end (network, daemon) is reopened at the playhead, after a pause so a persistent failure doesn't hammer the daemon.
            return !self.fatal && pos < dur - 1.5 && now - self.opened > if self.shown.is_some() { 2. } else { 5. };
        }
        if self.catch_up.is_some() || now - self.opened < 4. {
            return false;
        }
        if self.shown.is_none() && self.next.is_none() {
            return now - self.opened > STALL;
        }
        // Newest decoded timestamp; far behind the playhead means a forward seek, which decoding would only crawl through.
        let latest = self.next.as_ref().map(|n| n.0).or(self.shown);
        let behind = latest.is_some_and(|t| pos > t + 3.);
        let ahead = self.shown.is_some_and(|s| pos < s - 1.) || self.next.as_ref().is_some_and(|(pts, _)| *pts > pos + 3.);
        behind || ahead
    }
}

#[cfg(not(target_os = "android"))]
fn ffmpeg() -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Whether a system `ffmpeg` can be started; probed once.
pub fn available() -> bool {
    #[cfg(target_os = "android")]
    return true; // MediaCodec is part of the system
    #[cfg(not(target_os = "android"))]
    {
        static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *OK.get_or_init(|| ffmpeg().arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
    }
}

#[cfg(not(target_os = "android"))]
/// Starts ffmpeg on the daemon's stream. `-seekable 0`: the daemon has no Range support, and a demuxer that finds the source
/// seekable may try to seek it and kill the stream. `-copyts` keeps the stream's absolute timestamps. `showinfo` reports each
/// frame's pts and size on stderr, in the order the raw frames follow on stdout.
fn spawn(id: &str, at: f32, height: u32) -> Result<Stream, String> {
    let (url, token) = crate::backend::video_url(id, (at.max(0.) * 1000.) as u64, height)?;
    let mut child = ffmpeg()
        .args(["-hide_banner", "-nostdin", "-loglevel", "info", "-fflags", "nobuffer", "-probesize", "65536", "-analyzeduration", "0", "-seekable", "0", "-copyts", "-headers"])
        .arg(format!("X-Metrolist-Token: {token}\r\n"))
        .arg("-i")
        .arg(url)
        .args(["-an", "-vf", "showinfo,format=rgba", "-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start ffmpeg: {e}"))?;
    let (mut out, err) = (child.stdout.take().ok_or("no stdout")?, child.stderr.take().ok_or("no stderr")?);
    let (info_tx, info_rx) = std::sync::mpsc::channel::<(f32, usize, usize)>();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if line.contains("showinfo") && line.contains("pts_time:") {
                let field = |k: &str| line.split_whitespace().find_map(|t| t.strip_prefix(k));
                let size = field("s:").and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                let pts = field("pts_time:").and_then(|t| t.parse().ok()).unwrap_or(f32::NAN);
                if let Some((w, h)) = size {
                    let _ = info_tx.send((pts, w, h));
                }
            } else if line.contains("rror") {
                eprintln!("video ffmpeg: {line}");
            }
        }
    });
    let (tx, rx) = sync_channel(3);
    let ambient = Arc::new(AtomicBool::new(false));
    let amb = ambient.clone();
    std::thread::spawn(move || {
        let mut glow_at = f32::NEG_INFINITY;
        while let Ok((pts, w, h)) = info_rx.recv() {
            // ffmpeg's RGBA is opaque, so its bytes are already premultiplied `Color32`s: read straight into them, no conversion.
            let mut px = vec![Color32::TRANSPARENT; w * h];
            if out.read_exact(bytemuck::cast_slice_mut(&mut px)).is_err() {
                break;
            }
            if !pts.is_finite() {
                continue;
            }
            let glow = (amb.load(Ordering::Relaxed) && (pts - glow_at).abs() >= 0.1)
                .then(|| {
                    glow_at = pts;
                    crate::gfx::ambient_image(w as u32, h as u32, bytemuck::cast_slice(&px))
                })
                .flatten();
            if tx.send(Raw { pts, img: ColorImage::new([w, h], px), glow }).is_err() {
                break;
            }
        }
    });
    Ok(Stream { child, rx, ambient })
}

#[cfg(target_os = "android")]
fn spawn(id: &str, at: f32, height: u32) -> Result<Stream, String> {
    let (url, token) = crate::backend::video_url(id, (at.max(0.) * 1000.) as u64, height)?;
    let (tx, rx) = sync_channel(3);
    let ambient = Arc::new(AtomicBool::new(false));
    let sid = native::open(tx, ambient.clone());
    crate::android::video_open(sid, &url, &token);
    Ok(Stream { id: sid, rx, ambient })
}

/// The Kotlin decoder (`VideoDecoder.kt`) pushes frames in here; each stream is a sink keyed by its id.
#[cfg(target_os = "android")]
pub(crate) mod native {
    use super::*;
    use jni::objects::{JByteBuffer, JClass};
    use jni::sys::{jboolean, jint, jlong};
    use jni::JNIEnv;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicI32;
    use std::sync::mpsc::SyncSender;
    use std::sync::Mutex;

    struct Sink {
        tx: SyncSender<Raw>,
        ambient: Arc<AtomicBool>,
        glow_at: f32,
    }
    static SINKS: Mutex<Option<HashMap<i32, Sink>>> = Mutex::new(None);
    static NEXT: AtomicI32 = AtomicI32::new(1);

    pub(super) fn open(tx: SyncSender<Raw>, ambient: Arc<AtomicBool>) -> i32 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        SINKS.lock().unwrap().get_or_insert_with(HashMap::new).insert(id, Sink { tx, ambient, glow_at: f32::NEG_INFINITY });
        id
    }

    pub fn close(id: i32) {
        SINKS.lock().unwrap().as_mut().and_then(|m| m.remove(&id));
        crate::android::video_close(id);
    }

    /// YUV_420_888 to opaque pixels, BT.709 limited range (what YouTube's video is). Strides are the planes' own.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn yuv_to_rgb(w: usize, h: usize, y: &[u8], u: &[u8], v: &[u8], ys: usize, uvs: usize, uvp: usize) -> Option<Vec<Color32>> {
        if y.len() < (h - 1) * ys + w || u.len() < ((h - 1) / 2) * uvs + ((w - 1) / 2) * uvp + 1 || v.len() < ((h - 1) / 2) * uvs + ((w - 1) / 2) * uvp + 1 {
            return None;
        }
        let mut px = Vec::with_capacity(w * h);
        for j in 0..h {
            let (yr, ur, vr) = (&y[j * ys..], &u[(j / 2) * uvs..], &v[(j / 2) * uvs..]);
            for i in 0..w {
                let c = 298 * (yr[i] as i32 - 16);
                let (d, e) = (ur[(i / 2) * uvp] as i32 - 128, vr[(i / 2) * uvp] as i32 - 128);
                let q = |x: i32| ((x + 128) >> 8).clamp(0, 255) as u8;
                px.push(Color32::from_rgb(q(c + 459 * e), q(c - 55 * d - 136 * e), q(c + 541 * d)));
            }
        }
        Some(px)
    }

    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_VideoDecoder_onFrame(
        env: JNIEnv, _: JClass, id: jint, pts_us: jlong, w: jint, h: jint, y: JByteBuffer, u: JByteBuffer, v: JByteBuffer, ys: jint, uvs: jint, uvp: jint,
    ) -> jboolean {
        let (w, h, pts) = (w as usize, h as usize, pts_us as f32 / 1e6);
        // The planes are direct buffers owned by the decoder's Image, which stays open until this returns.
        let plane = |b: &JByteBuffer| -> Option<&[u8]> {
            let (p, n) = (env.get_direct_buffer_address(b).ok()?, env.get_direct_buffer_capacity(b).ok()?);
            Some(unsafe { std::slice::from_raw_parts(p, n) })
        };
        let Some(px) = (|| yuv_to_rgb(w, h, plane(&y)?, plane(&u)?, plane(&v)?, ys as usize, uvs as usize, uvp as usize))() else { return 0 };
        let (tx, make_glow) = {
            let mut g = SINKS.lock().unwrap();
            let Some(s) = g.as_mut().and_then(|m| m.get_mut(&id)) else { return 0 };
            let glow = s.ambient.load(Ordering::Relaxed) && (pts - s.glow_at).abs() >= 0.1;
            if glow {
                s.glow_at = pts;
            }
            (s.tx.clone(), glow)
        };
        let glow = make_glow.then(|| crate::gfx::ambient_image(w as u32, h as u32, bytemuck::cast_slice(&px))).flatten();
        // Blocks while the queue is full: that is the backpressure which paces the decoder to the playhead.
        tx.send(Raw { pts, img: ColorImage::new([w, h], px), glow }).is_ok() as jboolean
    }

    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_VideoDecoder_onEnd(_: JNIEnv, _: JClass, id: jint) {
        // Dropping the sink disconnects the receiver, which the UI reads as the end of the stream.
        SINKS.lock().unwrap().as_mut().and_then(|m| m.remove(&id));
    }
}

impl App {
    /// The video frame for YouTube id `want` at the current playhead, with its aspect; `None` (and the pipeline torn down)
    /// when no video is wanted, while the first frame decodes, or when the stream failed. `ambient` keeps [`Video::glow`] made.
    pub fn video_frame(&mut self, ctx: &Context, want: Option<&str>, height: u32, ambient: bool) -> Option<(TextureHandle, f32)> {
        let Some(id) = want else {
            self.video = None;
            return None;
        };
        let (pos, now, seeks, dur) = (self.pl.heard(), ctx.input(|i| i.time), self.pl.seeks, self.pl.dur());
        let drain = self.video.as_mut().is_some_and(|v| v.id == id && v.height == height && v.seeks != seeks && v.forward(pos, now, seeks));
        let reopen = !drain && self.video.as_ref().is_none_or(|v| v.id != id || v.height != height || v.seeks != seeks || v.lost(pos, now, dur) || v.catch_up.is_some_and(|d| now > d));
        if reopen {
            let mut v = Video::open(id, pos, now, height, seeks);
            // Keep the last frame on screen until the new stream catches up.
            if let Some(old) = self.video.as_ref().filter(|old| old.id == id) {
                v.tex = old.tex.clone();
                v.aspect = old.aspect;
            }
            self.video = Some(v);
        }
        let v = self.video.as_mut()?;
        let (tex, wait) = v.frame(ctx, pos, ambient);
        if v.catch_up.is_some() {
            ctx.request_repaint();
        } else if self.pl.playing && v.error.is_none() {
            ctx.request_repaint_after(Duration::from_secs_f32(wait.unwrap_or(0.04).clamp(0.005, 0.1)));
        }
        if let Some(a) = v.aspect.filter(|_| tex.is_some()) {
            ctx.data_mut(|d| d.insert_temp(crate::gfx::vratio_id(id), a));
        }
        tex.zip(v.aspect)
    }

    /// Single source of truth for whether the current song should play video.
    /// Keeps an already-active video running regardless of decoded aspect (e.g. square videos).
    pub(crate) fn song_has_video(&self, ctx: &Context) -> bool {
        let Some(s) = self.pl.song() else { return false };
        if !self.video_on || s.vid().is_empty() || !self.sources.can("yt", "video") {
            return false;
        }
        if self.video.as_ref().is_some_and(|v| v.id == s.vid()) {
            return true;
        }
        s.thumbnail
            .as_deref()
            .and_then(|u| crate::gfx::cover_aspect(ctx, u, eframe::egui::vec2(800., 800.)).or_else(|| crate::gfx::cover_aspect(ctx, u, eframe::egui::vec2(64., 64.))))
            .is_some_and(|a| a > 1.2)
    }

    /// Active video frame `(tex, aspect, alpha)` with ONE shared fade across mini pill, tablet card, vertical, and landscape players,
    /// so transitioning between surfaces never resets the fade or flashes the thumbnail.
    pub(crate) fn active_video(&mut self, ctx: &Context, show: bool, ambient: bool) -> Option<(TextureHandle, f32, f32)> {
        let want = (show && self.song_has_video(ctx)).then(|| self.pl.song().map(|s| s.vid().to_string())).flatten().filter(|v| !v.is_empty());
        let frame = self.video_frame(ctx, want.as_deref(), self.video_h, ambient);
        let id = eframe::egui::Id::NULL.with("active-video-vf");
        let vf = crate::gfx::Calm::calm_bool_ease(ctx, id, frame.is_some(), crate::player::ART_FADE, crate::player::ease_in_out);
        frame.filter(|_| vf > 0.).map(|(tex, a)| (tex, a, vf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the daemon and network; run with --ignored"]
    fn live_video_decodes_from_start_point() {
        let st = spawn("dQw4w9WgXcQ", 30., 480).expect("spawn");
        let r = st.rx.recv_timeout(Duration::from_secs(40)).expect("no frame within 40s");
        drop(st);
        crate::backend::stop();
        // Streams start at the keyframe before the requested time, with absolute timestamps.
        assert!((20. ..=30.5).contains(&r.pts), "pts {}", r.pts);
        let [w, h] = r.img.size;
        assert!(w > h && h >= 240, "{w}x{h}");
    }
}
