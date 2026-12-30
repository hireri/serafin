//! iPhone entry point. glutin has no iOS backend and the app draws with OpenGL throughout, so instead of eframe's runner this one
//! puts winit's window, an `EAGLContext` and egui_glow together. OpenGL ES is deprecated on iOS but still there.

use crate::app::App;
use crate::Carry;
use eframe::{egui, App as _};
use egui_glow::glow::{self, HasContext as _};
use objc2::{class, encode::{Encode, Encoding}, msg_send, rc::Retained, runtime::{AnyObject, Bool}};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use std::{ffi::{c_char, c_void, CStr}, rc::Rc, sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use winit::{application::ApplicationHandler, event::WindowEvent, event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy}, raw_window_handle::{HasWindowHandle, RawWindowHandle}, window::{Window, WindowId}};

mod batch;
mod camera;
mod files;
mod look;
mod text;
mod glyphs;
pub use glyphs::rasterizer;
pub use look::{follow_system_look, system_still};
pub use text::{ime_close, ime_menu, ime_open, ime_place, ime_set};
pub use files::{ask_to_notify, device, documents, documents_url, night, moved_home, music_folder, notify, open_url, pick_image};
pub use camera::{open_app_settings, poll_scan, stop_scan};
pub use system::{airplay, copy_image, haptic, outputs, save_image, set_app_icon, set_awake, set_liked, set_playing, set_system_volume, system_volume, take_cmds};
pub use login::{close_login, finish_login, login_host, login_state, place_login, sign_in, start_login};

#[link(name = "OpenGLES", kind = "framework")]
#[link(name = "QuartzCore", kind = "framework")]
#[link(name = "AVFAudio", kind = "framework")]
#[link(name = "MediaPlayer", kind = "framework")]
#[link(name = "WebKit", kind = "framework")]
#[link(name = "UIKit", kind = "framework")]
#[link(name = "AVKit", kind = "framework")]
#[link(name = "Photos", kind = "framework")]
extern "C" {}

extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dup2(from: i32, to: i32) -> i32;
}

/// InnerTubeX, which the binary links: a video id in, the daemon's `/stream` answer out.
pub type Stream = fn(&str) -> Result<serde_json::Value, String>;
static STREAM: OnceLock<Stream> = OnceLock::new();

pub fn stream(id: &str) -> Result<serde_json::Value, String> {
    STREAM.get().ok_or("InnerTubeX isn't there")?(id)
}

static INSETS: Mutex<[f32; 4]> = Mutex::new([0.; 4]);
static IME: AtomicU32 = AtomicU32::new(0);
static BARS_HIDDEN: AtomicBool = AtomicBool::new(false);

/// Hides or shows the iOS status bar and home indicator.
pub fn set_bars_hidden(status: bool, _nav: bool) {
    BARS_HIDDEN.store(status, Relaxed);
}

static DARK_ICONS: AtomicBool = AtomicBool::new(false);

/// Dark icons in the status bar, for a light page. The home bar picks its own colour.
pub fn set_bar_icons(status: bool, _nav: bool) {
    DARK_ICONS.store(status, Relaxed);
}

/// What the notch and the home bar cover, in pixels: left, top, right, bottom.
pub fn insets_px() -> [f32; 4] {
    *INSETS.lock().unwrap()
}

/// What the notch covers, in pixels: left, top, right, bottom. In landscape the system's safe area at the sides is the notch
/// (the home indicator is the bottom, which is no cutout).
pub fn cutout_px() -> [f32; 4] {
    let [l, t, r, _] = insets_px();
    [l, t, r, 0.]
}

/// Height of the keyboard in pixels.
pub fn ime_px() -> f32 {
    f32::from_bits(IME.load(Relaxed))
}

pub fn wake_ui() {
    crate::tray::wake();
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Edges {
    top: CGFloat,
    left: CGFloat,
    bottom: CGFloat,
    right: CGFloat,
}
unsafe impl Encode for Edges {
    const ENCODING: Encoding = Encoding::Struct("UIEdgeInsets", &[CGFloat::ENCODING; 4]);
}

type Obj = Retained<AnyObject>;

/// iOS has no framebuffer 0. Whoever binds 0 means the screen, so they get the canvas that is copied there.
static CANVAS: AtomicU32 = AtomicU32::new(0);
static DRAW_FBO: AtomicU32 = AtomicU32::new(0);
static BIND: OnceLock<unsafe extern "system" fn(u32, u32)> = OnceLock::new();
unsafe extern "system" fn bind_framebuffer(target: u32, fbo: u32) {
    let real = if fbo == 0 { CANVAS.load(Relaxed) } else { fbo };
    if target == glow::FRAMEBUFFER || target == glow::DRAW_FRAMEBUFFER {
        DRAW_FBO.store(real, Relaxed);
    }
    if let Some(f) = BIND.get() {
        f(target, real);
    }
}

pub(crate) fn current_fbo() -> Option<glow::Framebuffer> {
    std::num::NonZeroU32::new(DRAW_FBO.load(Relaxed)).map(glow::NativeFramebuffer)
}

unsafe fn gl_symbol(name: &CStr) -> *const c_void {
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    let f = dlsym(RTLD_DEFAULT, name.as_ptr());
    if name.to_bytes() == b"glBindFramebuffer" && !f.is_null() {
        let _ = BIND.set(std::mem::transmute::<*mut c_void, unsafe extern "system" fn(u32, u32)>(f));
        return bind_framebuffer as *const c_void;
    }
    f
}

static SCREEN_HZ: AtomicU32 = AtomicU32::new(60);
/// Set when `UIUpdateLink` fires for a display refresh so `about_to_wait` draws right inside that commit window
/// instead of letting `drew + frame_time` defer past the 8.33 ms deadline on 120 Hz screens.
static UPDATE_TICK: AtomicBool = AtomicBool::new(false);

objc2::define_class!(
    #[unsafe(super(objc2::runtime::NSObject))]
    #[name = "SerafinTicker"]
    struct Ticker;

    impl Ticker {
        // Wakes the run loop and marks a fresh display-refresh commit window for `about_to_wait`.
        #[unsafe(method(tick:))]
        fn tick(&self, _link: &AnyObject) {
            UPDATE_TICK.store(true, Relaxed);
        }
    }
);

/// `CAFrameRateRange`
#[repr(C)]
struct FrameRates {
    minimum: f32,
    maximum: f32,
    preferred: f32,
}
unsafe impl Encode for FrameRates {
    const ENCODING: Encoding = Encoding::Struct("CAFrameRateRange", &[f32::ENCODING; 3]);
}

/// The screen. OpenGL draws a frame on `canvas`, which is then copied to one of three pictures that Metal can read too, and
/// Metal shows it: OpenGL's own layer has no say in how that is done (see `present`).
struct Surface {
    context: Obj,
    layer: Obj,
    view: Obj,
    queue: Obj,
    gl: Arc<glow::Context>,
    canvas: glow::Renderbuffer,
    size: [u32; 2],
    /// As many as the layer has drawables, so that the one a frame is copied to has been shown and is free.
    shared: Vec<SharedPicture>,
    at: usize,
    /// See `hurry`. Only on a 120 Hz screen, from iOS 18 on.
    update: Option<Obj>,
    hurrying: bool,
}

/// One piece of memory as OpenGL and as Metal see it.
struct SharedPicture {
    fbo: glow::Framebuffer,
    tex: glow::Texture,
    metal: Obj,
}

/// `MTLPixelFormatBGRA8Unorm`
const BGRA8: usize = 80;

impl Surface {
    unsafe fn new(window: &Window) -> Result<Surface, String> {
        let RawWindowHandle::UiKit(h) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else { return Err("not a UIKit window".into()) };
        let view: Obj = Retained::retain(h.ui_view.as_ptr().cast()).ok_or("the window has no view")?;
        let context: *mut AnyObject = msg_send![class!(EAGLContext), alloc];
        // 3 is kEAGLRenderingAPIOpenGLES3.
        let context: *mut AnyObject = msg_send![context, initWithAPI: 3usize];
        let context: Obj = Retained::from_raw(context).ok_or("no OpenGL ES 3")?;
        let _: Bool = msg_send![class!(EAGLContext), setCurrentContext: &*context];
        let layer: Obj = msg_send![class!(CAMetalLayer), layer];
        let device: Option<Obj> = msg_send![&*layer, preferredDevice];
        let device = device.ok_or("no Metal")?;
        let queue: *mut AnyObject = msg_send![&*device, newCommandQueue];
        let queue: Obj = Retained::from_raw(queue).ok_or("no Metal queue")?;
        let _: () = msg_send![&*layer, setDevice: &*device];
        let _: () = msg_send![&*layer, setPixelFormat: BGRA8];
        let _: () = msg_send![&*layer, setMaximumDrawableCount: 3usize];
        // See `present`.
        let _: () = msg_send![&*layer, setPresentsWithTransaction: Bool::YES];
        // Copied to, not drawn on.
        let _: () = msg_send![&*layer, setFramebufferOnly: Bool::NO];
        let _: () = msg_send![&*layer, setOpaque: Bool::YES];
        let parent: Obj = msg_send![&*view, layer];
        let _: () = msg_send![&*parent, addSublayer: &*layer];
        let update = Self::make_update_link(&view);
        let gl = Arc::new(glow::Context::from_loader_function_cstr(|n| gl_symbol(n)));
        let canvas = gl.create_renderbuffer()?;
        CANVAS.store(gl.create_framebuffer()?.0.get(), Relaxed);
        let mut s = Surface { context, layer, view, queue, gl, canvas, size: [0; 2], shared: Vec::new(), at: 0, update, hurrying: false };
        s.resize(window);
        Ok(s)
    }

    unsafe fn make_update_link(view: &Obj) -> Option<Obj> {
        let update: Option<Obj> = objc2::runtime::AnyClass::get(c"UIUpdateLink")
            .filter(|_| SCREEN_HZ.load(Relaxed) > 60)
            .and_then(|c| msg_send![c, updateLinkForView: &**view]);
        if let Some(u) = &update {
            let ticker: Retained<Ticker> = msg_send![<Ticker as objc2::ClassType>::class(), new];
            let _: () = msg_send![&**u, addActionWithTarget: &*ticker, selector: objc2::sel!(tick:)];
            let _: () = msg_send![&**u, setRequiresContinuousUpdates: Bool::YES];
            let _: () = msg_send![&**u, setPreferredFrameRateRange: FrameRates { minimum: 80., maximum: 120., preferred: 120. }];
            // The link may hold it weakly.
            std::mem::forget(ticker);
        }
        update
    }

    unsafe fn resize(&mut self, window: &Window) {
        let bounds: CGRect = msg_send![&*self.view, bounds];
        let scale = window.scale_factor() as CGFloat;
        let size = [bounds.size.width, bounds.size.height].map(|v| (v * scale).round().max(1.) as u32);
        // Layers glide to a new size by themselves unless told not to.
        let _: () = msg_send![class!(CATransaction), begin];
        let _: () = msg_send![class!(CATransaction), setDisableActions: Bool::YES];
        let _: () = msg_send![&*self.layer, setContentsScale: scale];
        let _: () = msg_send![&*self.layer, setFrame: bounds];
        let _: () = msg_send![&*self.layer, setDrawableSize: CGSize { width: size[0] as CGFloat, height: size[1] as CGFloat }];
        let _: () = msg_send![class!(CATransaction), commit];
        if size == self.size {
            return;
        }
        self.size = size;
        let gl = &self.gl;
        for old in self.shared.drain(..) {
            gl.delete_framebuffer(old.fbo);
            gl.delete_texture(old.tex);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.canvas));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, size[0] as i32, size[1] as i32);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(self.canvas));
        let state = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        if state != glow::FRAMEBUFFER_COMPLETE {
            eprintln!("ios: no picture to draw on ({state:#x})");
        }
        match (0..3).map(|_| self.share()).collect() {
            Ok(v) => self.shared = v,
            Err(e) => eprintln!("ios: nothing to show frames with: {e}"),
        }
        self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    }

    unsafe fn share(&self) -> Result<SharedPicture, String> {
        let (gl, [w, h]) = (&self.gl, self.size);
        let about: Obj = msg_send![class!(NSMutableDictionary), dictionary];
        // The last is "BGRA".
        for (key, v) in [("IOSurfaceWidth", w), ("IOSurfaceHeight", h), ("IOSurfaceBytesPerElement", 4), ("IOSurfaceBytesPerRow", (w * 4 + 255) & !255), ("IOSurfacePixelFormat", 0x4247_5241)] {
            let v: Obj = msg_send![class!(NSNumber), numberWithUnsignedInt: v];
            let _: () = msg_send![&*about, setObject: &*v, forKey: &*NSString::from_str(key)];
        }
        let memory: *mut AnyObject = msg_send![class!(IOSurface), alloc];
        let memory: *mut AnyObject = msg_send![memory, initWithProperties: &*about];
        let memory: Obj = Retained::from_raw(memory).ok_or("no shared memory")?;

        let what: Obj = msg_send![class!(MTLTextureDescriptor), texture2DDescriptorWithPixelFormat: BGRA8, width: w as usize, height: h as usize, mipmapped: Bool::NO];
        let device: Obj = msg_send![&*self.queue, device];
        let metal: *mut AnyObject = msg_send![&*device, newTextureWithDescriptor: &*what, iosurface: &*memory, plane: 0usize];
        let metal: Obj = Retained::from_raw(metal).ok_or("Metal can't read it")?;

        let (tex, fbo) = (gl.create_texture()?, gl.create_framebuffer()?);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        for k in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, glow::NEAREST as i32);
        }
        let ok: Bool = msg_send![&*self.context, texImageIOSurface: &*memory, target: glow::TEXTURE_2D as usize, internalFormat: glow::RGBA as usize, width: w, height: h, format: glow::BGRA as usize, type: glow::UNSIGNED_BYTE as usize, plane: 0u32];
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
        let state = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if !ok.as_bool() || state != glow::FRAMEBUFFER_COMPLETE {
            return Err(format!("OpenGL can't draw on it ({}, {state:#x})", ok.as_bool()));
        }
        Ok(SharedPicture { fbo, tex, metal })
    }

    /// Asks for all of a 120 Hz screen while things move; iOS keeps an app at 60 until something in it says it needs more.
    /// On an iPhone 17 (iOS 27) this was the fastest of five ways: frames drawn on a `CADisplayLink`'s ticks came at 20.
    /// Matches Trial D (`requiresContinuousUpdates = YES`, toggling `setEnabled` here), driven by `Touch` events +
    /// 300 ms holdover as well as `repaint_delay < 50ms` so finger drags (which don't call `request_repaint`) keep 120 Hz active.
    unsafe fn hurry(&mut self, on: bool) {
        if on == self.hurrying {
            return;
        }
        self.hurrying = on;
        if let Some(u) = &self.update {
            let _: () = msg_send![&**u, setEnabled: Bool::new(on)];
        }
    }

    unsafe fn set_foreground(&mut self, on: bool) {
        if on && self.update.is_none() {
            self.update = Self::make_update_link(&self.view);
        }
        if !on {
            self.hurry(false);
        }
    }

    /// Shows what is on the canvas.
    unsafe fn present(&mut self) {
        let (gl, [w, h]) = (&self.gl, self.size.map(|v| v as i32));
        // The GPU gets going on the frame now, rather than once the screen is free.
        // Mandatory on iOS: removing this pre-flush regresses p95 frame time by ~10% (p99 ~2x) on device.
        gl.flush();
        if self.shared.is_empty() {
            return;
        }
        objc2::rc::autoreleasepool(|_| {
            let drawable: Option<Obj> = msg_send![&*self.layer, nextDrawable];
            let Some(drawable) = drawable else { return };
            self.at = (self.at + 1) % self.shared.len();
            let to = &self.shared[self.at];
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(to.fbo));
            // Upside down: OpenGL counts rows from the bottom, Metal from the top.
            gl.blit_framebuffer(0, 0, w, h, 0, h, w, 0, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            // Metal sees what OpenGL has flushed before it.
            gl.flush();
            let target: Obj = msg_send![&*drawable, texture];
            let commands: Obj = msg_send![&*self.queue, commandBuffer];
            let copy: Obj = msg_send![&*commands, blitCommandEncoder];
            let _: () = msg_send![&*copy, copyFromTexture: &*to.metal, toTexture: &*target];
            let _: () = msg_send![&*copy, endEncoding];
            // Shown as part of a Core Animation transaction. On an iPhone 11 Pro (iOS 18.5) frames shown without one come on
            // screen after one refresh and two by turns, 40 a second, even with nothing drawn on them; so they come at 60.
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![&*commands, commit];
            let _: () = msg_send![&*commands, waitUntilScheduled];
            let _: () = msg_send![&*drawable, present];
            let _: () = msg_send![class!(CATransaction), commit];
        });
    }
}

struct Shown {
    window: Arc<Window>,
    surface: Surface,
    painter: egui_glow::Painter,
    batch: batch::Batch,
    input: egui_winit::State,
    info: egui::ViewportInfo,
}

struct Runner {
    proxy: EventLoopProxy<Instant>,
    ctx: egui::Context,
    frame: eframe::Frame,
    app: crate::Shared,
    shown: Option<Shown>,
    /// iOS kills an app that draws while it is in the background.
    background: bool,
    /// When to draw next.
    next: Option<Instant>,
    /// When the last frame was started.
    drew: Instant,
    /// How long after one frame the next may start: just under one refresh of the screen, 60 or 120 a second.
    frame_time: Duration,
    /// Whether a finger is currently touching the screen (touch drags don't call `request_repaint`, so `UIUpdateLink`
    /// must stay in continuous 120 Hz mode while held and briefly after release).
    touch_down: bool,
    active_until: Instant,
}

impl Runner {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("Serafin")).map_err(|e| e.to_string())?);
        let fps: isize = unsafe {
            let screen: Obj = msg_send![class!(UIScreen), mainScreen];
            msg_send![&*screen, maximumFramesPerSecond]
        };
        self.frame_time = Duration::from_secs_f64(0.96 / fps.max(60) as f64);
        SCREEN_HZ.store(fps.max(60) as u32, Relaxed);
        // It asks for frames by the speed of the screen.
        let surface = unsafe { Surface::new(&window)? };
        println!("ios: {} on {}, {:?} at {}", unsafe { surface.gl.get_parameter_string(glow::VERSION) }, unsafe { surface.gl.get_parameter_string(glow::RENDERER) }, window.inner_size(), window.scale_factor());
        let painter = egui_glow::Painter::new(surface.gl.clone(), "", None, false).map_err(|e| e.to_string())?;
        let batch = unsafe { batch::Batch::new(&surface.gl)? };
        let input = egui_winit::State::new(self.ctx.clone(), egui::ViewportId::ROOT, el, Some(window.scale_factor() as f32), None, Some(painter.max_texture_side()));
        let proxy = self.proxy.clone();
        self.ctx.set_request_repaint_callback(move |r| {
            let _ = proxy.send_event(Instant::now() + r.delay.min(Duration::from_secs(3600)));
        });
        let cc = eframe::CreationContext::_new_kittest(self.ctx.clone());
        *self.app.borrow_mut() = Some(App::new(&cc));
        crate::toast::init(&self.ctx);
        crate::tray::set_ctx(Some(self.ctx.clone()));
        watch_keyboard(window.scale_factor());
        files::watch_links();
        let plist_120: bool = unsafe {
            let app: Obj = msg_send![class!(NSBundle), mainBundle];
            let key: Option<Obj> = msg_send![&*app, objectForInfoDictionaryKey: &*NSString::from_str("CADisableMinimumFrameDurationOnPhone")];
            key.is_some_and(|v| {
                let b: Bool = msg_send![&*v, boolValue];
                b.as_bool()
            })
        };
        println!("ios: a screen of {fps} Hz (update_link={}, plist_120hz={plist_120})", surface.update.is_some());
        window.request_redraw();
        self.shown = Some(Shown { window, surface, painter, batch, input, info: Default::default() });
        Ok(())
    }

    fn draw(&mut self) {
        let Some(s) = self.shown.as_mut().filter(|_| !self.background) else { return };
        self.drew = Instant::now();
        {
            use winit::platform::ios::WindowExtIOS;
            static APPLIED: AtomicBool = AtomicBool::new(false);
            let want = BARS_HIDDEN.load(Relaxed);
            if APPLIED.swap(want, Relaxed) != want {
                s.window.set_prefers_status_bar_hidden(want);
                s.window.set_prefers_home_indicator_hidden(want);
            }
            // Neither at first, when the icons go by the system's own light or dark.
            static ICONS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
            let dark = DARK_ICONS.load(Relaxed);
            if ICONS.swap(dark as u8, Relaxed) != dark as u8 {
                use winit::platform::ios::StatusBarStyle as S;
                s.window.set_preferred_status_bar_style(if dark { S::DarkContent } else { S::LightContent });
            }
        }
        let scale = s.window.scale_factor() as f32;
        let e: Edges = unsafe { msg_send![&*s.surface.view, safeAreaInsets] };
        *INSETS.lock().unwrap() = [e.left, e.top, e.right, e.bottom].map(|v| v as f32 * scale);

        let mut raw = s.input.take_egui_input(&s.window);
        // The app keeps clear of the notch by itself (`layout::metrics`) and draws beneath it.
        raw.safe_area_insets = Some(Default::default());
        egui_winit::update_viewport_info(&mut s.info, &self.ctx, &s.window, false);
        raw.viewports.insert(egui::ViewportId::ROOT, s.info.clone());
        let mut app = Carry(self.app.clone());
        app.raw_input_hook(&self.ctx, &mut raw);
        let frame = &mut self.frame;
        let mut out = self.ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx, frame);
            app.ui(ui, frame);
        });
        out.platform_output.commands.retain(|c| match c {
            egui::OutputCommand::CopyText(t) => {
                copy_text(t);
                false
            }
            egui::OutputCommand::OpenUrl(to) => {
                open_url(&to.url);
                false
            }
            _ => true,
        });
        // On a tap in a focused field egui-winit hides and shows the keyboard, to end a composition; iOS has none to end.
        if let Some(ime) = &mut out.platform_output.ime {
            ime.should_interrupt_composition = false;
        }
        // The system field has the keyboard while it is up, and winit's view must not take it back. That also keeps it up
        // when the egui field scrolls out of sight, where egui stops asking for one.
        if text::open() {
            out.platform_output.ime = None;
        }
        s.input.handle_platform_output(&s.window, out.platform_output);
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        unsafe {
            let gl = &s.surface.gl;
            let _: Bool = msg_send![class!(EAGLContext), setCurrentContext: &*s.surface.context];
            let size = s.surface.size;
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, size[0] as i32, size[1] as i32);
            gl.disable(glow::SCISSOR_TEST);
            let [r, g, b, a] = app.clear_color(&self.ctx.global_style().visuals);
            gl.clear_color(r, g, b, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
            for (id, deltas) in out.textures_delta.set.drain() {
                for d in deltas {
                    s.batch.upload(&mut s.painter, id, d);
                }
            }
            s.batch.paint(&mut s.painter, size, out.pixels_per_point, &prims);
            for id in out.textures_delta.free.drain() {
                s.painter.free_texture(id);
            }
            s.surface.present();
        }
        let tidy = system::tidy_volume();
        if let Some(v) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            let now = Instant::now();
            if v.repaint_delay < Duration::from_millis(50) {
                self.active_until = self.active_until.max(now + Duration::from_millis(300));
            }
            unsafe { s.surface.hurry(self.touch_down || now < self.active_until) };
            if let Some(at) = now.checked_add(v.repaint_delay) {
                self.wake_at(at);
            }
        }
        if tidy {
            self.wake_at(Instant::now() + Duration::from_secs(1));
        }
    }

    fn wake_at(&mut self, at: Instant) {
        self.next = Some(self.next.map_or(at, |n| n.min(at)));
    }

    fn save(&self) {
        if let Some(a) = self.app.borrow().as_ref() {
            crate::prefs_file::save(a);
        }
    }
}

impl ApplicationHandler<Instant> for Runner {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.shown.is_none() {
            if let Err(e) = self.start(el) {
                eprintln!("ios: can't start: {e}");
            }
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.save();
    }

    fn memory_warning(&mut self, _: &ActiveEventLoop) {
        if let Some(a) = self.app.borrow_mut().as_mut() {
            a.trim_memory(Some(&self.ctx));
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, at: Instant) {
        self.wake_at(at);
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(s) = self.shown.as_mut() else { return };
        match &event {
            WindowEvent::RedrawRequested => return self.draw(),
            WindowEvent::Occluded(hidden) => {
                self.background = *hidden;
                // Back from the Settings app, perhaps (including Low Power Mode or refresh-rate changes).
                if !*hidden {
                    follow_system_look();
                    let fps: isize = unsafe {
                        let screen: Obj = msg_send![class!(UIScreen), mainScreen];
                        msg_send![&*screen, maximumFramesPerSecond]
                    };
                    self.frame_time = Duration::from_secs_f64(0.96 / fps.max(60) as f64);
                    SCREEN_HZ.store(fps.max(60) as u32, Relaxed);
                    unsafe { s.surface.set_foreground(true) };
                }
                if *hidden {
                    self.touch_down = false;
                    crate::discord_phone::flush_clear();
                    unsafe { s.surface.set_foreground(false) };
                    unsafe { s.surface.gl.finish() };
                }
            }
            WindowEvent::Touch(t) => {
                use winit::event::TouchPhase;
                let now = Instant::now();
                self.active_until = self.active_until.max(now + Duration::from_millis(300));
                match t.phase {
                    TouchPhase::Started | TouchPhase::Moved => {
                        self.touch_down = true;
                        unsafe { s.surface.hurry(true) };
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.touch_down = false;
                    }
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } if !self.background => unsafe { s.surface.resize(&s.window) },
            // winit types the return key as a character.
            WindowEvent::KeyboardInput { event: k, .. } if matches!(&k.logical_key, winit::keyboard::Key::Character(c) if c == "\n") => {
                let pressed = k.state.is_pressed();
                s.input.egui_input_mut().events.push(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
                return self.wake_at(Instant::now());
            }
            _ => {}
        }
        if s.input.on_window_event(&s.window, &event).repaint {
            self.wake_at(Instant::now());
        }
    }

    // Frames are drawn from here and never through winit's `request_redraw`: for this view that is `setNeedsDisplay`,
    // which has UIKit prepare a screen-sized bitmap on the CPU each time, under the GL layer that is actually drawn.
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if self.background {
            // Music plays on without frames, so the queue is moved along from here, as when the desktop is hidden to the tray.
            self.next = None;
            if let Some(a) = self.app.borrow_mut().as_mut() {
                a.headless(&self.ctx);
            }
            return el.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(250)));
        }
        // ponytail: paced by a timer a little ahead of the screen's refresh; `present` waits for the screen when that is too early.
        // On 120 Hz screens, a fresh `UIUpdateLink` tick opens the exact commit window for this refresh, so draw immediately
        // if a frame is already due instead of letting `drew + frame_time` push past the 8.33 ms deadline into the next 60 Hz slot.
        let frame_time = self.frame_time;
        let pace = |drew: Instant, at: Instant| at.max(drew + frame_time);
        let ticked = UPDATE_TICK.swap(false, Relaxed);
        let due_now = self.next.is_some_and(|at| pace(self.drew, at) <= now || (ticked && at <= now && now.saturating_duration_since(self.drew) >= frame_time / 2));
        if due_now {
            self.next = None;
            self.draw();
        }
        let now = Instant::now();
        let mut wake = self.next.map(|at| pace(self.drew, at));
        if let Some(s) = self.shown.as_mut() {
            if s.surface.hurrying && !self.touch_down {
                if now >= self.active_until {
                    unsafe { s.surface.hurry(false) };
                } else {
                    wake = Some(wake.map_or(self.active_until, |w| w.min(self.active_until)));
                }
            }
        }
        el.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

fn copy_text(t: &str) {
    unsafe {
        let board: Obj = msg_send![class!(UIPasteboard), generalPasteboard];
        let _: () = msg_send![&*board, setString: &*NSString::from_str(t)];
    }
}

fn watch_keyboard(scale: f64) {
    let moved = block2::RcBlock::new(move |note: *mut AnyObject| unsafe {
        let info: Option<Obj> = msg_send![note, userInfo];
        let Some(info) = info else { return };
        let end: Option<Obj> = msg_send![&*info, objectForKey: &*NSString::from_str("UIKeyboardFrameEndUserInfoKey")];
        let Some(end) = end else { return };
        let r: CGRect = msg_send![&*end, CGRectValue];
        let screen: Obj = msg_send![class!(UIScreen), mainScreen];
        let all: CGRect = msg_send![&*screen, bounds];
        IME.store((((all.size.height - r.origin.y).max(0.) * scale) as f32).to_bits(), Relaxed);
        wake_ui();
    });
    unsafe {
        let centre: Obj = msg_send![class!(NSNotificationCenter), defaultCenter];
        let none: Option<&AnyObject> = None;
        let watch: Obj = msg_send![&*centre, addObserverForName: &*NSString::from_str("UIKeyboardWillChangeFrameNotification"), object: none, queue: none, usingBlock: &*moved];
        std::mem::forget(watch);
    }
}

/// Without this the mute switch silences music, and it stops when the app leaves the screen.
fn play_like_a_music_app() {
    unsafe {
        let session: Obj = msg_send![class!(AVAudioSession), sharedInstance];
        let none: *mut *mut AnyObject = std::ptr::null_mut();
        let set: Bool = msg_send![&*session, setCategory: &*NSString::from_str("AVAudioSessionCategoryPlayback"), error: none];
        let on: Bool = msg_send![&*session, setActive: Bool::YES, error: none];
        if !set.as_bool() || !on.as_bool() {
            eprintln!("ios: no playback session");
        }
    }
}

pub fn run(stream: Stream) {
    let _ = STREAM.set(stream);
    // The app's own folder is read-only but for Documents and Library.
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let (docs, support) = (home.join("Documents"), home.join("Library/Application Support"));
    std::env::set_var("XDG_CONFIG_HOME", &support);
    std::env::set_var("XDG_DATA_HOME", &support);
    std::env::set_var("XDG_CACHE_HOME", home.join("Library/Caches"));
    for d in [&docs, &support] {
        let _ = std::fs::create_dir_all(d);
    }
    // Nothing shows an app's output on a phone; the Files app shows this. The run before is kept, for what a crash said.
    let log = docs.join("serafin.log");
    let _ = std::fs::rename(&log, docs.join("serafin-previous.log"));
    if let Ok(f) = std::fs::File::create(&log) {
        use std::os::fd::AsRawFd;
        unsafe {
            dup2(f.as_raw_fd(), 1);
            dup2(f.as_raw_fd(), 2);
        }
    }
    play_like_a_music_app();
    system::watch_audio();
    let el = match EventLoop::<Instant>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => return eprintln!("ios: event loop: {e}"),
    };
    let now = Instant::now();
    let mut runner = Runner { proxy: el.create_proxy(), ctx: Default::default(), frame: eframe::Frame::_new_kittest(), app: Rc::default(), shown: None, background: false, next: None, drew: now, frame_time: Duration::from_millis(16), touch_down: false, active_until: now };
    if let Err(e) = el.run_app(&mut runner) {
        eprintln!("ios: {e}");
    }
}

/// A service's own sign-in page, over the sheet `phone/login_sheet.rs` draws; what `Login.kt` is on Android.
mod login {
    use super::*;
    use std::{cell::RefCell, sync::atomic::{AtomicBool, AtomicI32}};

    const YT_START: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
    const SC_START: &str = "https://soundcloud.com/signin";
    /// SoundCloud's phone site signs in without the cookie this looks for.
    const SC_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";
    const YT_JS: &str = "JSON.stringify({v:(window.ytcfg&&ytcfg.get('VISITOR_DATA'))||null,d:(window.ytcfg&&ytcfg.get('DATASYNC_ID'))||null,l:(window.ytcfg&&ytcfg.get('LOGGED_IN'))||false})";

    #[derive(Clone)]
    struct Ask {
        service: String,
        page: String,
        url: String,
        token: String,
    }

    /// Asked for from any thread, opened by the next frame.
    static ASK: Mutex<Option<Ask>> = Mutex::new(None);
    /// 0 running, 1 done, 2 closed without finishing.
    static STATE: AtomicI32 = AtomicI32::new(2);
    /// The credentials are on their way to the engine, or there.
    static POSTED: AtomicBool = AtomicBool::new(false);

    struct Page {
        web: Obj,
        ask: Ask,
        looked: Instant,
    }

    thread_local! {
        static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
    }

    pub fn start_login(service: &str, page: &str, url: &str, token: &str) -> Result<(), String> {
        STATE.store(0, Relaxed);
        POSTED.store(false, Relaxed);
        *ASK.lock().unwrap() = Some(Ask { service: service.into(), page: page.into(), url: url.into(), token: token.into() });
        crate::phone::login_begin(service);
        Ok(())
    }

    /// Blocking: shows the page and waits for it to finish.
    pub fn sign_in(service: &str, url: &str, token: &str) -> Result<(), String> {
        start_login(service, "", url, token)?;
        for _ in 0..(20 * 60 * 3) {
            match login_state() {
                0 => std::thread::sleep(Duration::from_millis(333)),
                1 => return Ok(()),
                _ => return Err("sign-in cancelled".into()),
            }
        }
        Err("sign-in timed out".into())
    }

    pub fn login_state() -> i32 {
        STATE.load(Relaxed)
    }

    pub fn finish_login(ok: bool) {
        let _ = STATE.compare_exchange(0, if ok { 1 } else { 2 }, Relaxed, Relaxed);
    }

    /// The site the page is on. UI thread, like all below.
    pub fn login_host() -> String {
        PAGE.with_borrow(|p| p.as_ref().and_then(|p| unsafe { host(&p.web) })).unwrap_or_default()
    }

    unsafe fn host(web: &AnyObject) -> Option<String> {
        let url: Option<Obj> = msg_send![web, URL];
        let host: Option<Retained<NSString>> = msg_send![&*url?, host];
        host.map(|h| h.to_string())
    }

    pub fn close_login() {
        if let Some(p) = PAGE.take() {
            unsafe {
                let _: () = msg_send![&*p.web, stopLoading];
                let _: () = msg_send![&*p.web, removeFromSuperview];
            }
        }
    }

    /// Puts the page at `r`, in pixels, where its sheet has it at rest, `dy` further down for now.
    pub fn place_login(r: egui::Rect, dy: f32, show: bool) {
        if let Some(ask) = ASK.lock().unwrap().take() {
            close_login();
            match unsafe { open(&ask) } {
                Some(web) => PAGE.set(Some(Page { web, ask, looked: Instant::now() })),
                None => finish_login(false),
            }
        }
        PAGE.with_borrow_mut(|p| {
            let Some(p) = p else { return };
            unsafe {
                let screen: Obj = msg_send![class!(UIScreen), mainScreen];
                let k: CGFloat = msg_send![&*screen, scale];
                let at = CGRect { origin: CGPoint { x: r.min.x as f64 / k, y: (r.min.y + dy) as f64 / k }, size: CGSize { width: r.width() as f64 / k, height: r.height() as f64 / k } };
                let _: () = msg_send![&*p.web, setFrame: at];
                let _: () = msg_send![&*p.web, setHidden: Bool::new(!show)];
                if p.looked.elapsed() > Duration::from_millis(700) && login_state() == 0 && !POSTED.load(Relaxed) {
                    p.looked = Instant::now();
                    look(p);
                }
            }
        });
    }

    unsafe fn open(ask: &Ask) -> Option<Obj> {
        let config: Obj = msg_send![class!(WKWebViewConfiguration), new];
        // Kept in memory only, so every sign-in starts signed out.
        let store: Obj = msg_send![class!(WKWebsiteDataStore), nonPersistentDataStore];
        let _: () = msg_send![&*config, setWebsiteDataStore: &*store];
        // An iPad's web view asks for desktop pages but leaves Safari's name off its user agent, and YouTube Music turns
        // that away as an unsupported browser. With the name it sends what Safari there sends. The iPhone's own is
        // accepted, so it stays.
        if crate::ios::device() == "iPad" {
            let this: Obj = msg_send![class!(UIDevice), currentDevice];
            let version: Retained<NSString> = msg_send![&*this, systemVersion];
            let safari = NSString::from_str(&format!("Version/{version} Safari/605.1.15"));
            let _: () = msg_send![&*config, setApplicationNameForUserAgent: &*safari];
        }
        let web: *mut AnyObject = msg_send![class!(WKWebView), alloc];
        let web: *mut AnyObject = msg_send![web, initWithFrame: CGRect::default(), configuration: &*config];
        let web: Obj = Retained::from_raw(web)?;
        let layer: Obj = msg_send![&*web, layer];
        let _: () = msg_send![&*layer, setCornerRadius: 18 as CGFloat];
        let _: () = msg_send![&*layer, setMasksToBounds: Bool::YES];
        let page = match ask.service.as_str() {
            "youtube" => YT_START,
            "soundcloud" => {
                let _: () = msg_send![&*web, setCustomUserAgent: &*NSString::from_str(SC_UA)];
                SC_START
            }
            _ => &ask.page,
        };
        let url: Option<Obj> = msg_send![class!(NSURL), URLWithString: &*NSString::from_str(page)];
        let request: Obj = msg_send![class!(NSURLRequest), requestWithURL: &*url?];
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let window: Option<Obj> = msg_send![&*app, keyWindow];
        let _: () = msg_send![&*window?, addSubview: &*web];
        let _: Option<Obj> = msg_send![&*web, loadRequest: &*request];
        Some(web)
    }

    /// Whether the page is signed in by now.
    unsafe fn look(p: &Page) {
        let ask = p.ask.clone();
        match ask.service.as_str() {
            "youtube" if host(&p.web).as_deref() == Some("music.youtube.com") => {
                let web = p.web.clone();
                let read = block2::RcBlock::new(move |found: *mut AnyObject, _: *mut AnyObject| {
                    if found.is_null() {
                        return;
                    }
                    let text: Retained<NSString> = msg_send![found, description];
                    let v: serde_json::Value = serde_json::from_str(&text.to_string()).unwrap_or_default();
                    if v["l"] != true || v["v"].as_str().is_none_or(str::is_empty) {
                        return;
                    }
                    let ask = ask.clone();
                    cookies(&web, move |all| {
                        // What a browser would send to music.youtube.com.
                        let ours = all.iter().filter(|c| matches!(c.0.trim_start_matches('.'), "youtube.com" | "music.youtube.com"));
                        let cookie = ours.map(|c| format!("{}={}", c.1, c.2)).collect::<Vec<_>>().join("; ");
                        if cookie.contains("SAPISID=") {
                            post(&ask, "/auth/youtube", serde_json::json!({ "cookie": cookie, "visitorData": v["v"], "dataSyncId": v["d"] }));
                        }
                    });
                });
                let _: () = msg_send![&*p.web, evaluateJavaScript: &*NSString::from_str(YT_JS), completionHandler: &*read];
            }
            "soundcloud" => cookies(&p.web, move |all| {
                let token = all.iter().find(|c| c.0.trim_start_matches('.').ends_with("soundcloud.com") && c.1 == "oauth_token").map(|c| c.2.trim_matches('"'));
                if let Some(t) = token.filter(|t| !matches!(*t, "" | "null" | "undefined" | "deleted")) {
                    post(&ask, "/auth/soundcloud", serde_json::json!({ "token": t }));
                }
            }),
            _ => {}
        }
    }

    /// Every cookie of the page's store as (domain, name, value).
    unsafe fn cookies(web: &AnyObject, then: impl Fn(Vec<(String, String, String)>) + 'static) {
        let config: Obj = msg_send![web, configuration];
        let store: Obj = msg_send![&*config, websiteDataStore];
        let jar: Obj = msg_send![&*store, httpCookieStore];
        let read = block2::RcBlock::new(move |list: *mut AnyObject| {
            let n: usize = msg_send![list, count];
            let all = (0..n).map(|i| {
                let c: Obj = msg_send![list, objectAtIndex: i];
                let (domain, name, value): (Retained<NSString>, Retained<NSString>, Retained<NSString>) = (msg_send![&*c, domain], msg_send![&*c, name], msg_send![&*c, value]);
                (domain.to_string(), name.to_string(), value.to_string())
            });
            then(all.collect());
        });
        let _: () = msg_send![&*jar, getAllCookies: &*read];
    }

    fn post(ask: &Ask, path: &str, body: serde_json::Value) {
        if POSTED.swap(true, Relaxed) {
            return;
        }
        let (url, token) = (format!("{}{path}", ask.url), ask.token.clone());
        std::thread::spawn(move || match ureq::post(&url).set("X-Metrolist-Token", &token).send_json(body) {
            Ok(_) => finish_login(true),
            Err(e) => {
                // Only the status: the error itself could carry more than belongs in a log.
                eprintln!("ios: sign-in turned down ({})", e.into_response().map_or(0, |r| r.status()));
                std::thread::sleep(Duration::from_secs(3));
                POSTED.store(false, Relaxed);
            }
        });
    }
}

/// What `android.rs` and `Host.kt` do for Android: the same names, so the app asks either phone alike.
mod system {
    use super::*;
    use crate::media::Cmd;
    use crate::phone::output_ui::{BtForm, OutputDevice, OutputKind};
    use std::{cell::RefCell, sync::atomic::AtomicBool};

    extern "C" {
        fn UIImageWriteToSavedPhotosAlbum(image: *const AnyObject, target: *const AnyObject, action: *const c_void, context: *const c_void);
    }

    static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
    static PLAYING: AtomicBool = AtomicBool::new(false);
    /// Whether an interruption stopped music that should come back.
    static RESUME: AtomicBool = AtomicBool::new(false);

    pub fn set_playing(on: bool) {
        PLAYING.store(on, Relaxed);
    }

    /// Offers "Favorite" in the system's player for the current song (`None`: there is none) and says whether it is one.
    /// iOS decides where that shows, if anywhere.
    pub fn set_liked(liked: Option<bool>) {
        static WAS: Mutex<Option<Option<bool>>> = Mutex::new(None);
        let mut was = WAS.lock().unwrap();
        if *was == Some(liked) {
            return;
        }
        unsafe {
            let centre: Obj = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
            let like: Obj = msg_send![&*centre, likeCommand];
            if was.is_none() {
                let title = NSString::from_str("Favorite");
                let _: () = msg_send![&*like, setLocalizedTitle: &*title];
                let _: () = msg_send![&*like, setLocalizedShortTitle: &*title];
                // 0 is MPRemoteCommandHandlerStatusSuccess.
                let tapped = block2::RcBlock::new(|_: *mut AnyObject| -> isize {
                    push(Cmd::Like);
                    0
                });
                let _: Option<Obj> = msg_send![&*like, addTargetWithHandler: &*tapped];
            }
            let _: () = msg_send![&*like, setEnabled: Bool::new(liked.is_some())];
            let _: () = msg_send![&*like, setActive: Bool::new(liked == Some(true))];
        }
        *was = Some(liked);
    }

    pub fn take_cmds() -> Vec<Cmd> {
        std::mem::take(&mut CMDS.lock().unwrap())
    }

    fn push(cmd: Cmd) {
        CMDS.lock().unwrap().push(cmd);
        wake_ui();
    }

    unsafe fn session() -> Obj {
        msg_send![class!(AVAudioSession), sharedInstance]
    }

    unsafe fn number(info: &AnyObject, key: &str) -> usize {
        let n: Option<Obj> = msg_send![info, objectForKey: &*NSString::from_str(key)];
        n.map_or(0, |n| msg_send![&*n, unsignedIntegerValue])
    }

    unsafe fn observe(name: &str, then: impl Fn(&AnyObject) + 'static) {
        let block = block2::RcBlock::new(move |note: *mut AnyObject| {
            let info: Option<Obj> = msg_send![note, userInfo];
            if let Some(info) = info {
                then(&info);
            }
        });
        let centre: Obj = msg_send![class!(NSNotificationCenter), defaultCenter];
        let none: Option<&AnyObject> = None;
        let watch: Obj = msg_send![&*centre, addObserverForName: &*NSString::from_str(name), object: none, queue: none, usingBlock: &*block];
        std::mem::forget(watch);
    }

    /// Calls and alarms pause the music and give it back; pulled-out headphones only pause it.
    pub fn watch_audio() {
        unsafe {
            observe("AVAudioSessionInterruptionNotification", |info| {
                // 1 is "began", 0 "ended"; bit 1 of the options says music may carry on.
                if number(info, "AVAudioSessionInterruptionTypeKey") == 1 {
                    RESUME.store(PLAYING.load(Relaxed), Relaxed);
                    push(Cmd::Noisy);
                } else if RESUME.swap(false, Relaxed) && number(info, "AVAudioSessionInterruptionOptionKey") & 1 != 0 {
                    let none: *mut *mut AnyObject = std::ptr::null_mut();
                    let _: Bool = msg_send![&*session(), setActive: Bool::YES, error: none];
                    push(Cmd::Play);
                }
            });
            // 2 is "the old device is gone".
            observe("AVAudioSessionRouteChangeNotification", |info| {
                if number(info, "AVAudioSessionRouteChangeReasonKey") == 2 {
                    push(Cmd::Noisy);
                }
            });
        }
    }

    unsafe fn views(of: &AnyObject) -> Vec<Obj> {
        let all: Obj = msg_send![of, subviews];
        let n: usize = msg_send![&*all, count];
        (0..n).map(|i| msg_send![&*all, objectAtIndex: i]).collect()
    }

    /// Puts an all but invisible system control on the window: iOS takes a hidden one as not there.
    unsafe fn add_control(class: &objc2::runtime::AnyClass) -> Option<Obj> {
        let view: *mut AnyObject = msg_send![class, alloc];
        let view: *mut AnyObject = msg_send![view, initWithFrame: CGRect { origin: CGPoint { x: 0., y: 0. }, size: CGSize { width: 1., height: 1. } }];
        let view: Obj = Retained::from_raw(view)?;
        let _: () = msg_send![&*view, setAlpha: 0.01 as CGFloat];
        let _: () = msg_send![&*view, setUserInteractionEnabled: Bool::NO];
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let window: Option<Obj> = msg_send![&*app, keyWindow];
        let _: () = msg_send![&*window?, addSubview: &*view];
        Some(view)
    }

    thread_local! {
        /// The system's volume view and when the app last drew its own slider.
        static VOLUME: RefCell<Option<(Obj, Instant)>> = const { RefCell::new(None) };
        static ROUTES: RefCell<Option<Obj>> = const { RefCell::new(None) };
    }

    /// The phone's volume, 0..=1. While this is asked for, iOS leaves out its own volume overlay. UI thread.
    pub fn system_volume() -> f32 {
        VOLUME.with_borrow_mut(|v| match v {
            Some((_, seen)) => *seen = Instant::now(),
            None => *v = unsafe { add_control(class!(MPVolumeView)) }.map(|view| (view, Instant::now())),
        });
        unsafe { msg_send![&*session(), outputVolume] }
    }

    /// iOS has no call that sets the volume, so this moves the slider inside the system's volume view.
    pub fn set_system_volume(to: f32) {
        system_volume();
        VOLUME.with_borrow(|v| {
            let Some((view, _)) = v else { return };
            unsafe {
                for sub in views(view) {
                    let slider: Bool = msg_send![&*sub, isKindOfClass: class!(UISlider)];
                    if slider.as_bool() {
                        let _: () = msg_send![&*sub, setValue: to.clamp(0., 1.)];
                        // UIControlEventValueChanged.
                        let _: () = msg_send![&*sub, sendActionsForControlEvents: 1usize << 12];
                    }
                }
            }
        });
    }

    /// Takes the volume view away once the slider is off screen, so the system's overlay comes back. True while it is up.
    pub(super) fn tidy_volume() -> bool {
        VOLUME.with_borrow_mut(|v| {
            if v.as_ref().is_some_and(|(_, seen)| seen.elapsed() > Duration::from_millis(600)) {
                if let Some((view, _)) = v.take() {
                    let _: () = unsafe { msg_send![&*view, removeFromSuperview] };
                }
            }
            v.is_some()
        })
    }

    /// Where the sound goes. iOS lists only that, and changing it is AirPlay's picker.
    pub fn outputs() -> Vec<OutputDevice> {
        unsafe {
            let route: Obj = msg_send![&*session(), currentRoute];
            let ports: Obj = msg_send![&*route, outputs];
            let port: Option<Obj> = msg_send![&*ports, firstObject];
            let Some(port) = port else { return Vec::new() };
            let kind: Retained<NSString> = msg_send![&*port, portType];
            let name: Retained<NSString> = msg_send![&*port, portName];
            let kind = match kind.to_string().as_str() {
                "Speaker" | "Receiver" => OutputKind::Phone,
                "Headphones" => OutputKind::Wired,
                k if k.starts_with("Bluetooth") => OutputKind::Bluetooth,
                "USBAudio" => OutputKind::Usb,
                "HDMIOutput" => OutputKind::Hdmi,
                _ => OutputKind::Other,
            };
            vec![OutputDevice { id: 0, kind, form: BtForm::Unknown, active: true, name: if kind == OutputKind::Phone { String::new() } else { name.to_string() } }]
        }
    }

    /// Opens the AirPlay list by pressing the button of the system's route picker.
    pub fn airplay() {
        ROUTES.with_borrow_mut(|r| unsafe {
            if r.is_none() {
                *r = add_control(class!(AVRoutePickerView));
            }
            for sub in r.as_ref().map(|v| views(v)).unwrap_or_default() {
                let button: Bool = msg_send![&*sub, isKindOfClass: class!(UIButton)];
                if button.as_bool() {
                    // UIControlEventTouchUpInside.
                    let _: () = msg_send![&*sub, sendActionsForControlEvents: 1usize << 6];
                }
            }
        });
    }

    /// Takes Android's `HapticFeedbackConstants`, as `phone/gesture.rs` speaks them.
    pub fn haptic(kind: i32) {
        unsafe {
            // Clock tick and subtle detent: the picker-wheel click.
            if matches!(kind, 4 | 27) {
                let g: Obj = msg_send![class!(UISelectionFeedbackGenerator), new];
                let _: () = msg_send![&*g, selectionChanged];
                return;
            }
            // UIImpactFeedbackStyle: light, medium, heavy.
            let style: isize = match kind {
                26 => 0,
                16 => 1,
                _ => 2,
            };
            let g: *mut AnyObject = msg_send![class!(UIImpactFeedbackGenerator), alloc];
            let g: *mut AnyObject = msg_send![g, initWithStyle: style];
            if let Some(g) = Retained::from_raw(g) {
                let _: () = msg_send![&*g, impactOccurred];
            }
        }
    }

    /// Keeps the screen from timing out. UI thread.
    pub fn set_awake(on: bool) {
        static ON: AtomicBool = AtomicBool::new(false);
        if ON.swap(on, Relaxed) != on {
            unsafe {
                let app: Obj = msg_send![class!(UIApplication), sharedApplication];
                let _: () = msg_send![&*app, setIdleTimerDisabled: Bool::new(on)];
            }
        }
    }

    unsafe fn picture(bytes: &[u8]) -> Option<Obj> {
        let data: Obj = msg_send![class!(NSData), dataWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len()];
        msg_send![class!(UIImage), imageWithData: &*data]
    }

    pub fn copy_image(bytes: &[u8]) -> bool {
        unsafe {
            let Some(image) = picture(bytes) else { return false };
            let board: Obj = msg_send![class!(UIPasteboard), generalPasteboard];
            let _: () = msg_send![&*board, setImage: &*image];
            true
        }
    }

    /// Into Photos. The first time, iOS asks, and saves once allowed.
    pub fn save_image(bytes: &[u8]) -> bool {
        unsafe {
            // For "add only" (1): 1 is restricted, 2 denied.
            let status: isize = msg_send![class!(PHPhotoLibrary), authorizationStatusForAccessLevel: 1isize];
            let Some(image) = picture(bytes).filter(|_| !matches!(status, 1 | 2)) else { return false };
            UIImageWriteToSavedPhotosAlbum(&*image, std::ptr::null(), std::ptr::null(), std::ptr::null());
            true
        }
    }

    /// `which` as in `logo3d::NAMES`; Glass is the app's own icon. iOS tells the user itself when it changes. UI thread.
    pub fn set_app_icon(which: u8) {
        let name = match which {
            0 => Some(NSString::from_str("flat")),
            1 => Some(NSString::from_str("metal")),
            2 => Some(NSString::from_str("fuzzy")),
            4 => Some(NSString::from_str("PurpleIcon")),
            _ => None,
        };
        unsafe {
            let app: Obj = msg_send![class!(UIApplication), sharedApplication];
            let now: Option<Retained<NSString>> = msg_send![&*app, alternateIconName];
            if now.map(|n| n.to_string()) == name.as_ref().map(|n| n.to_string()) {
                return;
            }
            let done = block2::RcBlock::new(|error: *mut AnyObject| {
                if !error.is_null() {
                    eprintln!("ios: the icon stayed as it was");
                }
            });
            let _: () = msg_send![&*app, setAlternateIconName: name.as_deref(), completionHandler: &*done];
        }
    }
}
