//! Music videos: an `ffmpeg` child process decodes the daemon's video-only stream (`/video/{id}`, WebM/MP4 from YouTube's SABR) into
//! YUV420p frames on desktop (uploaded through an orphaned PBO and converted in a shader) and RGBA frames via MediaCodec on Android.
//! A frame is shown once the audio engine's playhead reaches its timestamp, so audio stays the master clock and
//! video needs no sync of its own; while audio is paused nothing is pulled and backpressure stalls the stream.

use crate::app::App;
use eframe::egui::{self, Color32, ColorImage, Context, TextureHandle, TextureOptions};
#[cfg(not(target_os = "android"))]
use egui_glow::{self, glow, glow::HasContext};
#[cfg(not(target_os = "android"))]
use std::io::{BufRead, BufReader, Read};
#[cfg(not(target_os = "android"))]
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
#[cfg(not(target_os = "android"))]
use std::sync::Mutex;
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
#[cfg(not(target_os = "android"))]
struct Raw {
    pts: f32,
    w: usize,
    h: usize,
    yuv: Vec<u8>,
    glow: Option<ColorImage>,
}

#[cfg(target_os = "android")]
struct Raw {
    pts: f32,
    img: ColorImage,
    glow: Option<ColorImage>,
}

#[cfg(not(target_os = "android"))]
type YuvPool = Arc<Mutex<Vec<Vec<u8>>>>;

#[cfg(not(target_os = "android"))]
fn pool_take(pool: &YuvPool, len: usize) -> Vec<u8> {
    if let Some(mut buf) = pool.lock().unwrap().pop() {
        if buf.len() != len {
            buf.resize(len, 0);
        }
        return buf;
    }
    vec![0u8; len]
}

#[cfg(not(target_os = "android"))]
fn pool_put(pool: &YuvPool, buf: Vec<u8>) {
    if buf.capacity() == 0 {
        return;
    }
    let mut g = pool.lock().unwrap();
    if g.len() < 4 {
        g.push(buf);
    }
}

#[cfg(not(target_os = "android"))]
const YUV_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_size;
uniform sampler2D u_y;
uniform sampler2D u_u;
uniform sampler2D u_v;
void main() {
    vec2 uv = gl_FragCoord.xy / u_size;
    float y = (texture(u_y, uv).r * 255.0 - 16.0) * (298.0 / 256.0);
    float d = texture(u_u, uv).r * 255.0 - 128.0;
    float e = texture(u_v, uv).r * 255.0 - 128.0;
    vec3 rgb = vec3(
        y + (459.0 / 256.0) * e,
        y - (55.0 / 256.0) * d - (136.0 / 256.0) * e,
        y + (541.0 / 256.0) * d
    ) / 255.0;
    o = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

#[cfg(not(target_os = "android"))]
const GLOW_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_size;
uniform sampler2D u_tex;
void main() {
    o = texture(u_tex, gl_FragCoord.xy / u_size);
}
"#;

#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct VideoGl {
    yuv_prog: Option<crate::glass::Prog>,
    glow_prog: Option<crate::glass::Prog>,
    fbo: Option<glow::Framebuffer>,
    pbo: Option<glow::Buffer>,
    tex_y: Option<glow::Texture>,
    tex_u: Option<glow::Texture>,
    tex_v: Option<glow::Texture>,
    yuv_size: [usize; 2],
    glow_target: Option<glow::Texture>,
    glow_size: [usize; 2],
    failed_yuv: bool,
    failed_glow: bool,
}

#[cfg(not(target_os = "android"))]
type SharedGl = Arc<Mutex<VideoGl>>;

#[cfg(not(target_os = "android"))]
fn shared_gl(ctx: &Context) -> SharedGl {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<SharedGl>(egui::Id::NULL.with("video-gl"), Default::default).clone())
}

#[cfg(not(target_os = "android"))]
unsafe fn make_plane_tex(gl: &glow::Context, internal: i32, fmt: u32, w: usize, h: usize) -> Result<glow::Texture, String> {
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    gl.tex_image_2d(glow::TEXTURE_2D, 0, internal, w as i32, h as i32, 0, fmt, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
    Ok(tex)
}

#[cfg(not(target_os = "android"))]
struct PendingYuv {
    tex_id: egui::TextureId,
    w: usize,
    h: usize,
    yuv: Vec<u8>,
    pool: YuvPool,
}

#[cfg(not(target_os = "android"))]
struct PendingGlow {
    tex_id: egui::TextureId,
    size: [usize; 2],
    target: Option<ColorImage>,
    k: f32,
}

#[cfg(not(target_os = "android"))]
impl VideoGl {
    unsafe fn ensure_fbo(&mut self, gl: &glow::Context) -> Option<glow::Framebuffer> {
        if self.fbo.is_none() {
            self.fbo = gl.create_framebuffer().ok();
        }
        self.fbo
    }

    unsafe fn upload_yuv(&mut self, gl: &glow::Context, dst_tex: glow::Texture, w: usize, h: usize, yuv: &[u8]) {
        if self.failed_yuv {
            return;
        }
        if self.yuv_prog.is_none() {
            match crate::glass::build(gl, YUV_FRAG, &["u_size", "u_y", "u_u", "u_v"]) {
                Ok(p) => self.yuv_prog = Some(p),
                Err(e) => {
                    eprintln!("video yuv shader: {e}");
                    self.failed_yuv = true;
                    return;
                }
            }
        }
        let Some(fbo) = self.ensure_fbo(gl) else { return };
        let y_len = w * h;
        let (uv_w, uv_h) = (w.div_ceil(2), h.div_ceil(2));
        let uv_len = uv_w * uv_h;
        let total = y_len + 2 * uv_len;
        if yuv.len() < total {
            return;
        }

        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);

        if self.yuv_size != [w, h] || self.tex_y.is_none() || self.tex_u.is_none() || self.tex_v.is_none() {
            for t in [self.tex_y.take(), self.tex_u.take(), self.tex_v.take()].into_iter().flatten() {
                gl.delete_texture(t);
            }
            let (Ok(ty), Ok(tu), Ok(tv)) = (
                make_plane_tex(gl, glow::R8 as i32, glow::RED, w, h),
                make_plane_tex(gl, glow::R8 as i32, glow::RED, uv_w, uv_h),
                make_plane_tex(gl, glow::R8 as i32, glow::RED, uv_w, uv_h),
            ) else {
                self.yuv_size = [0, 0];
                return;
            };
            self.tex_y = Some(ty);
            self.tex_u = Some(tu);
            self.tex_v = Some(tv);
            self.yuv_size = [w, h];
        }
        let (Some(ty), Some(tu), Some(tv)) = (self.tex_y, self.tex_u, self.tex_v) else { return };

        if self.pbo.is_none() {
            self.pbo = gl.create_buffer().ok();
        }
        let mut via_pbo = false;
        if let Some(pbo) = self.pbo {
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(pbo));
            gl.buffer_data_size(glow::PIXEL_UNPACK_BUFFER, total as i32, glow::STREAM_DRAW);
            let p = gl.map_buffer_range(glow::PIXEL_UNPACK_BUFFER, 0, total as i32, glow::MAP_WRITE_BIT | glow::MAP_INVALIDATE_BUFFER_BIT);
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(yuv.as_ptr(), p, total);
                gl.unmap_buffer(glow::PIXEL_UNPACK_BUFFER);
                gl.bind_texture(glow::TEXTURE_2D, Some(ty));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w as i32, h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::BufferOffset(0));
                gl.bind_texture(glow::TEXTURE_2D, Some(tu));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, uv_w as i32, uv_h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::BufferOffset(y_len as u32));
                gl.bind_texture(glow::TEXTURE_2D, Some(tv));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, uv_w as i32, uv_h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::BufferOffset((y_len + uv_len) as u32));
                via_pbo = true;
            }
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        }
        if !via_pbo {
            gl.bind_texture(glow::TEXTURE_2D, Some(ty));
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w as i32, h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&yuv[..y_len])));
            gl.bind_texture(glow::TEXTURE_2D, Some(tu));
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, uv_w as i32, uv_h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&yuv[y_len..y_len + uv_len])));
            gl.bind_texture(glow::TEXTURE_2D, Some(tv));
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, uv_w as i32, uv_h as i32, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&yuv[y_len + uv_len..total])));
        }

        let Some((prog, vao, locs)) = self.yuv_prog.as_ref() else { return };
        gl.disable(glow::BLEND);
        gl.disable(glow::SCISSOR_TEST);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(dst_tex), 0);
        gl.viewport(0, 0, w as i32, h as i32);
        gl.use_program(Some(*prog));
        gl.bind_vertex_array(Some(*vao));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(ty));
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, Some(tu));
        gl.active_texture(glow::TEXTURE2);
        gl.bind_texture(glow::TEXTURE_2D, Some(tv));
        gl.uniform_2_f32(locs[0].as_ref(), w as f32, h as f32);
        gl.uniform_1_i32(locs[1].as_ref(), 0);
        gl.uniform_1_i32(locs[2].as_ref(), 1);
        gl.uniform_1_i32(locs[3].as_ref(), 2);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
    }

    unsafe fn ease_glow(&mut self, gl: &glow::Context, dst_tex: Option<glow::Texture>, size: [usize; 2], target: Option<&ColorImage>, k: f32) {
        if self.failed_glow {
            return;
        }
        let [tw, th] = size;
        if tw == 0 || th == 0 {
            return;
        }
        if let Some(img) = target {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            if self.glow_size != [tw, th] || self.glow_target.is_none() {
                if let Some(old) = self.glow_target.take() {
                    gl.delete_texture(old);
                }
                let Ok(tex) = make_plane_tex(gl, glow::RGBA8 as i32, glow::RGBA, tw, th) else {
                    self.glow_size = [0, 0];
                    return;
                };
                self.glow_target = Some(tex);
                self.glow_size = [tw, th];
            }
            if let Some(gt) = self.glow_target {
                gl.bind_texture(glow::TEXTURE_2D, Some(gt));
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    tw as i32,
                    th as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&img.pixels))),
                );
            }
        }
        if k <= 0.0 {
            return;
        }
        let (Some(dst), Some(src)) = (dst_tex, self.glow_target) else { return };
        if self.glow_prog.is_none() {
            match crate::glass::build(gl, GLOW_FRAG, &["u_size", "u_tex"]) {
                Ok(p) => self.glow_prog = Some(p),
                Err(e) => {
                    eprintln!("video glow shader: {e}");
                    self.failed_glow = true;
                    return;
                }
            }
        }
        let Some(fbo) = self.ensure_fbo(gl) else { return };
        let Some((prog, vao, locs)) = self.glow_prog.as_ref() else { return };
        gl.disable(glow::SCISSOR_TEST);
        gl.enable(glow::BLEND);
        gl.blend_equation(glow::FUNC_ADD);
        gl.blend_color(0.0, 0.0, 0.0, k.clamp(0.0, 1.0));
        gl.blend_func(glow::CONSTANT_ALPHA, glow::ONE_MINUS_CONSTANT_ALPHA);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(dst), 0);
        gl.viewport(0, 0, tw as i32, th as i32);
        gl.use_program(Some(*prog));
        gl.bind_vertex_array(Some(*vao));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(src));
        gl.uniform_2_f32(locs[0].as_ref(), tw as f32, th as f32);
        gl.uniform_1_i32(locs[1].as_ref(), 0);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
    }
}

#[cfg(not(target_os = "android"))]
fn schedule_gl(painter: &egui::Painter, yuv: Option<PendingYuv>, glow: Option<PendingGlow>) {
    if yuv.is_none() && glow.is_none() {
        return;
    }
    let ctx = painter.ctx();
    let sh = shared_gl(ctx);
    let vp = ctx.viewport_rect();
    let clipped = painter.clip_rect().intersect(vp);
    let rect = if clipped.is_positive() { clipped } else { vp };
    let payload = Arc::new(Mutex::new((yuv, glow)));
    let cb = egui_glow::CallbackFn::new(move |_info, gp| {
        let (yuv, glow) = {
            let mut g = payload.lock().unwrap();
            (g.0.take(), g.1.take())
        };
        if yuv.is_none() && glow.is_none() {
            return;
        }
        let gl = gp.gl();
        let mut st = sh.lock().unwrap();
        unsafe {
            let prev_fbo = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
            let mut prev_vp = [0i32; 4];
            let mut prev_sc = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
            gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut prev_sc);
            let prev_scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let prev_blend = gl.is_enabled(glow::BLEND);

            if let Some(p) = yuv {
                if let Some(dst) = gp.texture(p.tex_id) {
                    st.upload_yuv(gl, dst, p.w, p.h, &p.yuv);
                }
                pool_put(&p.pool, p.yuv);
            }
            if let Some(g) = glow {
                st.ease_glow(gl, gp.texture(g.tex_id), g.size, g.target.as_ref(), g.k);
            }

            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
            gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
            gl.scissor(prev_sc[0], prev_sc[1], prev_sc[2], prev_sc[3]);
            if prev_scissor {
                gl.enable(glow::SCISSOR_TEST);
            } else {
                gl.disable(glow::SCISSOR_TEST);
            }
            if prev_blend {
                gl.enable(glow::BLEND);
            } else {
                gl.disable(glow::BLEND);
            }
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

/// The ffmpeg process and its frame queue; the queue is bounded, so a full one stalls ffmpeg and with it the HTTP stream.
struct Stream {
    #[cfg(not(target_os = "android"))]
    child: Child,
    #[cfg(not(target_os = "android"))]
    pool: YuvPool,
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
    /// Next decoded frame, waiting for the playhead.
    #[cfg(not(target_os = "android"))]
    next: Option<(f32, usize, usize, Vec<u8>)>,
    #[cfg(target_os = "android")]
    next: Option<(f32, ColorImage)>,
    /// Timestamp of the frame on screen.
    shown: Option<f32>,
    tex: Option<TextureHandle>,
    pub aspect: Option<f32>,
    /// The player's seek count this stream was opened for.
    seeks: u32,
    /// Drain deadline (`ctx` time) for a forward seek; past it the stream is reopened at the playhead.
    catch_up: Option<f64>,
    /// The fullscreen player's ambient light: eased on GPU on desktop `(tex, size, last_at)`, on CPU on Android.
    #[cfg(not(target_os = "android"))]
    glow: Option<(TextureHandle, [usize; 2], f64)>,
    #[cfg(target_os = "android")]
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
    #[cfg(not(target_os = "android"))]
    fn frame(&mut self, painter: &egui::Painter, pos: f32, ambient: bool) -> (Option<TextureHandle>, Option<f32>) {
        let ctx = painter.ctx();
        let Some(st) = &self.stream else { return (self.tex.clone(), None) };
        if self.error.is_some() {
            self.stream = None;
            return (self.tex.clone(), None);
        }
        st.ambient.store(ambient, Ordering::Relaxed);
        if !ambient {
            self.glow = None;
        }
        let mut due: Option<(f32, usize, usize, Vec<u8>)> = None;
        let mut glow = None;
        let mut gone = false;
        // Bounded so catching up after a stall can't stall the UI.
        for _ in 0..256 {
            let (pts, w, h, yuv) = match self.next.take() {
                Some(n) => n,
                None => match st.rx.try_recv() {
                    Ok(r) => {
                        glow = r.glow.or(glow);
                        // Stale frames (a reopened stream decodes from the keyframe before the playhead) are skipped.
                        if r.pts < pos - MAX_LATE {
                            pool_put(&st.pool, r.yuv);
                            continue;
                        }
                        (r.pts, r.w, r.h, r.yuv)
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone = true;
                        break;
                    }
                },
            };
            if pts > pos + 0.01 {
                self.next = Some((pts, w, h, yuv));
                break;
            }
            if pts >= pos - MAX_LATE {
                if let Some((_, _, _, old)) = due.replace((pts, w, h, yuv)) {
                    pool_put(&st.pool, old);
                }
            } else {
                pool_put(&st.pool, yuv);
            }
        }
        let now = ctx.input(|i| i.time);
        let mut pending_glow_img = None;
        if let Some(small) = glow.filter(|_| ambient) {
            match &mut self.glow {
                Some(g) if g.1 == small.size => pending_glow_img = Some(small),
                _ => {
                    self.glow = Some((ctx.load_texture("video-glow", small.clone(), TextureOptions::LINEAR), small.size, now));
                    pending_glow_img = Some(small);
                }
            }
        }
        // Eased every frame on GPU via CONSTANT_ALPHA blending towards the newest target (made every ~0.1s).
        let mut pending_glow = None;
        if let Some((tex, size, at)) = &mut self.glow {
            let k = 1. - (-((now - *at) as f32) / 0.15).exp();
            *at = now;
            if pending_glow_img.is_some() || k > 0.0 {
                pending_glow = Some(PendingGlow { tex_id: tex.id(), size: *size, target: pending_glow_img, k });
            }
        }
        let mut pending_yuv = None;
        if let Some((pts, w, h, yuv)) = due {
            self.catch_up = None;
            self.aspect = Some(w as f32 / h.max(1) as f32);
            self.shown = Some(pts);
            if self.tex.as_ref().is_none_or(|t| t.size() != [w, h]) {
                self.tex = Some(ctx.load_texture("video", ColorImage::filled([w, h], Color32::BLACK), TextureOptions::LINEAR));
            }
            if let Some(t) = &self.tex {
                pending_yuv = Some(PendingYuv { tex_id: t.id(), w, h, yuv, pool: st.pool.clone() });
            } else {
                pool_put(&st.pool, yuv);
            }
        }
        schedule_gl(painter, pending_yuv, pending_glow);
        if gone {
            if self.shown.is_none() && self.next.is_none() {
                eprintln!("video {}: decoder ended without a frame", self.id);
                self.error = Some("decoder ended without a frame".into());
            } else {
                self.ended = true;
            }
        }
        (self.tex.clone(), self.next.as_ref().map(|(pts, ..)| pts - pos))
    }

    /// Pulls frames due at `pos` and uploads the latest; returns the texture (once one was shown) and seconds until the next frame.
    #[cfg(target_os = "android")]
    fn frame(&mut self, painter: &egui::Painter, pos: f32, ambient: bool) -> (Option<TextureHandle>, Option<f32>) {
        let ctx = painter.ctx();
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
                _ => {
                    self.glow = Some((ctx.load_texture("video-glow", small.clone(), TextureOptions::LINEAR), small.clone(), small, now));
                }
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
        let ahead = self.shown.is_some_and(|s| pos < s - 1.) || self.next.as_ref().is_some_and(|n| n.0 > pos + 3.);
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
        .args(["-an", "-vf", "showinfo,format=yuv420p", "-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"])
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
    let pool: YuvPool = Arc::new(Mutex::new(Vec::with_capacity(4)));
    let thread_pool = pool.clone();
    std::thread::spawn(move || {
        let mut glow_at = f32::NEG_INFINITY;
        while let Ok((pts, w, h)) = info_rx.recv() {
            let y_len = w * h;
            let total = y_len + 2 * w.div_ceil(2) * h.div_ceil(2);
            let mut yuv = pool_take(&thread_pool, total);
            if out.read_exact(&mut yuv).is_err() {
                pool_put(&thread_pool, yuv);
                break;
            }
            if !pts.is_finite() {
                pool_put(&thread_pool, yuv);
                continue;
            }
            let glow = (amb.load(Ordering::Relaxed) && (pts - glow_at).abs() >= 0.1)
                .then(|| {
                    glow_at = pts;
                    crate::gfx::ambient_image_yuv420(w as u32, h as u32, &yuv)
                })
                .flatten();
            if tx.send(Raw { pts, w, h, yuv, glow }).is_err() {
                break;
            }
        }
    });
    Ok(Stream { child, pool, rx, ambient })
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

#[cfg(any(target_os = "android", test))]
#[inline(always)]
fn yuv_chroma_terms(u: u8, v: u8) -> (i32, i32, i32) {
    let d = u as i32 - 128;
    let e = v as i32 - 128;
    (459 * e + 128, -55 * d - 136 * e + 128, 541 * d + 128)
}

#[cfg(any(target_os = "android", test))]
#[inline(always)]
fn yuv_apply(y: u8, cr: i32, cg: i32, cb: i32) -> Color32 {
    let c = 298 * (y as i32 - 16);
    Color32::from_rgb(
        ((c + cr) >> 8).clamp(0, 255) as u8,
        ((c + cg) >> 8).clamp(0, 255) as u8,
        ((c + cb) >> 8).clamp(0, 255) as u8,
    )
}

#[cfg(all(any(target_os = "android", test), target_arch = "aarch64"))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn neon_emit_16(
    dst: *mut u8,
    y_ptr: *const u8,
    cr0: std::arch::aarch64::int32x4_t,
    cr1: std::arch::aarch64::int32x4_t,
    cr2: std::arch::aarch64::int32x4_t,
    cr3: std::arch::aarch64::int32x4_t,
    cg0: std::arch::aarch64::int32x4_t,
    cg1: std::arch::aarch64::int32x4_t,
    cg2: std::arch::aarch64::int32x4_t,
    cg3: std::arch::aarch64::int32x4_t,
    cb0: std::arch::aarch64::int32x4_t,
    cb1: std::arch::aarch64::int32x4_t,
    cb2: std::arch::aarch64::int32x4_t,
    cb3: std::arch::aarch64::int32x4_t,
) {
    use std::arch::aarch64::*;
    let k298 = vdup_n_s16(298);
    let k16 = vdup_n_u8(16);
    let a255 = vdupq_n_u8(255);

    let y = vld1q_u8(y_ptr);
    let y_lo = vreinterpretq_s16_u16(vsubl_u8(vget_low_u8(y), k16));
    let y_hi = vreinterpretq_s16_u16(vsubl_u8(vget_high_u8(y), k16));

    let c0 = vmull_s16(vget_low_s16(y_lo), k298);
    let c1 = vmull_s16(vget_high_s16(y_lo), k298);
    let c2 = vmull_s16(vget_low_s16(y_hi), k298);
    let c3 = vmull_s16(vget_high_s16(y_hi), k298);

    let r0 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c0, cr0), 8));
    let r1 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c1, cr1), 8));
    let r2 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c2, cr2), 8));
    let r3 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c3, cr3), 8));

    let g0 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c0, cg0), 8));
    let g1 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c1, cg1), 8));
    let g2 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c2, cg2), 8));
    let g3 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c3, cg3), 8));

    let b0 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c0, cb0), 8));
    let b1 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c1, cb1), 8));
    let b2 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c2, cb2), 8));
    let b3 = vqmovun_s32(vshrq_n_s32(vaddq_s32(c3, cb3), 8));

    let r = vcombine_u8(vqmovn_u16(vcombine_u16(r0, r1)), vqmovn_u16(vcombine_u16(r2, r3)));
    let g = vcombine_u8(vqmovn_u16(vcombine_u16(g0, g1)), vqmovn_u16(vcombine_u16(g2, g3)));
    let b = vcombine_u8(vqmovn_u16(vcombine_u16(b0, b1)), vqmovn_u16(vcombine_u16(b2, b3)));

    vst4q_u8(dst, uint8x16x4_t(r, g, b, a255));
}

/// YUV_420_888 to opaque pixels, BT.709 limited range (what YouTube's video is). Strides are the planes' own.
#[cfg(any(target_os = "android", test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yuv_to_rgb(w: usize, h: usize, y: &[u8], u: &[u8], v: &[u8], ys: usize, uvs: usize, uvp: usize) -> Option<Vec<Color32>> {
    if w == 0 || h == 0 {
        return Some(Vec::new());
    }
    let need_y = (h - 1) * ys + w;
    let need_uv = ((h - 1) / 2) * uvs + ((w - 1) / 2) * uvp + 1;
    if y.len() < need_y || u.len() < need_uv || v.len() < need_uv {
        return None;
    }
    let mut px = vec![Color32::TRANSPARENT; w * h];
    let mut j = 0;
    while j + 1 < h {
        let (yr0, yr1) = (&y[j * ys..j * ys + w], &y[(j + 1) * ys..(j + 1) * ys + w]);
        let (ur, vr) = (&u[(j / 2) * uvs..], &v[(j / 2) * uvs..]);
        let (row0, rest) = px[j * w..(j + 2) * w].split_at_mut(w);
        let row1 = &mut rest[..w];
        let mut x = 0;
        #[cfg(target_arch = "aarch64")]
        if uvp == 1 || uvp == 2 {
            use std::arch::aarch64::*;
            while x + 16 <= w {
                let uv_off = (x / 2) * uvp;
                let ok = if uvp == 1 { uv_off + 8 <= ur.len() && uv_off + 8 <= vr.len() } else { uv_off + 16 <= ur.len() && uv_off + 16 <= vr.len() };
                if !ok {
                    break;
                }
                unsafe {
                    let (u_raw, v_raw) = if uvp == 1 {
                        (vld1_u8(ur.as_ptr().add(uv_off)), vld1_u8(vr.as_ptr().add(uv_off)))
                    } else {
                        (vld2_u8(ur.as_ptr().add(uv_off)).0, vld2_u8(vr.as_ptr().add(uv_off)).0)
                    };
                    let k128_u8 = vdup_n_u8(128);
                    let k128_s32 = vdupq_n_s32(128);
                    let d = vreinterpretq_s16_u16(vsubl_u8(u_raw, k128_u8));
                    let e = vreinterpretq_s16_u16(vsubl_u8(v_raw, k128_u8));
                    let (d_lo, d_hi) = (vget_low_s16(d), vget_high_s16(d));
                    let (e_lo, e_hi) = (vget_low_s16(e), vget_high_s16(e));

                    let cr_lo = vmlal_s16(k128_s32, e_lo, vdup_n_s16(459));
                    let cr_hi = vmlal_s16(k128_s32, e_hi, vdup_n_s16(459));
                    let cg_lo = vmlal_s16(vmlal_s16(k128_s32, d_lo, vdup_n_s16(-55)), e_lo, vdup_n_s16(-136));
                    let cg_hi = vmlal_s16(vmlal_s16(k128_s32, d_hi, vdup_n_s16(-55)), e_hi, vdup_n_s16(-136));
                    let cb_lo = vmlal_s16(k128_s32, d_lo, vdup_n_s16(541));
                    let cb_hi = vmlal_s16(k128_s32, d_hi, vdup_n_s16(541));

                    let cr_01 = vzipq_s32(cr_lo, cr_lo);
                    let cr_23 = vzipq_s32(cr_hi, cr_hi);
                    let cg_01 = vzipq_s32(cg_lo, cg_lo);
                    let cg_23 = vzipq_s32(cg_hi, cg_hi);
                    let cb_01 = vzipq_s32(cb_lo, cb_lo);
                    let cb_23 = vzipq_s32(cb_hi, cb_hi);

                    neon_emit_16(
                        row0.as_mut_ptr().add(x) as *mut u8,
                        yr0.as_ptr().add(x),
                        cr_01.0, cr_01.1, cr_23.0, cr_23.1,
                        cg_01.0, cg_01.1, cg_23.0, cg_23.1,
                        cb_01.0, cb_01.1, cb_23.0, cb_23.1,
                    );
                    neon_emit_16(
                        row1.as_mut_ptr().add(x) as *mut u8,
                        yr1.as_ptr().add(x),
                        cr_01.0, cr_01.1, cr_23.0, cr_23.1,
                        cg_01.0, cg_01.1, cg_23.0, cg_23.1,
                        cb_01.0, cb_01.1, cb_23.0, cb_23.1,
                    );
                }
                x += 16;
            }
        }
        while x + 1 < w {
            let uv_off = (x / 2) * uvp;
            let (cr, cg, cb) = yuv_chroma_terms(ur[uv_off], vr[uv_off]);
            row0[x] = yuv_apply(yr0[x], cr, cg, cb);
            row0[x + 1] = yuv_apply(yr0[x + 1], cr, cg, cb);
            row1[x] = yuv_apply(yr1[x], cr, cg, cb);
            row1[x + 1] = yuv_apply(yr1[x + 1], cr, cg, cb);
            x += 2;
        }
        if x < w {
            let uv_off = (x / 2) * uvp;
            let (cr, cg, cb) = yuv_chroma_terms(ur[uv_off], vr[uv_off]);
            row0[x] = yuv_apply(yr0[x], cr, cg, cb);
            row1[x] = yuv_apply(yr1[x], cr, cg, cb);
        }
        j += 2;
    }
    if j < h {
        let yr = &y[j * ys..j * ys + w];
        let (ur, vr) = (&u[(j / 2) * uvs..], &v[(j / 2) * uvs..]);
        let row = &mut px[j * w..(j + 1) * w];
        let mut x = 0;
        while x + 1 < w {
            let uv_off = (x / 2) * uvp;
            let (cr, cg, cb) = yuv_chroma_terms(ur[uv_off], vr[uv_off]);
            row[x] = yuv_apply(yr[x], cr, cg, cb);
            row[x + 1] = yuv_apply(yr[x + 1], cr, cg, cb);
            x += 2;
        }
        if x < w {
            let uv_off = (x / 2) * uvp;
            let (cr, cg, cb) = yuv_chroma_terms(ur[uv_off], vr[uv_off]);
            row[x] = yuv_apply(yr[x], cr, cg, cb);
        }
    }
    Some(px)
}

/// The Kotlin decoder (`VideoDecoder.kt`) pushes frames in here; each stream is a sink keyed by its id.
#[cfg(target_os = "android")]
pub(crate) mod native {
    use super::*;
    pub(crate) use super::yuv_to_rgb;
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
    pub fn video_frame(&mut self, painter: &egui::Painter, want: Option<&str>, height: u32, ambient: bool) -> Option<(TextureHandle, f32)> {
        let ctx = painter.ctx().clone();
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
        let (tex, wait) = v.frame(painter, pos, ambient);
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
    pub(crate) fn active_video(&mut self, painter: &egui::Painter, show: bool, ambient: bool) -> Option<(TextureHandle, f32, f32)> {
        let ctx = painter.ctx().clone();
        let want = (show && self.song_has_video(&ctx)).then(|| self.pl.song().map(|s| s.vid().to_string())).flatten().filter(|v| !v.is_empty());
        let frame = self.video_frame(painter, want.as_deref(), self.video_h, ambient);
        let id = eframe::egui::Id::NULL.with("active-video-vf");
        let vf = crate::gfx::Calm::calm_bool_ease(&ctx, id, frame.is_some(), crate::player::ART_FADE, crate::player::ease_in_out);
        frame.filter(|_| vf > 0.).map(|(tex, a)| (tex, a, vf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuv_to_rgb_bit_exact() {
        fn scalar_ref(w: usize, h: usize, y: &[u8], u: &[u8], v: &[u8], ys: usize, uvs: usize, uvp: usize) -> Vec<Color32> {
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
            px
        }

        const EDGES: [u8; 10] = [0, 1, 15, 16, 127, 128, 235, 240, 254, 255];
        for (w, h, y_pad, uv_pad, uvp) in [
            (17, 13, 0, 0, 1),
            (17, 13, 5, 3, 2),
            (33, 19, 7, 4, 1),
            (33, 19, 7, 4, 2),
            (64, 32, 0, 0, 1),
            (64, 32, 16, 8, 2),
            (16, 2, 0, 0, 2),
            (1, 1, 0, 0, 1),
        ] {
            let ys = w + y_pad;
            let cw = (w - 1) / 2 + 1;
            let ch = (h - 1) / 2 + 1;
            let uvs = cw * uvp + uv_pad;
            let mut y = vec![0xA5u8; (h - 1) * ys + w];
            let mut u = vec![0x5Au8; (ch - 1) * uvs + ((w - 1) / 2) * uvp + 1];
            let mut v = vec![0x3Cu8; (ch - 1) * uvs + ((w - 1) / 2) * uvp + 1];
            for j in 0..h {
                for i in 0..w {
                    y[j * ys + i] = if (i + j) % 3 == 0 { EDGES[(i * 7 + j * 3) % EDGES.len()] } else { ((i * 31 + j * 17) & 0xFF) as u8 };
                }
            }
            for j in 0..ch {
                for i in 0..cw {
                    let idx = j * uvs + i * uvp;
                    u[idx] = if (i + j) % 2 == 0 { EDGES[(i * 5 + j * 11) % EDGES.len()] } else { ((i * 23 + j * 41) & 0xFF) as u8 };
                    v[idx] = if (i * 3 + j) % 2 == 0 { EDGES[(i * 9 + j * 13) % EDGES.len()] } else { ((i * 53 + j * 19) & 0xFF) as u8 };
                }
            }
            let got = yuv_to_rgb(w, h, &y, &u, &v, ys, uvs, uvp).expect("valid planes");
            let expected = scalar_ref(w, h, &y, &u, &v, ys, uvs, uvp);
            assert_eq!(got, expected, "mismatch for {w}x{h} y_pad={y_pad} uv_pad={uv_pad} uvp={uvp}");
        }

        // Exhaustive check across all edge (y, u, v) combinations in a 1000-pixel strip (covers NEON + tail).
        let (w, h) = (EDGES.len() * EDGES.len() * 2, 2);
        let mut y = vec![0u8; w * h];
        let mut u = vec![0u8; w];
        let mut v = vec![0u8; w];
        for (idx, &ev) in EDGES.iter().enumerate() {
            for (j, &eu) in EDGES.iter().enumerate() {
                let p = idx * EDGES.len() + j;
                u[p] = eu;
                v[p] = ev;
                y[p * 2] = EDGES[p % EDGES.len()];
                y[p * 2 + 1] = EDGES[(p + 5) % EDGES.len()];
                y[w + p * 2] = EDGES[(p + 2) % EDGES.len()];
                y[w + p * 2 + 1] = EDGES[(p + 7) % EDGES.len()];
            }
        }
        for (ey_idx, &ey) in EDGES.iter().enumerate() {
            let off = ey_idx * 20;
            for x in off..(off + 20).min(w) {
                y[x] = ey;
            }
        }
        let got = yuv_to_rgb(w, h, &y, &u, &v, w, w / 2, 1).expect("edge strip");
        let expected = scalar_ref(w, h, &y, &u, &v, w, w / 2, 1);
        assert_eq!(got, expected, "mismatch on edge strip");

        // Short plane returns None.
        assert!(yuv_to_rgb(16, 16, &vec![0; 100], &vec![0; 64], &vec![0; 64], 16, 8, 1).is_none());
        assert!(yuv_to_rgb(0, 0, &[], &[], &[], 0, 0, 1).is_some_and(|v| v.is_empty()));
    }

    #[test]
    #[ignore = "needs the daemon and network; run with --ignored"]
    fn live_video_decodes_from_start_point() {
        let st = spawn("dQw4w9WgXcQ", 30., 480).expect("spawn");
        let r = st.rx.recv_timeout(Duration::from_secs(40)).expect("no frame within 40s");
        drop(st);
        crate::backend::stop();
        // Streams start at the keyframe before the requested time, with absolute timestamps.
        assert!((20. ..=30.5).contains(&r.pts), "pts {}", r.pts);
        #[cfg(not(target_os = "android"))]
        let (w, h) = (r.w, r.h);
        #[cfg(target_os = "android")]
        let [w, h] = r.img.size;
        assert!(w > h && h >= 240, "{w}x{h}");
    }
}
