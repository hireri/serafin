//! projectM on its own thread: an EGL context sharing textures with the app's, drawing into a pbuffer.

use crate::viz_gl;
use crate::viz_pm::{self, Handle};
use eframe::egui_glow::{glow, glow::HasContext};
use libloading::Library;
use std::ffi::{c_char, c_void, CString};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

type Ptr = *mut c_void;

struct Egl {
    _lib: Library,
    current_display: unsafe extern "system" fn() -> Ptr,
    current_context: unsafe extern "system" fn() -> Ptr,
    query_api: unsafe extern "system" fn() -> u32,
    bind_api: unsafe extern "system" fn(u32) -> u32,
    choose_config: unsafe extern "system" fn(Ptr, *const i32, *mut Ptr, i32, *mut i32) -> u32,
    create_context: unsafe extern "system" fn(Ptr, Ptr, Ptr, *const i32) -> Ptr,
    destroy_context: unsafe extern "system" fn(Ptr, Ptr) -> u32,
    create_pbuffer: unsafe extern "system" fn(Ptr, Ptr, *const i32) -> Ptr,
    destroy_surface: unsafe extern "system" fn(Ptr, Ptr) -> u32,
    make_current: unsafe extern "system" fn(Ptr, Ptr, Ptr, Ptr) -> u32,
    proc_address: unsafe extern "system" fn(*const c_char) -> Ptr,
}

fn egl() -> Option<&'static Egl> {
    static E: OnceLock<Option<Egl>> = OnceLock::new();
    E.get_or_init(|| unsafe {
        if !cfg!(any(target_os = "linux", target_os = "android")) {
            return None;
        }
        let l = ["libEGL.so.1", "libEGL.so"].into_iter().find_map(|n| Library::new(n).ok())?;
        macro_rules! sym {
            ($n:literal) => {
                *l.get($n).ok()?
            };
        }
        Some(Egl {
            current_display: sym!(b"eglGetCurrentDisplay\0"),
            current_context: sym!(b"eglGetCurrentContext\0"),
            query_api: sym!(b"eglQueryAPI\0"),
            bind_api: sym!(b"eglBindAPI\0"),
            choose_config: sym!(b"eglChooseConfig\0"),
            create_context: sym!(b"eglCreateContext\0"),
            destroy_context: sym!(b"eglDestroyContext\0"),
            create_pbuffer: sym!(b"eglCreatePbufferSurface\0"),
            destroy_surface: sym!(b"eglDestroySurface\0"),
            make_current: sym!(b"eglMakeCurrent\0"),
            proc_address: sym!(b"eglGetProcAddress\0"),
            _lib: l,
        })
    })
    .as_ref()
}

struct Msg {
    size: (i32, i32),
    pcm: Vec<f32>,
    preset: Option<PathBuf>,
    fps: i32,
}

/// The EGL handles the thread takes over.
struct Setup {
    display: Ptr,
    config: Ptr,
    context: Ptr,
    api: u32,
}

// Created on the UI thread and then only used by the render thread.
unsafe impl Send for Setup {}

pub(crate) struct Worker {
    tx: Option<Sender<Msg>>,
    /// The newest finished frame.
    frame: Arc<Mutex<Option<glow::Texture>>>,
    /// When the first frame came through.
    ready: Option<Instant>,
    thread: Option<std::thread::JoinHandle<()>>,
    sent: Instant,
    /// The size being rendered, and a different one that has not held still long enough to switch to.
    size: Option<(i32, i32)>,
    pending: Option<((i32, i32), Instant)>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Drop the sender first so `rx.recv()` unblocks and the render thread can destroy its GL/EGL state before joining.
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Worker {
    /// Called with the app's GL context current. `None` when that context is not an EGL one or can't be shared.
    pub(crate) fn spawn(gl: &glow::Context, fps: i32) -> Option<Worker> {
        let e = egl()?;
        let setup = unsafe {
            let (display, share, api) = ((e.current_display)(), (e.current_context)(), (e.query_api)());
            if display.is_null() || share.is_null() {
                return None;
            }
            const GLES: u32 = 0x30A0;
            let es = api == GLES;
            // SURFACE_TYPE = PBUFFER, RENDERABLE_TYPE = ES3 or desktop GL, RGBA8.
            let want = [0x3033, 0x0001, 0x3040, if es { 0x0040 } else { 0x0008 }, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3038];
            let (mut config, mut n) = (std::ptr::null_mut(), 0);
            if (e.choose_config)(display, want.as_ptr(), &mut config, 1, &mut n) == 0 || n == 0 {
                return None;
            }
            // CONTEXT_MAJOR_VERSION, CONTEXT_MINOR_VERSION.
            let v = gl.version();
            let attrs = [0x3098, if es { 3 } else { v.major as i32 }, 0x30FB, if es { 0 } else { v.minor as i32 }, 0x3038];
            let context = (e.create_context)(display, config, share, attrs.as_ptr());
            if context.is_null() {
                return None;
            }
            Setup { display, config, context, api }
        };
        let (tx, rx) = channel();
        let frame = Arc::new(Mutex::new(None));
        let out = frame.clone();
        let thread = std::thread::Builder::new()
            .name("milkdrop".into())
            .spawn(move || {
                if let Err(err) = run(e, setup, rx, &out, fps) {
                    eprintln!("viz thread: {err}");
                }
                *out.lock().unwrap() = None;
            })
            .ok()?;
        Some(Worker { tx: Some(tx), frame, thread: Some(thread), sent: Instant::now() - Duration::from_secs(1), size: None, pending: None, ready: None })
    }

    /// The thread gave up; the caller renders in line from then on.
    pub(crate) fn dead(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Hands the newest frame to `draw` with how far it has faded in: the first one can arrive well after the view opened.
    pub(crate) fn show(&mut self, draw: impl FnOnce(glow::Texture, f32)) {
        const FADE: f32 = 0.5;
        // Held while drawing, so the thread can't retire the texture under it.
        let frame = self.frame.lock().unwrap();
        if let Some(tex) = *frame {
            let k = (self.ready.get_or_insert_with(Instant::now).elapsed().as_secs_f32() / FADE).min(1.);
            draw(tex, k * k * (3. - 2. * k));
        }
    }

    /// Asks for a frame when one is due: projectM steps once per frame, so extra repaints must not speed it up.
    pub(crate) fn send(&mut self, size: (i32, i32), pcm: &[f32], preset: Option<PathBuf>, fps: i32) {
        if preset.is_none() && self.sent.elapsed() < Duration::from_micros(1_000_000 / fps as u64 - 500) {
            return;
        }
        self.sent = Instant::now();
        // Resizing reallocates projectM's buffers, so an animating size only stretches the picture until it settles.
        let size = match (self.size, self.pending) {
            (Some(old), Some((want, since))) if old != size && want == size && since.elapsed() < Duration::from_millis(150) => old,
            (Some(old), p) if old != size && p.is_none_or(|p| p.0 != size) => {
                self.pending = Some((size, Instant::now()));
                old
            }
            _ => {
                self.pending = None;
                size
            }
        };
        self.size = Some(size);
        if let Some(tx) = &self.tx {
            let _ = tx.send(Msg { size, pcm: pcm.to_vec(), preset, fps });
        }
    }
}

/// The pbuffer and textures of one output size.
struct Target {
    surface: Ptr,
    /// projectM's own frame, before easing.
    raw: glow::Texture,
    /// Eased frames, written in turn so the one on screen is never the one being drawn.
    ring: [glow::Texture; 3],
    at: usize,
    size: (i32, i32),
}

fn run(e: &Egl, s: Setup, rx: Receiver<Msg>, out: &Mutex<Option<glow::Texture>>, mut fps: i32) -> Result<(), &'static str> {
    let Some(l) = viz_pm::lib() else {
        unsafe { (e.destroy_context)(s.display, s.context) };
        return Err("no projectM");
    };
    // WIDTH, HEIGHT.
    let pbuffer = |w, h| unsafe { (e.create_pbuffer)(s.display, s.config, [0x3057, w, 0x3056, h, 0x3038].as_ptr()) };
    // glow queries the context as it loads, so one has to be current already (release builds abort on its panic).
    let mut first = unsafe {
        (e.bind_api)(s.api);
        pbuffer(1, 1)
    };
    if first.is_null() || unsafe { (e.make_current)(s.display, first, first, s.context) } == 0 {
        unsafe {
            if !first.is_null() {
                (e.destroy_surface)(s.display, first);
            }
            (e.destroy_context)(s.display, s.context);
        }
        return Err("no pbuffer");
    }
    let gl = unsafe {
        glow::Context::from_loader_function(|n| CString::new(n).map_or(std::ptr::null(), |n| (e.proc_address)(n.as_ptr()) as *const _))
    };
    let shader = viz_gl::Shared::default();
    let mut target: Option<Target> = None;
    let mut handle: Handle = std::ptr::null_mut();
    let res = (|| -> Result<(), &'static str> {
        while let Ok(mut m) = rx.recv() {
            // A slow preset load leaves requests queued: only the newest matters, but a preset change must not be lost.
            for next in rx.try_iter() {
                let preset = next.preset.clone().or(m.preset.take());
                m = Msg { preset, ..next };
            }
            let (w, h) = m.size;
            let mut retired = None;
            unsafe {
                if target.as_ref().is_none_or(|t| t.size != m.size) {
                    let surface = pbuffer(w, h);
                    if surface.is_null() || (e.make_current)(s.display, surface, surface, s.context) == 0 {
                        if !surface.is_null() {
                            (e.destroy_surface)(s.display, surface);
                        }
                        return Err("no pbuffer");
                    }
                    if !first.is_null() {
                        (e.destroy_surface)(s.display, first);
                        first = std::ptr::null_mut();
                    }
                    let (raw, r0, r1, r2) = (
                        viz_pm::make_tex(&gl, w, h, glow::LINEAR),
                        viz_pm::make_tex(&gl, w, h, glow::LINEAR),
                        viz_pm::make_tex(&gl, w, h, glow::LINEAR),
                        viz_pm::make_tex(&gl, w, h, glow::LINEAR),
                    );
                    let (Some(raw), Some(r0), Some(r1), Some(r2)) = (raw, r0, r1, r2) else {
                        for tex in [raw, r0, r1, r2].into_iter().flatten() {
                            gl.delete_texture(tex);
                        }
                        (e.make_current)(s.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
                        (e.destroy_surface)(s.display, surface);
                        return Err("no texture");
                    };
                    retired = target.replace(Target { surface, raw, ring: [r0, r1, r2], at: 0, size: m.size });
                    if handle.is_null() {
                        handle = viz_pm::start(l, fps);
                        if handle.is_null() {
                            return Err("projectM could not start");
                        }
                    }
                    (l.window_size)(handle, w as usize, h as usize);
                }
                let t = target.as_mut().unwrap();
                if let Some(c) = m.preset.and_then(|p| CString::new(p.to_string_lossy().as_bytes()).ok()) {
                    (l.load_preset)(handle, c.as_ptr(), true);
                }
                if fps != m.fps {
                    fps = m.fps;
                    (l.fps)(handle, fps);
                }
                (l.pcm_add)(handle, m.pcm.as_ptr(), m.pcm.len() as u32, viz_pm::MONO);
                gl.disable(glow::SCISSOR_TEST);
                (l.render)(handle);
                viz_pm::grab(&gl, t.raw, w, h);
                let next = (t.at + 1) % t.ring.len();
                viz_gl::ease(&shader, &gl, t.raw, t.ring[t.at], viz_pm::EASE, [0, 0, w, h]);
                viz_pm::grab(&gl, t.ring[next], w, h);
                t.at = next;
                // The other context may only sample the texture once this one is done with it.
                gl.finish();
                *out.lock().unwrap() = Some(t.ring[next]);
                // Only now: until this frame the old size's last one was still on screen.
                if let Some(old) = retired {
                    for tex in old.ring.into_iter().chain([old.raw]) {
                        gl.delete_texture(tex);
                    }
                    (e.destroy_surface)(s.display, old.surface);
                }
            }
        }
        Ok(())
    })();
    *out.lock().unwrap() = None;
    unsafe {
        if !handle.is_null() {
            (l.destroy)(handle);
        }
        if let Some(t) = target.take() {
            for tex in t.ring.into_iter().chain([t.raw]) {
                gl.delete_texture(tex);
            }
            (e.make_current)(s.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            (e.destroy_surface)(s.display, t.surface);
        } else {
            (e.make_current)(s.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        }
        if !first.is_null() {
            (e.destroy_surface)(s.display, first);
        }
        (e.destroy_context)(s.display, s.context);
    }
    res
}
