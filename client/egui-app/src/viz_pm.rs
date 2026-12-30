//! MilkDrop-compatible visuals through libprojectM, loaded at run time so the app neither builds nor bundles it:
//! the style is offered only when the library is installed (`libprojectM-4`). projectM renders on its own thread into
//! textures shared with the app's GL context (`viz_thread`), so starting it and loading presets never stall the UI.
//! Without EGL (Windows, macOS, GLX) it renders inside the paint callback instead. Either way `viz_gl` blits the result.

use crate::{viz_gl, viz_thread};
use eframe::egui::{self, pos2, Align2, Color32, Context, FontId, Rect, Sense, Ui};
use egui_glow::{self, glow, glow::HasContext};
use libloading::Library;
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) type Handle = *mut c_void;
pub(crate) const MONO: i32 = 1;
/// A preset plays this long before the next one fades in.
const PRESET_SECS: f64 = 35.;
/// How much of each new frame shows through: presets can flash hard on a beat, and this low-pass (about four frames)
/// turns a strobe into a soft pulse.
pub(crate) const EASE: f32 = 0.3;

pub(crate) struct Lib {
    _lib: Library,
    create: unsafe extern "C" fn() -> Handle,
    pub(crate) destroy: unsafe extern "C" fn(Handle),
    pub(crate) window_size: unsafe extern "C" fn(Handle, usize, usize),
    pub(crate) load_preset: unsafe extern "C" fn(Handle, *const c_char, bool),
    pub(crate) pcm_add: unsafe extern "C" fn(Handle, *const f32, u32, i32),
    pub(crate) render: unsafe extern "C" fn(Handle),
    pub(crate) fps: unsafe extern "C" fn(Handle, i32),
    soft_cut: unsafe extern "C" fn(Handle, f64),
    hard_cut: unsafe extern "C" fn(Handle, bool),
    tex_paths: unsafe extern "C" fn(Handle, *const *const c_char, usize),
}

pub(crate) fn lib() -> Option<&'static Lib> {
    static L: OnceLock<Option<Lib>> = OnceLock::new();
    L.get_or_init(|| unsafe {
        let names: &[&str] = if cfg!(windows) {
            &["projectM-4.dll"]
        } else if cfg!(target_os = "macos") {
            &["libprojectM-4.dylib", "libprojectM-4.4.dylib"]
        } else {
            &["libprojectM-4.so.4", "libprojectM-4.so"]
        };
        let env = std::env::var_os("SERAFIN_PROJECTM_LIB");
        // The release bundles projectM next to the executable; a system install is the fallback.
        let bundled = crate::backend::exe_dir().into_iter().flat_map(|d| names.iter().map(move |n| d.join(n).to_string_lossy().into_owned()));
        let l = env.iter().map(|p| p.to_string_lossy().into_owned()).chain(bundled).chain(names.iter().map(|s| s.to_string())).find_map(|n| Library::new(n).ok())?;
        unsafe fn get<T: Copy>(l: &Library, n: &str) -> Option<T> {
            l.get::<T>(format!("{n}\0").as_bytes()).ok().map(|s| *s)
        }
        macro_rules! sym {
            ($n:literal) => {
                get(&l, $n)?
            };
        }
        Some(Lib {
            create: sym!("projectm_create"),
            destroy: sym!("projectm_destroy"),
            window_size: sym!("projectm_set_window_size"),
            load_preset: sym!("projectm_load_preset_file"),
            pcm_add: sym!("projectm_pcm_add_float"),
            render: sym!("projectm_opengl_render_frame"),
            fps: sym!("projectm_set_fps"),
            soft_cut: sym!("projectm_set_soft_cut_duration"),
            hard_cut: sym!("projectm_set_hard_cut_enabled"),
            tex_paths: sym!("projectm_set_texture_search_paths"),
            _lib: l,
        })
    })
    .as_ref()
}

/// Whether libprojectM could be loaded; the settings picker only offers the style then.
pub fn available() -> bool {
    lib().is_some()
}

struct Inst {
    h: Handle,
    /// projectM's last frame.
    tex: glow::Texture,
    /// `tex` eased over time; what is shown.
    smooth: glow::Texture,
    /// What the window held where projectM draws, put back after each frame.
    save: glow::Texture,
    size: (i32, i32),
    /// When projectM last rendered; it steps on a fixed clock so extra repaints (mouse moves) can't speed it up.
    last: Instant,
    fps: i32,
    /// A new size that has not held still long enough to switch to yet.
    pending: Option<((i32, i32), Instant)>,
}

impl Inst {
    unsafe fn teardown(self, gl: &glow::Context, l: &Lib) {
        gl.delete_texture(self.tex);
        gl.delete_texture(self.save);
        gl.delete_texture(self.smooth);
        if !self.h.is_null() {
            (l.destroy)(self.h);
        }
    }
}

// The handle is only ever touched from the render thread, inside the paint callback.
unsafe impl Send for Inst {}

#[derive(Default)]
struct Gpu {
    inst: Option<Inst>,
    failed: bool,
    /// The render thread, once tried: `None` inside means it can't run here and `inst` is used.
    worker: Option<Option<viz_thread::Worker>>,
    /// Preset to switch to at the next frame.
    request: Option<PathBuf>,
    /// Reusable PCM buffer shared with the paint callback to avoid per-frame allocations.
    pcm: Vec<f32>,
    last_used: Option<Instant>,
    teardown: bool,
}

fn gpu_id() -> egui::Id {
    egui::Id::unique("viz-pm")
}

/// Drops the background projectM thread and GL/EGL context once it has been idle for `max_idle_secs`.
pub fn trim_idle(ctx: &Context, max_idle_secs: f64) {
    let id = gpu_id();
    let Some(st) = ctx.data(|d| d.get_temp::<Arc<Mutex<Gpu>>>(id)) else { return };
    let remove = {
        let mut s = st.lock().unwrap();
        if !s.last_used.is_some_and(|t| t.elapsed().as_secs_f64() > max_idle_secs) {
            return;
        }
        s.worker = None;
        s.request = None;
        s.last_used = None;
        if s.inst.is_some() {
            s.teardown = true;
            false
        } else {
            true
        }
    };
    if remove {
        ctx.data_mut(|d| {
            d.remove::<Arc<Mutex<Gpu>>>(id);
        });
    }
}

/// Immediately drops the projectM worker and clears its cached GPU state.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn drop_now(ctx: &Context) {
    let id = gpu_id();
    let Some(st) = ctx.data(|d| d.get_temp::<Arc<Mutex<Gpu>>>(id)) else { return };
    {
        let mut s = st.lock().unwrap();
        s.worker = None;
        s.request = None;
        s.last_used = None;
        s.teardown = true;
    }
    ctx.data_mut(|d| {
        d.remove::<Arc<Mutex<Gpu>>>(id);
    });
}

/// Preset list and what is playing; UI side.
#[derive(Clone, Default)]
struct Deck {
    list: Vec<PathBuf>,
    cur: usize,
    since: f64,
    started: bool,
    scanned: bool,
}

fn scan(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            // "! Transition" holds fade-to-black helper presets, not visuals: picked at random they read as blackouts and goop.
            // ponytail: add "Reaction" here if feedback blobs are still too common.
            if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('!')) {
                continue;
            }
            scan(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("milk")) {
            out.push(p);
        }
    }
}

/// Where presets are looked for: the app's `presets` folder in its config directory, the release's bundled set, then the usual install locations.
pub fn dirs() -> Vec<PathBuf> {
    let mut v = vec![crate::backend::data_dir().join("presets")];
    v.extend(crate::backend::exe_dir().map(|d| d.join("presets")));
    v.extend(["/usr/share/projectM/presets", "/usr/share/projectm/presets"].map(PathBuf::from));
    v
}

fn pcg(seed: u64) -> u64 {
    seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407) >> 33
}

/// Draws the visuals over `rect` from the latest mono output `pcm`, cut to `shape` (a part of `rect`, and its corner radius).
/// Click for the next preset.
pub fn paint(ui: &Ui, rect: Rect, pcm: &[f32], opacity: f32, shape: (Rect, f32)) {
    let ctx = ui.ctx();
    let p = ui.painter();
    let msg = |text: String| {
        p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.), Color32::from_white_alpha(140));
    };
    if !available() {
        return msg("MilkDrop needs libprojectM-4 installed".into());
    }
    let id = egui::Id::unique("viz-pm-deck");
    let mut deck: Deck = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if !deck.scanned {
        deck.scanned = true;
        for d in dirs() {
            scan(&d, &mut deck.list);
        }
        deck.list.sort();
    }
    if deck.list.is_empty() {
        ctx.data_mut(|d| d.insert_temp(id, deck.clone()));
        return msg(format!("No .milk presets found. Put some in {}.", crate::backend::data_dir().join("presets").display()));
    }
    let now = ctx.input(|i| i.time);
    let resp = ui.interact(rect, id.with("hit"), Sense::click());
    let st: Arc<Mutex<Gpu>> = ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Arc<Mutex<Gpu>>>(gpu_id(), Default::default).clone());
    {
        let mut g = st.lock().unwrap();
        g.last_used = Some(Instant::now());
        if opacity > 0.01 {
            g.pcm.clear();
            g.pcm.extend_from_slice(pcm);
        } else {
            g.pcm.clear();
        }
        if !deck.started || resp.clicked() || now - deck.since > PRESET_SECS {
            deck.cur = if deck.started { (deck.cur + 1 + pcg(now.to_bits()) as usize % deck.list.len().max(2).saturating_sub(1)) % deck.list.len() } else { pcg(now.to_bits()) as usize % deck.list.len() };
            (deck.since, deck.started) = (now, true);
            g.request = Some(deck.list[deck.cur].clone());
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, deck.clone()));
    // Presets are stepped per frame, so a fixed rate keeps their speed the same whatever the frame rate setting or focus.
    let fps = 30;
    let gl_shared = viz_gl::shared(ctx);
    let cb = egui_glow::CallbackFn::new(move |info, gp| run(&st, &gl_shared, (shape, opacity, fps), &info, gp));
    p.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
    // The preset's name shows for a few seconds after each change.
    let shown = ((4. - (now - deck.since)) / 1.).clamp(0., 1.) as f32;
    if shown > 0. {
        let name = deck.list[deck.cur].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        // Under the song's title, which sits lower on a phone. Sideways only the bottom is free.
        let y = match crate::phone::is_phone() {
            true if rect.width() > rect.height() => rect.max.y - 16.,
            true => rect.min.y + 160.,
            false => rect.min.y + 125.,
        };
        crate::gfx::trunc(p, pos2(rect.min.x + 16., y), rect.width() - 32., &name, FontId::proportional(12.), Color32::WHITE.gamma_multiply(0.8 * shown * opacity));
    }
    ctx.request_repaint_after(Duration::from_millis(1000 / fps as u64));
}

/// Paints the live MilkDrop frame blurred inside `rect` (aligned 1:1 with `card`), for modals over the visualizer.
pub fn paint_blur(painter: &egui::Painter, rect: Rect, card: Rect, corners: egui::CornerRadius, opacity: f32) -> bool {
    let ctx = painter.ctx();
    if !viz_gl::usable(ctx) || !rect.is_positive() || !card.is_positive() || opacity <= 0.001 {
        return false;
    }
    let Some(st) = ctx.data(|d| d.get_temp::<Arc<Mutex<Gpu>>>(gpu_id())) else { return false };
    let uv_map = [
        (rect.min.x - card.min.x) / card.width(),
        (card.max.y - rect.max.y) / card.height(),
        rect.width() / card.width(),
        rect.height() / card.height(),
        26. / card.width(),
        26. / card.height(),
    ];
    let (top_r, bot_r) = (corners.nw as f32, corners.sw as f32);
    let gl_shared = viz_gl::shared(ctx);
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let mut s = st.lock().unwrap();
        if let Some(Some(worker)) = &mut s.worker {
            worker.show(|tex, fade| viz_gl::run_blur_glass(&gl_shared, &info, gp, tex, uv_map, top_r, bot_r, opacity * fade));
        } else if let Some(i) = &s.inst {
            viz_gl::run_blur_glass(&gl_shared, &info, gp, i.smooth, uv_map, top_r, bot_r, opacity);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
    true
}

pub(crate) fn make_tex(gl: &glow::Context, w: i32, h: i32, filter: u32) -> Option<glow::Texture> {
    unsafe {
        let tex = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, filter), (glow::TEXTURE_MAG_FILTER, filter), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        Some(tex)
    }
}

/// Copies the framebuffer's lower-left `w`x`h` pixels into `tex`.
pub(crate) unsafe fn grab(gl: &glow::Context, tex: glow::Texture, w: i32, h: i32) {
    // projectM leaves its own framebuffer bound for reading.
    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
}

/// A new projectM on the current GL context, null if that context can't run it.
pub(crate) unsafe fn start(l: &Lib, fps: i32) -> Handle {
    let handle = (l.create)();
    if handle.is_null() {
        return handle;
    }
    (l.fps)(handle, fps);
    (l.soft_cut)(handle, 3.);
    (l.hard_cut)(handle, false);
    if let Some(t) = [crate::backend::exe_dir(), Some(crate::backend::data_dir())].into_iter().flatten().map(|d| d.join("textures")).find(|t| t.is_dir()) {
        if let Ok(c) = CString::new(t.to_string_lossy().as_bytes()) {
            (l.tex_paths)(handle, &c.as_ptr(), 1);
        }
    }
    handle
}

// projectM 4.1 always draws its final image to the default framebuffer at the window origin, so it can't be pointed at
// an offscreen target: the pixels there are saved first, projectM draws, the result is copied out, and the saved pixels
// go back before egui carries on.
fn run(st: &Arc<Mutex<Gpu>>, gl_shared: &viz_gl::Shared, (shape, opacity, fps): ((Rect, f32), f32, i32), info: &egui::PaintCallbackInfo, gp: &egui_glow::Painter) {
    let Some(l) = lib() else { return };
    let gl = gp.gl();
    let mut s = st.lock().unwrap();
    if s.teardown {
        s.teardown = false;
        if let Some(i) = s.inst.take() {
            unsafe { i.teardown(gl, l) };
        }
    }
    if s.failed {
        if let Some(i) = s.inst.take() {
            unsafe { i.teardown(gl, l) };
        }
        return;
    }
    s.last_used = Some(Instant::now());
    let vp = info.viewport_in_pixels();
    // Rendered at no more than 1080 lines and stretched by the blit: presets are soft enough that more pixels only cost GPU.
    let k = (1080. / vp.height_px as f32).min(1.);
    let want = (((vp.width_px as f32 * k) as i32).max(1), ((vp.height_px as f32 * k) as i32).max(1));
    let screen = (info.screen_size_px[0] as i32, info.screen_size_px[1] as i32);
    if s.worker.is_none() {
        s.worker = Some(viz_thread::Worker::spawn(gl, fps));
    }
    let s = &mut *s;
    if let Some(Some(worker)) = &mut s.worker {
        if worker.dead() {
            s.worker = Some(None);
        } else {
            worker.send(want, &s.pcm, s.request.take(), fps);
            worker.show(|tex, fade| viz_gl::run_blit(gl_shared, info, gp, tex, shape, opacity * fade));
            return;
        }
    }
    unsafe {
        // Resizing reallocates projectM's buffers, so it keeps rendering at the old size (the picture just stretches)
        // until the size has held for a moment. A size larger than the window can't be read back, so that switches at once.
        if let Some(i) = s.inst.as_mut().filter(|i| i.size != want) {
            let since = match i.pending {
                Some((w, t)) if w == want => t,
                _ => Instant::now(),
            };
            i.pending = Some((want, since));
            if since.elapsed() >= Duration::from_millis(150) || i.size.0 > screen.0 || i.size.1 > screen.1 {
                gl.delete_texture(i.tex);
                gl.delete_texture(i.save);
                gl.delete_texture(i.smooth);
                let (tex, save, smooth) = (make_tex(gl, want.0, want.1, glow::LINEAR), make_tex(gl, want.0, want.1, glow::NEAREST), make_tex(gl, want.0, want.1, glow::LINEAR));
                let (Some(tex), Some(save), Some(smooth)) = (tex, save, smooth) else {
                    for t in [tex, save, smooth].into_iter().flatten() {
                        gl.delete_texture(t);
                    }
                    if let Some(i) = s.inst.take() {
                        (l.destroy)(i.h);
                    }
                    return s.failed = true;
                };
                (i.tex, i.save, i.smooth, i.size, i.pending) = (tex, save, smooth, want, None);
                (l.window_size)(i.h, want.0 as usize, want.1 as usize);
            }
        }
        let (w, h) = s.inst.as_ref().map_or(want, |i| i.size);
        if s.inst.is_none() {
            let handle = start(l, fps);
            if handle.is_null() {
                eprintln!("viz: projectM could not start (it needs OpenGL 3.3)");
                return s.failed = true;
            }
            let (tex, save, smooth) = (make_tex(gl, w, h, glow::LINEAR), make_tex(gl, w, h, glow::NEAREST), make_tex(gl, w, h, glow::LINEAR));
            let (Some(tex), Some(save), Some(smooth)) = (tex, save, smooth) else {
                for t in [tex, save, smooth].into_iter().flatten() {
                    gl.delete_texture(t);
                }
                (l.destroy)(handle);
                return s.failed = true;
            };
            (l.window_size)(handle, w as usize, h as usize);
            s.inst = Some(Inst { h: handle, tex, smooth, save, size: (w, h), last: Instant::now() - Duration::from_secs(1), fps, pending: None });
        }
        if let Some(path) = s.request.take() {
            if let Ok(c) = CString::new(path.to_string_lossy().as_bytes()) {
                (l.load_preset)(s.inst.as_ref().unwrap().h, c.as_ptr(), true);
            }
        }
        let i = s.inst.as_mut().unwrap();
        // Render only when a frame is due; otherwise the last one is drawn again.
        if i.fps != fps {
            // projectM advances one step per rendered frame, so it is told the rate it is now being run at.
            (l.fps)(i.h, fps);
            i.fps = fps;
        }
        if i.last.elapsed() >= Duration::from_micros(1_000_000 / fps as u64 - 500) {
            i.last = Instant::now();
            if !s.pcm.is_empty() {
                (l.pcm_add)(i.h, s.pcm.as_ptr(), s.pcm.len() as u32, MONO);
            }
            grab(gl, i.save, w, h);
            gl.disable(glow::SCISSOR_TEST);
            (l.render)(i.h);
            grab(gl, i.tex, w, h);
            let origin = [0, 0, w, h];
            viz_gl::ease(gl_shared, gl, i.tex, i.smooth, EASE, origin);
            grab(gl, i.smooth, w, h);
            viz_gl::blit(gl_shared, gl, i.save, None, 1., 1., origin);
        }
        gl.viewport(vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);
        let c = info.clip_rect_in_pixels();
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(c.left_px, c.from_bottom_px, c.width_px, c.height_px);
        viz_gl::run_blit(gl_shared, info, gp, i.smooth, shape, opacity);
    }
}
