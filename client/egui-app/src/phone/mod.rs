//! Phone UI. Everything here is drawn only when `is_phone()`; the desktop layout in `app.rs` is untouched.
//! Design spec: `client/design/mobile-prototype.html`. Plan and status: `client/design/MOBILE-PLAN.md`.
//!
//! Dev loop without a phone: `SERAFIN_PHONE=1 cargo run -p serafin` opens a 411x923 window with the phone UI.
//! `SERAFIN_SHOT=/path/out.png` saves a screenshot after the first frames and exits (`SERAFIN_SHOT_FRAMES=n` to wait longer).
//! `SERAFIN_PHONE_GALLERY=layout|motion|controls` shows a primitive gallery instead of the app.

pub mod about;
pub mod controls;
pub mod corners;
pub mod detail;
pub mod eq_ui;
pub mod gesture;
pub mod glasslab;
pub mod history;
pub mod ime;
pub mod home;
pub mod layout;
pub(crate) mod lift;
mod login_sheet;
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(unused_imports))]
pub use login_sheet::begin as login_begin;
pub mod library;
pub(crate) use crate::liquid;
pub mod motion;
pub mod scan;
pub mod scroll;
pub mod search;
pub mod settings;
pub mod shell;
pub mod tabbar;
pub mod party_ui;
pub mod mini;
pub mod morph;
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
    *ON.get_or_init(|| cfg!(any(target_os = "android", target_os = "ios")) || std::env::var_os("SERAFIN_PHONE").is_some())
}

/// Window size of the dev phone: Pixel 9 in CSS px.
pub const DEV_SIZE: [f32; 2] = [411., 923.];

/// Where the phone UI was drawn and at what scale, so screenshots crop to it.
static FRAME: std::sync::Mutex<Option<(Rect, f32)>> = std::sync::Mutex::new(None);

/// The rect the phone UI is laid out in. On Android this is `full`; on desktop too, so `SERAFIN_PHONE` fills the window
/// and its size can be changed freely to check other phones and tablets.
pub fn frame(ctx: &egui::Context, full: Rect) -> Rect {
    if !cfg!(target_os = "android") {
        *FRAME.lock().unwrap() = Some((full, ctx.pixels_per_point()));
    }
    full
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
    /// How far Home is scrolled.
    pub home_off: f32,
    pub cinema: crate::player::cinema::Cinema,
    /// The system's back gesture is holding the player part way down.
    peek: bool,
}

/// `r` filled but for a circle inside it.
fn around_circle(r: Rect, c: egui::Pos2, radius: f32, color: egui::Color32) -> egui::Mesh {
    const N: u32 = 48;
    let mut m = egui::Mesh::default();
    for i in 0..N {
        let d = egui::Vec2::angled(i as f32 / N as f32 * std::f32::consts::TAU);
        m.colored_vertex(c + d * radius, color);
        // A far point pulled back onto `r`: its edges and corners.
        m.colored_vertex((c + d * 1e4).clamp(r.min, r.max), color);
        let (a, b) = (2 * i, 2 * ((i + 1) % N));
        m.add_triangle(a, a + 1, b + 1);
        m.add_triangle(a, b + 1, b);
    }
    m
}

fn has_detail_header(searching: bool, route: crate::app::Route, has_sel: bool) -> bool {
    !searching && matches!(route, crate::app::Route::Album | crate::app::Route::Artist) && has_sel
}

/// Reads the fingers and the system's back gesture for this frame: how far it is while held, and whether one just completed.
pub(crate) fn begin(ctx: &egui::Context) -> (Option<f32>, bool) {
    scroll::begin_frame(ctx);
    // The system's back gesture (Android 14+): how far it is while the finger is down, and whether one just completed.
    #[cfg(target_os = "android")]
    let (system, invoked) = crate::android::back_gesture();
    #[cfg(not(target_os = "android"))]
    let (system, invoked) = (None::<f32>, false);
    if invoked {
        let e = egui::Event::Key { key: egui::Key::BrowserBack, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        ctx.input_mut(|i| i.events.push(e));
    }
    #[cfg(feature = "testctl")]
    let system = crate::testctl::PEEK.lock().unwrap().or(system);
    scroll::set_peek(ctx, system.unwrap_or(0.));
    (system, invoked)
}

impl App {
    /// The whole phone screen. `window` is the whole window rect, system bars included.
    pub(crate) fn phone_ui(&mut self, ui: &mut egui::Ui, window: Rect) {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let full = frame(&ctx, window);
        ui.painter().rect_filled(window, 0., egui::Color32::BLACK);
        ui.painter().rect_filled(full, 0., t.s0);
        static GALLERY: OnceLock<Option<String>> = OnceLock::new();
        match GALLERY.get_or_init(|| std::env::var("SERAFIN_PHONE_GALLERY").ok()).as_deref() {
            Some("layout") => return layout::gallery(ui, &t, full),
            Some("motion") => return motion::gallery(ui, &t, full),
            Some("controls") => return controls::gallery(ui, &t, full),
            Some("glasslab") => return glasslab::gallery(ui, &t, full),
            Some("glassbench") => return glasslab::bench(ui, &t, full),
            _ => {}
        }
        // Dev: SERAFIN_PHONE_SEARCH=text opens search with that text, SERAFIN_PHONE_TAB=lib|hist picks the tab, SERAFIN_PHONE_OPEN=1 opens the player, SERAFIN_PHONE_CINEMA=1|lyrics|queue the fullscreen video.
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
            if let Ok(v) = std::env::var("SERAFIN_PHONE_CINEMA") {
                use crate::player::cinema::Beside;
                self.set_cinema(&ctx, true);
                self.phone.cinema.beside = match v.as_str() {
                    "lyrics" => Beside::Lyrics,
                    "queue" => Beside::Queue,
                    _ => Beside::Nothing,
                };
            }
            if std::env::var_os("SERAFIN_PHONE_OPEN").is_some() {
                self.phone.anim.p.to = 1.;
            }
        }
        // Leaving the app shrinks a video being watched into a window of its own.
        #[cfg(target_os = "android")]
        {
            let watching = self.pl.playing && (self.phone.cinema.on || self.phone.anim.p.to > 0.5);
            crate::android::set_pip(self.video_aspect().filter(|_| watching && self.opts.pip));
            if crate::android::in_pip() {
                return self.cinema_picture(ui, window);
            }
        }
        let (system, invoked) = begin(&ctx);
        self.phone_back_peek(&ctx, system, invoked);
        let swipe = self.phone_back_swipe(&ctx, full, system);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let player = self.phone.anim.e() > 0.5;
            let (bare, video) = (layout::fullscreen(full), self.phone.cinema.on);
            let wrapped = self.wrapped_bare();
            crate::host::set_bars_hidden(video || wrapped || bare && player, video || wrapped || bare);
            // The page's own picture runs up behind the status bar, unless it is framed; an artist's banner never is.
            let picture = has_detail_header(self.phone.dock.searching, self.route, self.sel.is_some())
                && (self.opts.cover_style != 1 || self.route == crate::app::Route::Artist)
                && detail::hero_on_top(&ctx);
            let light = !t.dark && (!player || self.opts.sync_player_theme);
            crate::host::set_bar_icons(light && (player || !picture), light);
        }
        let m = layout::metrics(&ctx, full);
        let lift = (m.bottom - 24.).max(0.);
        // The keyboard height glides; the activity pushes it and wakes a frame, else it is polled while search is open.
        let raw_ime = shell::ime(&ctx);
        #[cfg(target_os = "android")]
        if (self.phone.dock.searching || self.route == crate::app::Route::Settings) && !crate::android::ime_pushed() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let ime = motion::tick(&ctx, egui::Id::NULL.with("ime"), raw_ime, motion::P);
        self.phone.anim.lift = lift;
        let left = full.min.x + if layout::rail(full) { layout::RAIL_W } else { 0. };
        // One-time setup has the screen to itself, with Home getting ready behind it.
        if self.in_setup() {
            if self.setup.as_ref().is_some_and(|s| s.wants_home()) {
                let was = scroll::set_inert(&ctx, true);
                let mut under = ui.new_child(egui::UiBuilder::new().max_rect(full));
                scroll::mute(&mut under);
                self.phone_content(&mut under, Rect::from_min_max(pos2(left, full.min.y + m.top), full.max), None);
                scroll::set_inert(&ctx, was);
            }
            // Back closes a sheet, else turns a page back (`setup_phone`), else leaves the app.
            if scroll::modal(&ctx) || self.setup.as_ref().is_some_and(|s| s.first()) {
                self.phone_back(&ctx);
            }
            self.setup_phone(ui, full, ime);
            crate::toast::set_phone_lift(lift + 70.);
            crate::toast::show(&ctx, &t, 0.);
            self.login_sheet(&ctx);
            return self.link_modal(&ctx);
        }
        if self.phone.cinema.on {
            #[cfg(target_os = "android")]
            crate::android::set_back(true);
            self.cinema(ui, window);
            crate::toast::set_phone_lift(24.);
            crate::toast::show(&ctx, &t, 0.);
            return self.context_menu(&ctx);
        }
        self.phone_back(&ctx);
        // With nothing left to close the system gets the gesture, and shows its own back-to-home preview.
        #[cfg(target_os = "android")]
        crate::android::set_back(self.recap.show.is_some() || !self.back.is_empty() || self.route == crate::app::Route::Settings || self.phone.dock.searching || self.phone.anim.p.to > 0.5 || scroll::modal(&ctx));

        // Page area: below the status bar, down to the screen's edge (pages leave room for the dock themselves).
        let top = full.min.y + m.top;
        let page = Rect::from_min_max(pos2(left, top), full.max);
        self.phone_search_tick(&ctx);
        if self.ctx_menu.is_none() {
            ctx.data_mut(|d| d.remove::<crate::theme::Theme>(player::menu_theme_id()));
        }
        let e0 = self.phone.anim.e();
        let player_opaque = self.pl.song().is_some()
            && e0 > 0.999
            && self.phone.anim.p.to > 0.999
            && !self.phone.anim.dragging()
            && self.phone.anim.p.settled()
            && !self.phone.dock.searching
            && self.phone.dock.slide.is_none()
            && self.phone.dock.ghost.is_none()
            && !layout::rail(full);
        if !player_opaque {
            self.phone_content(ui, page, swipe);
            self.phone_dock_scroll(&ctx);
        }
        if e0 > 0.01 {
            scroll::block(&ctx, full, false);
        }
        scroll::block(&ctx, Rect::from_min_max(full.min, pos2(full.max.x, top + shell::TOP_H)), false);

        // Dock, mini player, expanded player.
        player::dev_open(self);
        self.phone.anim.tick(&ctx);
        let e = self.phone.anim.e();
        if e <= 0.05 {
            player::set_backdrop(&ctx, None);
        }
        // Kept for the mini player's shadow, which lies under the dock.
        let under_dock = ui.painter().add(egui::Shape::Noop);
        crate::glass::new_layer(&ctx);
        // Settings put their own search there; the player is back the moment they close.
        let bare = motion::tick(&ctx, egui::Id::NULL.with("settings-bare"), (self.route == crate::app::Route::Settings && settings::bare(full)) as u8 as f32, motion::PAGE).clamp(0., 1.);
        self.phone.dock.away = bare;
        let (k, dk) = self.phone_dock(ui, full, lift - 170. * crate::onboarding::aside(&ctx).max(bare), e, ime);
        self.phone.anim.dock_k = dk;
        // The mini player shares the dock's capture; where it covers the dock, the overlap takes its own.
        // Sideways the player steps aside with the rail while the keyboard is up.
        let typing = layout::rail(full) && ime > 0.;
        self.phone_mini(ui, full, bare.max(typing as u8 as f32), shell::lift_for_ime(full, ime, lift) * k, under_dock);
        crate::glass::new_layer(&ctx);
        self.phone_player(ui, full);
        self.setup_phone(ui, full, ime);

        // What the desktop frame draws after the layout: sheets, popups, toasts.
        let ck = self.phone.dock.collapse_k;
        let base_lift = if self.pl.song().is_some() { egui::lerp((mini::BOTTOM + mini::H_MINI - 16.)..=70., ck) } else { egui::lerp(70.0..=62., ck) };
        crate::toast::set_phone_lift(lift + (1. - e) * base_lift);
        crate::toast::show(&ctx, &t, 0.);
        self.image_viewer(&ctx);
        self.context_menu(&ctx);
        self.phone_party_sheets(&ctx);
        self.delete_modal(&ctx);
        self.clear_modal(&ctx);
        self.history_modal(&ctx);
        self.playlist_picker(&ctx);
        self.add_songs(&ctx);
        self.name_modal(&ctx);
        self.login_sheet(&ctx);
        self.link_modal(&ctx);
        self.dropped_cover(&ctx);
        super::phone::sleep_ui::show(&ctx, &t, self);
        super::phone::output_ui::show(&ctx, &t, self);
        super::phone::eq_ui::show(&ctx, &t, self);
        // egui's clipboard does nothing on Android, so copies go through the activity.
        #[cfg(target_os = "android")]
        ctx.output_mut(|o| {
            o.commands.retain(|c| match c {
                egui::OutputCommand::CopyText(s) => {
                    crate::android::copy_text(s);
                    false
                }
                _ => true,
            })
        });
    }

    /// The system's back gesture over the open player: it sinks a little under the finger, and rises again if let go.
    fn phone_back_peek(&mut self, ctx: &egui::Context, system: Option<f32>, invoked: bool) {
        let open = !self.phone.dock.searching && self.phone.anim.p.to > 0.5 && !scroll::modal(ctx);
        match system {
            Some(k) if open => {
                self.phone.anim.p.to = 1. - 0.25 * k;
                self.phone.peek = true;
            }
            None if std::mem::take(&mut self.phone.peek) && !invoked => self.phone.anim.p.to = 1.,
            _ => {}
        }
    }

    /// A drag to the right that goes back, or the system's back gesture (`system`). Returns how far it has dragged the top page; releasing it far enough goes back here.
    fn phone_back_swipe(&mut self, ctx: &egui::Context, full: Rect, system: Option<f32>) -> Option<f32> {
        let can = (!self.here().is_root() && !self.back.is_empty()) || (self.route == crate::app::Route::Settings && settings::in_category());
        let busy = self.phone.dock.searching || self.phone.anim.p.to > 0.5 || self.phone.anim.e() > 0.01 || self.viewer.is_some() || self.ctx_menu.is_some();
        scroll::allow_back(ctx, can && !busy);
        let swipe = scroll::back_swipe(ctx, full, |o| {
            // Sheets and dialogs sit on layers of their own and keep their drags.
            can && !busy && ctx.layer_id_at(o).is_none_or(|l| l.order == egui::Order::Background)
        });
        let Some(swipe) = swipe else {
            return system.filter(|_| can && !busy && !scroll::modal(ctx));
        };
        match swipe {
            scroll::Back::Held(x) => Some(x),
            scroll::Back::Commit => {
                gesture::haptic(gesture::Haptic::Confirm);
                self.phone_pop();
                None
            }
        }
    }

    /// One step back: an open settings category, else the previous page.
    fn phone_pop(&mut self) {
        if self.route == crate::app::Route::Settings && settings::back(self) {
            return;
        }
        self.back();
    }

    /// The tab's page or the search results. A tab change fades the old page out, then the new one in; opening a page slides it
    /// over the one it came from, and going back slides it off again.
    fn phone_content(&mut self, ui: &mut egui::Ui, page: Rect, swipe: Option<f32>) {
        self.phone_pages(ui, page, swipe);
        self.phone_ghost(ui, page);
    }

    /// The page left sliding out by [`Self::phone_pages`], drawn over the rest until it is off the screen.
    fn phone_ghost(&mut self, ui: &mut egui::Ui, page: Rect) {
        let Some((loc, mut s)) = self.phone.dock.ghost.take() else { return };
        let ctx = ui.ctx().clone();
        s.to = 1.;
        s.step(ctx.input(|i| i.unstable_dt));
        if s.x >= 0.999 || crate::gfx::reduced_motion() {
            return;
        }
        ctx.request_repaint();
        let full = layout::bleed(&ctx, page.with_min_y(layout::screen(&ctx).min.y));
        let dx = s.x * full.width();
        let was = scroll::set_inert(&ctx, true);
        crate::glass::new_layer(&ctx);
        let (over, r) = (ui.painter().with_clip_rect(full), full.translate(vec2(dx, 0.)));
        let cut = if dx > 0. { corners::save(&over, r) } else { None };
        over.rect_filled(r, 0., self.t.s0);
        self.phone_draw(ui, page, dx, &loc);
        corners::restore(&over, r, cut);
        scroll::set_inert(&ctx, was);
        self.phone.dock.ghost = Some((loc, s));
    }

    fn phone_pages(&mut self, ui: &mut egui::Ui, page: Rect, swipe: Option<f32>) {
        /// Material fade-through: seconds out, then seconds in.
        const OUT: f64 = 0.09;
        const IN: f64 = 0.21;
        let (ctx, now) = (ui.ctx().clone(), ui.ctx().input(|i| i.time));
        let here = self.here();
        let depth = self.back.len();
        let sp = egui::Id::unique("phone-page-slide");
        let under = self.back.last().cloned();
        let d = &mut self.phone.dock;
        let key = if d.searching { 3 } else { d.tab.index() };
        let last = d.last.replace(here.clone());
        // The page on its way out, if the slide is a pop still under way: whatever takes the slide over leaves it to finish.
        let popping = d.slide.as_ref().zip(ctx.data(|m| m.get_temp::<motion::Spring>(sp))).filter(|(_, s)| s.to == 1. && !s.settled()).map(|(slide, s)| (slide.0.clone(), s));
        let was_depth = std::mem::replace(&mut d.depth, depth);

        // Search and tab switches fade.
        if let Some(last) = last.as_ref().filter(|l| !l.same(&here)) {
            d.scroll_acc = 0.;
            // Only going somewhere slides: opening or closing search, or leaving it for a tab, leaves the history as long as it was
            // or lands on a root.
            let slides = depth != was_depth && !((last.is_root() || last.search()) && here.is_root());
            if slides {
                let pop = (here.is_root() && !last.is_root()) || depth < was_depth;
                let (top, below) = if pop { (last.clone(), here.clone()) } else { (here.clone(), last.clone()) };
                // A page opened afresh starts at its top, where its header is.
                if let Some(id) = top.id().filter(|_| !pop) {
                    scroll::reset(&ctx, ("phone-detail", id));
                }
                // A swipe that just committed is already part way: keep its spring.
                if !d.slide.as_ref().is_some_and(|s| s.0.same(&top) && s.1.same(&below)) {
                    ctx.data_mut(|m| m.insert_temp(sp, motion::Spring::new(if pop { 0. } else { 1. }, motion::P.0, motion::P.1)));
                    d.ghost = popping.clone().filter(|g| !g.0.same(&top) && !g.0.same(&below));
                }
                d.slide = Some((top, below));
                (d.shown, d.prev) = (key, None);
            } else {
                d.slide = None;
                d.ghost = popping.clone().filter(|g| !g.0.same(&here));
            }
        }
        let deep = here.route() == crate::app::Route::Settings && settings::in_category();
        settings::set_swipe(swipe.filter(|_| deep));
        let swipe = swipe.filter(|_| !deep);
        // A swipe during a slide that is not about the page shown (back again while still going back) starts its own.
        if swipe.is_some() && d.slide.as_ref().is_some_and(|s| !s.0.same(&here)) {
            d.slide = None;
            d.ghost = popping.filter(|g| !g.0.same(&here));
        }
        if let (Some(_), Some(under), None) = (swipe, under, &d.slide) {
            ctx.data_mut(|m| m.insert_temp(sp, motion::Spring::new(0., motion::P.0, motion::P.1)));
            d.slide = Some((here.clone(), under));
        }
        if let Some((top, below)) = d.slide.clone() {
            let to = if here.same(&top) { 0. } else { 1. };
            let x = motion::drag_by(&ctx, sp, swipe, to, motion::PAGE);
            if swipe.is_none() && x == to {
                d.slide = None;
            } else {
                let full = layout::bleed(&ctx, page.with_min_y(layout::screen(&ctx).min.y));
                let w = full.width();
                let under_dx = nav::under_dx(x, w);
                // The page being arrived at takes touches at once (`phone_draw` mutes the other); under a finger neither does.
                let was = scroll::set_inert(&ctx, swipe.is_some());
                morph::begin(&ctx);
                if x > 0.001 {
                    self.phone_draw(ui, page, under_dx, &below);
                }
                let under = morph::between(&ctx);
                ui.painter().rect_filled(full, 0., nav::shade(x));
                let r = full.translate(vec2(x * w, 0.));
                let over = ui.painter().with_clip_rect(full);
                let cut = if x > 0. { corners::save(&over, r) } else { None };
                over.rect_filled(r, 0., self.t.s0);
                crate::glass::new_layer(&ctx);
                self.phone_draw(ui, page, x * w, &top);
                // Before the flying cover, which must not be cut.
                corners::restore(&over, r, cut);
                self.morph_fly(ui, full, under, top.origin(), x, under_dx, x * w);
                scroll::set_inert(&ctx, was);
                return;
            }
        }
        d.slide = None;

        if key != d.shown {
            // Changing again during the fade-out keeps fading the page that is still on screen.
            if d.prev.is_none() || now - d.t0 >= OUT {
                let hidden = if d.prev.is_none() { 0. } else { 1. - crate::gfx::ease_out(((now - d.t0 - OUT) / IN).clamp(0., 1.) as f32) };
                (d.prev, d.t0) = (last.map(|l| (d.shown, l)), now - OUT * hidden as f64);
            }
            d.shown = key;
        }
        let at = now - d.t0;
        if at >= OUT + IN || crate::gfx::reduced_motion() {
            d.prev = None;
        }
        let Some((from, loc)) = d.prev.clone() else {
            return self.phone_draw(ui, page, 0., &here);
        };
        ctx.request_repaint();
        let hidden = if at < OUT {
            // Drawn with the search or tab it was under.
            let tab = if from == 3 { loc.tab() } else { shell::Tab::at(from) };
            self.phone_draw_as(ui, page, 0., &loc, from, tab);
            // The leaving page takes no more touches.
            ui.interact(page, egui::Id::unique("phone-leaving"), egui::Sense::click_and_drag());
            (at / OUT) as f32
        } else {
            self.phone_draw(ui, page, 0., &here);
            1. - crate::gfx::ease_out(((at - OUT) / IN).min(1.) as f32)
        };
        let full = layout::bleed(&ctx, page.with_min_y(layout::screen(&ctx).min.y));
        let same_bar = !has_detail_header(from == 3, loc.route(), loc.id().is_some()) && !has_detail_header(here.search(), here.route(), here.id().is_some());
        let veil = self.t.s0.gamma_multiply(hidden);
        if same_bar {
            // All but the profile picture, which both pages share. Cut round, so what is behind its corner fades with the rest.
            let x = page.max.x - 60.;
            ui.painter().rect_filled(full.with_max_x(x), 0., veil);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x, page.min.y + shell::TOP_H), full.max), 0., veil);
            let corner = Rect::from_min_max(pos2(x, full.min.y), pos2(full.max.x, page.min.y + shell::TOP_H));
            ui.painter().add(around_circle(corner, pos2(page.max.x - 34., page.min.y + shell::TOP_H / 2.), 22., veil));
        } else {
            ui.painter().rect_filled(full, 0., veil);
        }
    }

    /// Draws the page `loc`, `dx` to the side of where it rests.
    fn phone_draw(&mut self, ui: &mut egui::Ui, page: Rect, dx: f32, loc: &crate::app::Loc) {
        let key = if loc.search() { 3 } else { loc.tab().index() };
        self.phone_draw_as(ui, page, dx, loc, key, loc.tab());
    }

    fn phone_draw_as(&mut self, ui: &mut egui::Ui, page: Rect, dx: f32, loc: &crate::app::Loc, key: usize, tab: shell::Tab) {
        let r = page.translate(vec2(dx, 0.));
        let full = layout::bleed(ui.ctx(), page.with_min_y(layout::screen(ui.ctx()).min.y));
        let r_full = full.translate(vec2(dx, 0.));
        let mut c = ui.new_child(egui::UiBuilder::new().id_salt(("phone-page", key == 3, tab.index(), loc.salt())).max_rect(r_full));
        c.set_clip_rect(r_full.intersect(full));
        // Swapped only for another page: a tap on the current one must change the real location.
        let mut other = (!self.here().same(loc)).then(|| loc.clone());
        if let Some(l) = other.as_mut() {
            self.swap_loc(l);
        }
        let was = scroll::inert(c.ctx());
        scroll::set_inert(c.ctx(), was || other.is_some());
        scroll::mute(&mut c);
        self.phone_content_of(&mut c, r, key);
        scroll::set_inert(c.ctx(), was);
        if let Some(l) = other.as_mut() {
            self.swap_loc(l);
        }
    }

    /// One top-level page: `key` is a tab index, or 3 for the search results. Each page draws its own header so slides carry it along.
    fn phone_content_of(&mut self, ui: &mut egui::Ui, page: Rect, key: usize) {
        use shell::Tab;
        if key == 3 {
            self.phone_search(ui, page);
            self.phone_page_top_bar(ui, page);
            if layout::rail(layout::screen(ui.ctx())) {
                self.phone_search_field(ui, page);
            }
            return;
        }
        if self.route == crate::app::Route::Settings {
            return self.phone_settings_page(ui, page);
        }
        let root = matches!(self.route, crate::app::Route::Home | crate::app::Route::History);
        if root && Tab::at(key) == Tab::Library {
            self.phone_library(ui, page);
            return self.phone_page_top_bar(ui, page);
        }
        if !self.phone_page(ui, page) {
            self.page(ui, Rect::from_min_max(page.min + vec2(0., shell::TOP_H), page.max));
        }
        if !has_detail_header(false, self.route, self.sel.is_some()) {
            self.phone_page_top_bar(ui, page);
        }
    }

    fn phone_page_top_bar(&mut self, ui: &mut egui::Ui, page: Rect) {
        let status_top = layout::screen(ui.ctx()).min.y;
        let bar = Rect::from_min_size(page.min, vec2(page.width(), shell::TOP_H));
        // Soft top fade like the other pages, protecting the status bar without a hard darkened block.
        let k = if self.route == crate::app::Route::Home { (self.phone.home_off / 48.).clamp(0., 1.) } else { 1. };
        if k > 0.01 && page.min.y > status_top {
            let scrim = layout::bleed(ui.ctx(), Rect::from_min_max(pos2(page.min.x, status_top), pos2(page.max.x, page.min.y + 24.)));
            crate::gfx::fade_up(ui.painter(), scrim, self.t.s0.gamma_multiply(0.84 * k));
        }
        if crate::glass::liquid_on() {
            crate::glass::new_layer(ui.ctx());
        }
        self.phone_top_bar(ui, bar);
    }

    /// Android back / Esc: closes a sheet or dialog, then search, the player, then goes back a page.
    fn phone_back(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.recap.show.is_some() || !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
            return;
        }
        // Sheets, menus and dialogs are drawn after this and all close on Escape, so hand them the press.
        if scroll::modal(ctx) {
            let e = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
            ctx.input_mut(|i| i.events.push(e));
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
