//! Phone UI. Everything here is drawn only when `is_phone()`; the desktop layout in `app.rs` is untouched.
//! Design spec: `client/design/mobile-prototype.html`. Plan and status: `client/design/MOBILE-PLAN.md`.
//!
//! Dev loop without a phone: `SERAFIN_PHONE=1 cargo run -p serafin` opens a 411x923 window with the phone UI.
//! `SERAFIN_SHOT=/path/out.png` saves a screenshot after the first frames and exits (`SERAFIN_SHOT_FRAMES=n` to wait longer).
//! `SERAFIN_PHONE_GALLERY=layout|motion|controls` shows a primitive gallery instead of the app.

pub mod controls;
pub mod detail;
pub mod gesture;
pub mod history;
pub mod home;
pub mod layout;
pub mod library;
pub mod motion;
pub mod scroll;
pub mod search;
pub mod settings;
pub mod shell;
pub mod party_ui;
pub mod mini;
pub mod nav;
pub mod output_ui;
pub mod player;
pub mod sheet;
pub mod sleep_ui;

use crate::app::App;
use eframe::egui::{self, pos2, vec2, Rect};
use std::sync::OnceLock;

/// Android always; on desktop only with `SERAFIN_PHONE` set, so the layout can be developed and screenshotted on a PC.
pub fn is_phone() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cfg!(target_os = "android") || std::env::var_os("SERAFIN_PHONE").is_some())
}

/// Window size of the dev phone: Pixel 9 in CSS px.
pub const DEV_SIZE: [f32; 2] = [411., 923.];

/// Where the dev phone sits in the window, in points. Tiling compositors ignore the requested window size, so on desktop the
/// 411x923 frame is centered in whatever window there is, and the points-per-pixel scale is set so it fills it.
static FRAME: std::sync::Mutex<Option<(Rect, f32)>> = std::sync::Mutex::new(None);

/// The rect the phone UI is laid out in. On Android this is `full`; on desktop the centered dev frame.
pub fn frame(ctx: &egui::Context, full: Rect) -> Rect {
    if cfg!(target_os = "android") {
        return full;
    }
    let ppp = ctx.pixels_per_point();
    let (pw, ph) = (full.width() * ppp, full.height() * ppp);
    let k = (pw / DEV_SIZE[0]).min(ph / DEV_SIZE[1]).max(0.5);
    if (k - ppp).abs() > 0.01 {
        ctx.set_pixels_per_point(k);
        ctx.request_repaint();
    }
    let r = Rect::from_center_size(full.center(), egui::vec2(DEV_SIZE[0], DEV_SIZE[1]));
    *FRAME.lock().unwrap() = Some((r, ppp));
    r
}

/// Saves a screenshot and exits when `SERAFIN_SHOT` is set. Called every frame.
pub fn shot(ctx: &egui::Context) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let Some(path) = std::env::var_os("SERAFIN_SHOT") else { return };
    let wait: u32 = std::env::var("SERAFIN_SHOT_FRAMES").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    ctx.request_repaint();
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    if n == wait {
        let path = path.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.size;
            let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(mut buf) = image::RgbaImage::from_raw(w as u32, h as u32, px) {
                if let Some((r, k)) = *FRAME.lock().unwrap() {
                    let (x, y) = ((r.min.x * k).round().max(0.) as u32, (r.min.y * k).round().max(0.) as u32);
                    let (cw, ch) = (((r.width() * k) as u32).min(w as u32 - x), ((r.height() * k) as u32).min(h as u32 - y));
                    buf = image::imageops::crop_imm(&buf, x, y, cw, ch).to_image();
                }
                let _ = buf.save(&path);
            }
            std::process::exit(0);
        })));
    }
}

/// Phone shell state, kept in `App::phone`.
#[derive(Default)]
pub struct State {
    pub dock: shell::Dock,
    pub anim: mini::PlayerAnim,
    pub party: party_ui::PartyUi,
}

impl App {
    /// The whole phone screen. `window` is the whole window rect, system bars included.
    pub(crate) fn phone_ui(&mut self, ui: &mut egui::Ui, window: Rect) {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let full = frame(&ctx, window);
        ui.painter().rect_filled(window, 0., egui::Color32::BLACK);
        ui.painter().rect_filled(full, 0., t.s0);
        match std::env::var("SERAFIN_PHONE_GALLERY").as_deref() {
            Ok("layout") => return layout::gallery(ui, &t, full),
            Ok("motion") => return motion::gallery(ui, &t, full),
            Ok("controls") => return controls::gallery(ui, &t, full),
            _ => {}
        }
        // Dev: SERAFIN_PHONE_SEARCH=text opens search with that text, SERAFIN_PHONE_TAB=lib|hist picks the tab, SERAFIN_PHONE_OPEN=1 opens the player.
        if !std::mem::replace(&mut self.phone.dock.dev, true) {
            if let Ok(q) = std::env::var("SERAFIN_PHONE_SEARCH") {
                self.phone.dock.q = q;
                self.phone_search_open(true);
            }
            match std::env::var("SERAFIN_PHONE_TAB").as_deref() {
                Ok("lib") => self.phone_tab(shell::Tab::Library),
                Ok("hist") => self.phone_tab(shell::Tab::History),
                Ok("settings") => self.go(crate::app::Route::Settings),
                _ => {}
            }
            if std::env::var_os("SERAFIN_PHONE_OPEN").is_some() {
                self.phone.anim.p.to = 1.;
            }
        }
        scroll::begin_frame(&ctx);
        let m = layout::metrics(&ctx, full);
        let lift = (m.bottom - 24.).max(0.);
        // The keyboard height glides, and frames keep coming while it can change (Android sends the app no event for it).
        let raw_ime = shell::ime(&ctx);
        if self.phone.dock.searching || raw_ime > 0. {
            ctx.request_repaint();
        }
        let ime = motion::tick(&ctx, egui::Id::NULL.with("ime"), raw_ime, motion::P);
        self.phone.anim.lift = lift;
        self.phone_back(&ctx);

        // Page area: below the status bar, down to the screen's edge (pages leave room for the dock themselves).
        let top = full.min.y + m.top;
        let searching = self.phone.dock.searching;
        let mut page = Rect::from_min_max(pos2(full.min.x, top), full.max);
        if searching {
            page.max.y = self.phone.dock.src_top - 8.;
        }
        self.phone_search_tick(&ctx);
        self.phone_content(ui, page);
        self.phone_settings_layer(ui, page);
        let e0 = self.phone.anim.e();
        if e0 > 0.01 {
            scroll::block(&ctx, full, false);
        }
        scroll::block(&ctx, Rect::from_min_max(full.min, pos2(full.max.x, top + shell::TOP_H)), false);
        // Opaque band behind the top bar, so pages scroll under it.
        let bar = Rect::from_min_size(pos2(full.min.x, top), vec2(full.width(), shell::TOP_H));
        ui.painter().rect_filled(Rect::from_min_max(full.min, bar.max), 0., t.s0);
        crate::gfx::fade_up(ui.painter(), Rect::from_min_size(pos2(full.min.x, bar.max.y), vec2(full.width(), 10.)), t.s0);
        self.phone_top_bar(ui, bar);

        // Mini player, dock, expanded player.
        let sk = self.phone.dock.search_k;
        player::dev_open(self);
        self.phone_mini(ui, full, sk);
        let e = self.phone.anim.e();
        let k = self.phone_dock(ui, full, lift, e, ime);
        self.phone.dock.search_k = k;
        self.phone_src_bar(ui, full, lift, ime, k);
        self.phone_player(ui, full);

        // What the desktop frame draws after the layout: sheets, popups, toasts.
        self.island_tick(&ctx);
        crate::toast::set_phone_lift(lift + (1. - e) * if self.pl.song().is_some() { 94. + 64. - 16. } else { 70. });
        crate::toast::show(&ctx, &t, 0.);
        self.image_viewer(&ctx);
        self.context_menu(&ctx);
        self.eq_popup(&ctx);
        self.phone_party_sheets(&ctx);
        self.delete_modal(&ctx);
        self.playlist_picker(&ctx);
        self.name_modal(&ctx);
        self.dropped_cover(&ctx);
        super::phone::sleep_ui::show(&ctx, &t, self);
        super::phone::output_ui::show(&ctx, &t, self);
    }

    /// The tab's page or the search results, cross-fading when the top-level page changes.
    fn phone_content(&mut self, ui: &mut egui::Ui, page: Rect) {
        let (ctx, now) = (ui.ctx().clone(), ui.ctx().input(|i| i.time));
        let d = &mut self.phone.dock;
        let key = if d.searching { 3 } else { d.tab.index() };
        if key != d.shown {
            (d.prev, d.shown, d.t0) = (Some(d.shown), key, now);
        }
        let k = ((now - d.t0) / 0.24).clamp(0., 1.) as f32;
        let prev = d.prev.filter(|_| k < 1. && !crate::gfx::reduced_motion());
        let Some(from) = prev else {
            self.phone.dock.prev = None;
            return self.phone_content_of(ui, page, key);
        };
        ctx.request_repaint();
        // The old page stays whole underneath while the new one fades in over a scrim of the background colour.
        let route = self.route;
        self.route = if from == 2 { crate::app::Route::History } else { crate::app::Route::Home };
        self.phone_content_of(ui, page, from);
        self.route = route;
        let k = crate::gfx::ease_out(k);
        ui.painter().rect_filled(page, 0., self.t.s0.gamma_multiply(k));
        let mut top = App::region(ui, page);
        top.set_opacity(k);
        self.phone_content_of(&mut top, page, key);
    }

    /// One top-level page: `key` is a tab index, or 3 for the search results.
    fn phone_content_of(&mut self, ui: &mut egui::Ui, page: Rect, key: usize) {
        use shell::Tab;
        if key == 3 {
            return self.phone_search(ui, page);
        }
        if self.route == crate::app::Route::Settings {
            // Settings is sliding in over the page it was opened from; once it covers the screen nothing below is drawn.
            if Self::settings_slide(ui.ctx()) > 0.001 {
                let route = self.route;
                self.route = if Tab::at(key) == Tab::History { crate::app::Route::History } else { crate::app::Route::Home };
                self.phone_content_of(ui, page, key);
                self.route = route;
            }
            return;
        }
        let root = matches!(self.route, crate::app::Route::Home | crate::app::Route::History);
        if root && Tab::at(key) == Tab::Library {
            return self.phone_library(ui, page);
        }
        if !self.phone_page(ui, page) {
            self.page(ui, Rect::from_min_max(page.min + vec2(0., shell::TOP_H), page.max));
        }
    }

    /// Android back / Esc: closes search, the player, then goes back a page.
    fn phone_back(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
            return;
        }
        if self.route == crate::app::Route::Settings && settings::back(self) {
            return;
        }
        if self.phone.dock.searching {
            self.phone_search_open(false);
        } else if self.phone.anim.e() > 0.5 {
            self.phone.anim.close();
        } else if !self.back.is_empty() {
            self.back();
        } else {
            // Nothing left to close: leave like a launcher app does (the activity and the music stay alive).
            #[cfg(target_os = "android")]
            crate::android::minimize();
        }
    }
}
