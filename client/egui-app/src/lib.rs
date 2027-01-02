//! Serafin desktop client on egui/eframe. Layout shell only.

#[macro_use]
mod gfx;
mod fonts;
mod glass;
pub mod liquid;
mod about;
mod about_banner;
mod app;
mod arrive;
#[cfg(feature = "testctl")]
mod testctl;
mod audio;
mod eq;
mod fade_gl;
mod eq_pad;
mod eq_panel;
mod cache;
mod covers;
mod svg;
mod system_theme;
mod connect;
mod history;
mod scrobble;
mod sleep;
mod backend;
mod data;
mod downloads;
mod local;
mod local_page;
mod remux;
mod discord;
// The phones' side of `discord`; built everywhere so the PC build checks and tests it.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
mod discord_phone;
#[allow(dead_code)]
mod discord_web;
mod notify;
mod onboarding;
mod openlink;
mod live;
mod library;
mod link;
mod logo3d;
mod media;
mod menu;
mod modal;
mod page;
mod finish;
mod float;
mod palette;
mod party;
mod room_engine;
mod party_bubbles;
mod party_net;
mod profile;
mod radio_cover;
mod phone;
mod player;
mod playlist;
mod lyrics_sync;
mod search_sync;
mod settings;
mod settings_sync;
mod settings_window;
mod shuffle;
mod sources;
mod spotify;
mod sync;
mod remote;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod prof;
mod syncplay;
mod stats;
mod theme;
mod tip;
mod undo;
mod toast;
mod tray;
mod update;
mod viewer;
#[cfg(feature = "video")]
mod video;
mod viz;
mod wrapped;
mod wrapped_cover;
mod viz_gl;
mod viz_pm;
mod viz_thread;

use eframe::egui;
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

type Shared = Rc<RefCell<Option<app::App>>>;

/// Every size text is ever drawn at adds its glyphs to the atlas, and a press or a swipe draws a new size each frame. egui starts
/// over only at 80% of a square: at 8192 wide that is 256 MB, held once by egui and once by the GPU. A changed width starts it
/// over too; it only ever changes by one.
#[derive(Clone, Copy)]
struct AtlasReset {
    /// What the GPU allows, sent with the first frame only.
    side: usize,
    narrower: bool,
    /// Rows the atlas may have: 32 MB at first, doubled when what is on screen needs more than that.
    limit: usize,
    at: f64,
}

impl Default for AtlasReset {
    fn default() -> Self {
        Self { side: 0, narrower: false, limit: 512, at: f64::NEG_INFINITY }
    }
}

impl AtlasReset {
    fn narrower(&mut self, rows: usize, now: f64) -> bool {
        if rows > self.limit {
            if now - self.at < 0.5 {
                self.limit *= 2;
            } else {
                self.narrower = !self.narrower;
                self.at = now;
            }
        }
        self.narrower
    }
}

/// The clock the app sees, in seconds: egui starts one at zero with every window, but `App` outlives them and keeps times. An open
/// popup from the last window's time would never fade in, and hold the screen unseen.
#[derive(Default)]
struct Clock {
    base: f64,
    last: f64,
}

impl Clock {
    /// A new window opened: go on from where the last one stopped.
    fn window(&mut self) {
        self.base = self.last;
    }

    fn at(&mut self, window: f64) -> f64 {
        self.last = self.base + window;
        self.last
    }
}

static CLOCK: std::sync::Mutex<Clock> = std::sync::Mutex::new(Clock { base: 0., last: 0. });

#[cfg(test)]
#[test]
fn a_new_window_does_not_turn_the_clock_back() {
    let mut c = Clock::default();
    assert_eq!((c.at(3.), c.at(500.)), (3., 500.));
    c.window();
    assert_eq!((c.at(0.), c.at(2.)), (500., 502.));
}

/// Lends the one long-lived `App` to each window eframe creates; eframe drops what it is given when a window closes.
struct Carry(Shared);

impl eframe::App for Carry {
    fn clear_color(&self, v: &egui::Visuals) -> [f32; 4] {
        self.0.borrow().as_ref().map_or([0.; 4], |a| eframe::App::clear_color(a, v))
    }

    fn save(&mut self, s: &mut dyn eframe::Storage) {
        if let Some(a) = self.0.borrow_mut().as_mut() {
            eframe::App::save(a, s);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, f: &mut eframe::Frame) {
        if let Some(a) = self.0.borrow_mut().as_mut() {
            eframe::App::logic(a, ctx, f);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(feature = "testctl")]
        testctl::input(raw);
        raw.time = raw.time.map(|t| CLOCK.lock().unwrap().at(t));
        system_theme::fill(ctx, raw);
        // egui makes the font atlas this wide, and uploads and copies it by whole rows: at a phone GPU's 16384 that is 16 MB
        // for 256 rows of glyphs.
        let rows = if ctx.cumulative_pass_nr() > 0 { ctx.fonts(|f| f.font_image_size()[1]) } else { 0 };
        let now = raw.time.unwrap_or(0.);
        let sent = raw.max_texture_side;
        raw.max_texture_side = ctx.data_mut(|d| {
            let a = d.get_temp_mut_or_default::<AtlasReset>(egui::Id::NULL);
            a.side = sent.map_or(a.side, |s| s.min(8192));
            let narrower = a.narrower(rows, now);
            (a.side > 0).then(|| a.side - narrower as usize)
        });
        if phone::is_phone() {
            hover_before_tap(ctx, raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, f: &mut eframe::Frame) {
        #[cfg(target_os = "android")]
        android::frame();
        #[cfg(feature = "testctl")]
        testctl::frame(ui.ctx(), f);
        if let Some(a) = self.0.borrow_mut().as_mut() {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            prof::begin(ui, f);
            eframe::App::ui(a, ui, f);
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            prof::end(a, ui.ctx(), f);
        }
    }
}

thread_local! {
    /// Input held back after a touch landed somewhere new, and the frames left to hold it.
    static HELD: std::cell::RefCell<(Vec<egui::Event>, u8)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// A touch arrives as hover and press in one go, so anything drawn only while hovered (a play badge, a row's buttons) does not exist
/// yet when the press is hit-tested and the first tap only "hovers" it. The press (with whatever follows it) waits a frame, so
/// those widgets are there to take it.
fn hover_before_tap(ctx: &egui::Context, raw: &mut egui::RawInput) {
    HELD.with_borrow_mut(|(held, wait)| {
        let mut new = std::mem::take(&mut raw.events);
        if !held.is_empty() {
            if *wait > 0 {
                *wait -= 1;
                held.append(&mut new);
                ctx.request_repaint();
                return;
            }
            raw.events = std::mem::take(held);
        }
        let mut rest = new.into_iter();
        while let Some(e) = rest.next() {
            let fresh = matches!(&e, egui::Event::PointerButton { pressed: true, pos, .. } if ctx.input(|i| i.pointer.latest_pos()).is_none_or(|p| p.distance(*pos) > 1.));
            if fresh {
                held.push(e);
                held.extend(rest);
                *wait = 1;
                ctx.request_repaint();
                return;
            }
            raw.events.push(e);
        }
    });
}

#[cfg(not(target_os = "ios"))]
pub fn run() -> eframe::Result {
    // glibc keeps freed blocks of up to 32 MB for itself once a few that size have come and gone, which every decoded cover
    // is. Fixed thresholds hand them back: about 50 MB less after some browsing. Not lower: at 256 KB / 1 MB the buffers
    // egui frees every frame went back and forth too, for a third more CPU.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_MMAP_THRESHOLD: i32 = -3;
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 1 << 20);
            mallopt(M_TRIM_THRESHOLD, 8 << 20);
        }
    }
    tray::start(if cfg!(feature = "testctl") { None } else { tray::acquire() });
    let app: Shared = Rc::default();
    let icon = image::load_from_memory(include_bytes!("../assets/logo/serafin-app-icon.png")).expect("bundled app icon").into_rgba8();
    let icon = egui::IconData { width: icon.width(), height: icon.height(), rgba: icon.into_raw() };
    'main: loop {
        let setup = !phone::is_phone() && app.borrow().as_ref().map_or_else(onboarding::due, |a| a.in_setup());
        let view = egui::ViewportBuilder::default();
        let opts = eframe::NativeOptions {
            system_font_fallback: false,
            // Asked for by hand, setup must not open at the size the window was left at.
            persist_window: std::env::var_os("SERAFIN_ONBOARDING").is_none(),
            // Setup only: it would override where the app's window was left. Windows opens new windows at the top left.
            centered: setup,
            viewport: if setup { view.with_max_inner_size(onboarding::WINDOW) } else { view }
                .with_icon(icon.clone())
                .with_title("Serafin")
                .with_transparent(true) // fixed at window creation; stays opaque unless the opacity setting lowers the surfaces' alpha
                .with_app_id("serafin")
                .with_inner_size(if phone::is_phone() { phone::DEV_SIZE } else if setup { onboarding::WINDOW.into() } else { [1280., 800.] })
                .with_min_inner_size(if phone::is_phone() { [300., 400.] } else if setup { onboarding::WINDOW.into() } else { [800., 560.] }), // grown with the interface scale by `settings::set_scale`
            ..Default::default()
        };
        let shared = app.clone();
        eframe::run_native("Serafin", opts, Box::new(move |cc| {
            // The scrutinee's borrow lasts the whole `match`, so create the app outside it.
            let mut slot = shared.borrow_mut();
            match slot.as_mut() {
                Some(a) => a.rebind(cc),
                None => *slot = Some(app::App::new(cc)),
            }
            drop(slot);
            // eframe restores the last window state, fullscreen included; never start that way.
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            toast::init(&cc.egui_ctx);
            tray::set_ctx(Some(cc.egui_ctx.clone()));
            Ok(Box::new(Carry(shared.clone())))
        }))?;
        tray::set_ctx(None);
        if !tray::hidden() {
            break;
        }
        // Window closed to the tray: keep playing until it is asked for again or the tray quits.
        let ctx = egui::Context::default();
        loop {
            if tray::quitting() {
                break 'main;
            }
            if tray::take_show() {
                continue 'main;
            }
            if app.borrow().as_ref().is_some_and(|a| a.float) {
                let show = Rc::new(Cell::new(false));
                let (shared, flag) = (app.clone(), show.clone());
                tray::set_mini(true);
                let opts = eframe::NativeOptions { viewport: float::viewport(), system_font_fallback: false, ..Default::default() };
                eframe::run_native("Serafin mini", opts, Box::new(move |cc| {
                    if let Some(a) = shared.borrow_mut().as_mut() {
                        a.rebind(cc);
                    }
                    toast::init(&cc.egui_ctx);
                    tray::set_ctx(Some(cc.egui_ctx.clone()));
                    Ok(Box::new(float::Mini::new(shared.clone(), flag)))
                }))?;
                tray::set_mini(false);
                tray::set_ctx(None);
                if let Some(a) = app.borrow_mut().as_mut() {
                    a.float = false;
                }
                if tray::quitting() || (!show.get() && !tray::hide_on_close()) {
                    break 'main; // closed the mini player with no tray to bring anything back
                }
                if show.get() {
                    continue 'main;
                }
                continue;
            }
            if let Some(a) = app.borrow_mut().as_mut() {
                a.headless(&ctx);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    backend::stop();
    Ok(())
}

#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(any(target_os = "android", target_os = "ios"))]
mod prefs_file;
/// What the phone UI asks of the system, under one name on both phones.
#[cfg(target_os = "android")]
use android as host;
#[cfg(target_os = "ios")]
use ios as host;
/// The system pickers over JNI (`android::pick`). Saving goes through `android::save_image` instead.
#[cfg(target_os = "android")]
mod rfd {
    use std::path::PathBuf;
    #[derive(Default)]
    pub struct FileDialog;
    impl FileDialog {
        pub fn new() -> Self { Self }
        pub fn set_title(self, _: &str) -> Self { self }
        pub fn add_filter(self, _: &str, _: &[&str]) -> Self { self }
        pub fn pick_file(self) -> Option<PathBuf> { crate::android::pick("image") }
    }
}

/// The photo picker, and for a folder the one Serafin has in the Files app: apps can't keep reading any other.
#[cfg(target_os = "ios")]
mod rfd {
    use std::path::PathBuf;
    #[derive(Default)]
    pub struct FileDialog;
    impl FileDialog {
        pub fn new() -> Self { Self }
        pub fn set_title(self, _: &str) -> Self { self }
        pub fn add_filter(self, _: &str, _: &[&str]) -> Self { self }
        pub fn pick_file(self) -> Option<PathBuf> { crate::ios::pick_image() }
        pub fn pick_folder(self) -> Option<PathBuf> { crate::ios::music_folder() }
    }
}

#[cfg(test)]
mod atlas_tests {
    #[test]
    fn atlas_starts_over_but_never_in_a_loop() {
        let mut a = super::AtlasReset::default();
        assert!(!a.narrower(512, 0.));
        assert!(a.narrower(1024, 1.));
        assert!(a.narrower(32, 1.1)); // the new width stays
        assert!(a.narrower(1024, 1.3)); // full again at once: it needs the room
        assert!(a.narrower(1024, 60.));
        assert!(!a.narrower(2048, 61.));
    }
}
