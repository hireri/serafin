//! One-time setup on a fresh install: accounts, name and picture, scrobbling, pairing. On desktop it covers the page area
//! inside the real, dimmed window; on the phone it is a stack of full-screen pages swiped vertically.
//! Design: `client/design/onboarding-prototype.html`, `client/design/ONBOARDING-PLAN.md`. `SERAFIN_ONBOARDING=1` shows it again.

use crate::app::App;
use crate::backend;
use crate::data::State;
use crate::gfx::*;
use crate::modal::{self, Kind};
use crate::phone::{layout, motion, scroll, sheet};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Modifiers, Rect, Ui, UiBuilder};
use std::sync::atomic::{AtomicBool, Ordering};

/// Setup is up, so sign-ins report in their own rows instead of toasts.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Hi,
    /// Phone only, once it is paired with a computer.
    Linked,
    Accounts,
    You,
    Extra,
}

fn steps(linked: bool) -> &'static [Step] {
    use Step::*;
    if linked { &[Hi, Linked, Accounts, You, Extra] } else { &[Hi, Accounts, You, Extra] }
}

#[derive(Clone, Default)]
struct Acct {
    on: bool,
    name: Option<String>,
    pic: Option<String>,
}

/// Account rows in order: key (also the source type), label, accent hue while and after signing in.
const ROWS: [(&str, &str, f32); 4] = [("youtube", "YouTube Music", 25.), ("spotify", "Spotify", 150.), ("soundcloud", "SoundCloud", 50.), ("server", "My server", 290.)];
const BAD: Color32 = Color32::from_rgb(0xe8, 0x6a, 0x5c);
/// Setup going away, in seconds.
const LEAVE: f64 = 0.26;
/// How long the last button waits for Home, so it is there to be revealed.
const HOME_WAIT: f64 = 2.5;
/// A sign-in that went through but never shows as signed in counts as failed after this.
const SETTLE: f64 = 12.;

pub struct Setup {
    step: Step,
    linked: bool,
    /// When the step changed and which way, for the desktop's slide.
    turned: (f64, f32),
    accts: [Acct; 4],
    /// The row being signed in, and since when.
    trying: Option<(usize, f64)>,
    failed: Option<usize>,
    hue: Option<f32>,
    /// Phone: accounts collected at the top, with when each arrived.
    stack: Vec<(usize, f64)>,
    /// Phone: the success card's row, and whether it is open.
    won: (usize, bool),
    server: bool,
    /// The server form passed its test and is being saved.
    adding: bool,
    name: String,
    named: bool,
    /// The account picture chosen; `None` with a picture set means the user's own.
    pic: Option<String>,
    /// Phone: how to scan the computer's code.
    scan: bool,
    /// The pairing code shown on the computer; `true` when it was made here and nothing has used it.
    code: Option<(String, bool)>,
    /// Phone: page position, and where the finger has it.
    pos: f32,
    finger: Option<f32>,
    /// The last button was pressed, waiting for Home.
    ending: Option<f64>,
    left: Option<f64>,
}

impl Setup {
    /// Setup for a fresh install, or when asked for again.
    pub fn start(fresh: bool) -> Option<Setup> {
        let on = fresh || std::env::var_os("SERAFIN_ONBOARDING").is_some();
        ACTIVE.store(on, Ordering::Relaxed);
        on.then(|| Setup {
            step: Step::Hi,
            linked: false,
            turned: (f64::NEG_INFINITY, 1.),
            accts: Default::default(),
            trying: None,
            failed: None,
            hue: None,
            stack: Vec::new(),
            won: (0, false),
            server: false,
            adding: false,
            name: String::new(),
            named: false,
            pic: None,
            scan: false,
            code: None,
            pos: 0.,
            finger: None,
            ending: None,
            left: None,
        })
    }

    /// Still in the way of the app.
    pub fn covers(&self) -> bool {
        self.left.is_none()
    }

    /// The accent of the service being signed in to, or of the last one that was.
    pub fn theme(&self, dark: bool) -> Option<Theme> {
        self.hue.filter(|_| self.covers()).map(|h| Theme::new(h, 0.14, 0.008, dark))
    }

    /// Worth having Home ready behind it.
    pub fn wants_home(&self) -> bool {
        matches!(self.step, Step::You | Step::Extra)
    }

    fn at(&self) -> usize {
        steps(self.linked).iter().position(|s| *s == self.step).unwrap_or(0)
    }

    fn any(&self) -> bool {
        self.accts.iter().any(|a| a.on)
    }

    /// On its first page, where the system's back leaves the app.
    pub fn first(&self) -> bool {
        self.at() == 0
    }
}

/// Whether the drag of a page by `by` pages, let go at `v` pages/s, turns it: -1, 0 or 1.
fn turn(by: f32, v: f32) -> i32 {
    if v > 0.35 || (by > 0.22 && v > -0.35) {
        1
    } else if v < -0.35 || (by < -0.22 && v < 0.35) {
        -1
    } else {
        0
    }
}

// ---- Landing: the page settling in once setup is gone ----

fn land_id() -> Id {
    Id::NULL.with("setup-land")
}

const LAND: f64 = 1.1;

/// Progress of something `d` (0..1) away from the middle, `ms` after setup left: the middle lands first.
fn landed(ms: f32, d: f32) -> f32 {
    ((ms - 90. - 110. * d) / (620. + 160. * d)).clamp(0., 1.)
}

fn landing(ctx: &Context) -> Option<(f32, Rect)> {
    let (t0, view) = ctx.data(|d| d.get_temp::<(f64, Rect)>(land_id()))?;
    let dt = ctx.input(|i| i.time) - t0;
    if dt > LAND {
        ctx.data_mut(|d| d.remove::<(f64, Rect)>(land_id()));
        return None;
    }
    ctx.request_repaint();
    Some((dt as f32 * 1000., view))
}

/// Right after setup, brings what was painted on `ui` since `from` (an element at `r`) in from further out and larger, as
/// icons do when a phone is unlocked. Does nothing at any other time.
pub fn settle(ui: &Ui, from: egui::layers::ShapeIdx, r: Rect) {
    let Some((ms, view)) = landing(ui.ctx()) else { return };
    let (c, v) = (r.center(), r.center() - view.center());
    let d = (vec2(v.x / (view.width() / 2.), v.y / (view.height() / 2.)).length() / 1.3).min(1.);
    let k = landed(ms, d);
    if k >= 1. {
        return;
    }
    let out = (1. - bezier(0.17, 0.84, 0.24, 1., k)) * if crate::phone::is_phone() { 0.55 } else { 0.28 };
    let s = 1. + out;
    let tf = egui::emath::TSTransform::new(c.to_vec2() * (1. - s) + v * out, s);
    let (alpha, clip) = ((k / 0.3).min(1.), ui.clip_rect());
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(ui.layer_id());
        for i in from.0..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                s.transform(tf);
                s.clip_rect = s.clip_rect.intersect(clip);
                egui::epaint::shape_transform::adjust_colors(&mut s.shape, move |c| *c = c.gamma_multiply(alpha));
            });
        }
    });
}

/// How far below its place the phone's dock still is.
pub fn dock_drop(ctx: &Context) -> f32 {
    landing(ctx).map_or(0., |(ms, _)| 170. * (1. - bezier(0.17, 0.84, 0.24, 1., ((ms - 110.) / 620.).clamp(0., 1.))))
}

// ---- Drawing ----

/// Pill or rounded button; true when pressed. `key` tells apart buttons with one label.
fn button(ui: &Ui, t: &Theme, key: impl std::hash::Hash + std::fmt::Debug, r: Rect, label: &str, primary: bool) -> bool {
    let hit = press(ui, ("setup", key), r);
    let k = held(ui, &hit);
    let from = mark(ui);
    let bg = match (primary, hit.hovered() && !crate::phone::is_phone()) {
        (true, h) => t.ax.lerp_to_gamma(t.tx, if h { 0.12 } else { 0. }),
        (false, h) => if h { t.s3 } else { t.s2 },
    };
    let round = if crate::glass::liquid_on() { r.height() / 2. } else if r.height() > 44. { 14. } else { 10. };
    ui.painter().rect_filled(r, rad(round), bg);
    let size = if r.height() > 44. { 15.5 } else { 13.5 };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, font_w(size, Weight::Semi), if primary { t.on_ax } else { t.tx });
    squish(ui, from, r.center(), 1. - 0.03 * k);
    hit.clicked()
}

fn field(ui: &mut Ui, t: &Theme, key: &str, r: Rect, text: &mut String, hint: &str, secret: bool) -> egui::Response {
    let id = Id::NULL.with(("setup-field", key));
    let bg = if crate::liquid::is_on_glass() { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 };
    ui.painter().rect_filled(r, rad(10.), bg);
    if ui.memory(|m| m.has_focus(id)) {
        ui.painter().rect_stroke(r, rad(10.), egui::Stroke::new(2., t.ax), egui::StrokeKind::Inside);
    }
    let inner = r.shrink2(vec2(13., 0.));
    let edit = egui::TextEdit::singleline(text).id(id).password(secret).frame(egui::Frame::NONE).font(font(14.5)).align(Align2::LEFT_CENTER);
    let te = ui.put(inner, edit.hint_text(egui::RichText::new(hint).color(t.tm)).desired_width(inner.width()));
    crate::phone::ime::bind(ui.ctx(), &te, text);
    te
}

/// Heading, wrapped, with an optional quieter line; returns the y below it.
fn heading(ui: &Ui, t: &Theme, x: f32, y: f32, w: f32, title: &str, sub: &str) -> f32 {
    let g = wrapped(ui.painter(), title, font_w(28., Weight::Bold), t.tx, w, 2);
    let mut y = y + g.size().y;
    ui.painter().galley(pos2(x, y - g.size().y), g, t.tx);
    if !sub.is_empty() {
        let g = wrapped(ui.painter(), sub, font(14.5), t.tm, w, 3);
        ui.painter().galley(pos2(x, y + 6.), g.clone(), t.tm);
        y += 6. + g.size().y;
    }
    y
}

fn logo(ui: &Ui, i: usize, c: egui::Pos2, size: f32) {
    let ty = if ROWS[i].0 == "server" { "jellyfin" } else { ROWS[i].0 };
    let (plain, colour) = crate::settings::source_icons(ty);
    icon(ui, colour.unwrap_or(plain), c, size, Color32::WHITE);
}

/// One faint wash of the accent from below and the mark, large and still.
fn backdrop(ui: &Ui, t: &Theme, r: Rect, phone: bool) {
    let p = ui.painter();
    let size = if phone { r.width() } else { (r.width() * 0.55).clamp(320., 480.) };
    let c = if phone { pos2(r.min.x + r.width() * 0.62, r.min.y + size * 0.52) } else { pos2(r.max.x - size * 0.3, r.min.y + size * 0.42) };
    icon(ui, icon!("serafin"), c, size, t.tx.gamma_multiply(if t.dark { 0.045 } else { 0.05 }));
    glow(p, pos2(r.center().x, r.max.y + r.height() * 0.12), r.width().max(r.height()) * 0.62, t.ax.gamma_multiply(if t.dark { 0.10 } else { 0.08 }));
}

impl App {
    /// Setup is up and hides the app: its shortcuts and navigation are off.
    pub(crate) fn in_setup(&self) -> bool {
        self.setup.as_ref().is_some_and(Setup::covers)
    }

    /// How dim the sidebar and title bar are for setup, 1 when they are not.
    pub(crate) fn setup_dim(&self, ctx: &Context) -> f32 {
        1. - 0.62 * tween(ctx, Id::NULL.with("setup-dim"), self.in_setup() as u8 as f32, if reduced_motion() { 0. } else { 0.4 }, ease_out)
    }

    /// Makes `ui` a picture of itself while setup is up: dimmed, and dead to the pointer.
    pub(crate) fn setup_mute(&self, ui: &mut Ui) {
        let k = self.setup_dim(ui.ctx());
        if k < 1. {
            ui.multiply_opacity(k);
        }
        if self.in_setup() {
            ui.visuals_mut().disabled_alpha = 1.;
            ui.disable();
        }
    }

    /// Reads the accounts and moves a running sign-in along.
    fn setup_accounts(&mut self, ctx: &Context, s: &mut Setup) {
        let (d, now) = (self.data.clone(), ctx.input(|i| i.time));
        if d.account_changed.swap(false, Ordering::SeqCst) {
            self.sources.refetch();
        }
        d.status.ensure(ctx, backend::status);
        let (busy, err) = d.busy.lock().unwrap().clone();
        let mut fresh = [false; 4];
        if let State::Ready(st) = &*d.status.lock() {
            for (i, a) in [&st.youtube, &st.spotify].into_iter().enumerate() {
                let pic = a.logged_in.then(|| backend::avatar_for(ROWS[i].0, a.user.as_ref().and_then(|u| u.avatar_url.as_deref()))).flatten();
                s.accts[i] = Acct { on: a.logged_in, name: a.user.as_ref().map(|u| u.name.clone()), pic };
                fresh[i] = busy.is_none();
            }
        }
        if let Some(Ok(list)) = self.sources.list(ctx).filter(|_| !self.sources.signing()) {
            let sc = list.iter().find(|s| s.r#type == "soundcloud");
            let on = sc.is_some_and(|s| s.secret_set);
            // The name and picture come from a connection test.
            if let Some(src) = sc.filter(|x| on && x.status == "unchecked" && !self.sources.checking(&x.id)) {
                self.sources.test(ctx, &src.id);
            }
            let name = sc.filter(|_| on).and_then(|s| s.detail.as_deref()?.strip_prefix("Signed in as ")).map(str::to_string);
            let pic = on.then(|| backend::avatar_for("soundcloud", sc.and_then(|s| s.avatar_url.as_deref()))).flatten();
            s.accts[2] = Acct { on, name, pic };
            let own = list.iter().find(|s| crate::sources::TYPES.contains(&s.r#type.as_str()));
            s.accts[3] = Acct { on: own.is_some(), name: own.map(|s| if s.name.is_empty() { s.url.clone().unwrap_or_default() } else { s.name.clone() }), pic: None };
            (fresh[2], fresh[3]) = (true, true);
        }

        if s.server {
            let (busy, msg) = self.sources.form_state();
            if self.sources.take_added() {
                (s.server, s.adding, s.trying) = (false, false, Some((3, now)));
            } else if !busy && matches!(msg, Some((true, _))) && !s.adding {
                // The test passed, so save it.
                s.adding = true;
                self.sources.submit(ctx, true);
            } else if !busy && matches!(msg, Some((false, _))) {
                s.adding = false;
            }
        }

        if let Some((i, since)) = s.trying {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            if fresh[i] && s.accts[i].on {
                s.trying = None;
                if crate::phone::is_phone() {
                    s.won = (i, true);
                    crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Confirm);
                }
            } else if (i < 2 && busy.is_none() && err.is_some()) || (i == 2 && fresh[2] && now - since > 0.5) || (fresh[i] && now - since > SETTLE && i != 2) {
                (s.trying, s.failed) = (None, Some(i));
                s.hue = s.accts.iter().rposition(|a| a.on).map(|i| ROWS[i].2);
            }
        } else if s.stack.is_empty() && !s.won.1 && s.any() {
            // Signed in before setup began.
            s.stack = (0..4).filter(|i| s.accts[*i].on).map(|i| (i, f64::NEG_INFINITY)).collect();
        }
    }

    fn setup_connect(&mut self, ctx: &Context, s: &mut Setup, i: usize) {
        if s.trying.is_some() {
            return;
        }
        (s.failed, s.hue) = (None, Some(ROWS[i].2));
        if i == 3 {
            self.sources.clear_msg();
            self.sources.form = crate::sources::Form { kind: 1, ..Default::default() };
            (s.server, s.adding) = (true, false);
            return;
        }
        s.trying = Some((i, ctx.input(|i| i.time)));
        if i == 2 {
            self.sources.soundcloud_auth(ctx, true);
        } else {
            self.data.account(ctx, ROWS[i].0, true);
        }
    }

    /// Per-frame state behind the pages, whichever layout draws them.
    fn setup_tick(&mut self, ctx: &Context, s: &mut Setup) {
        self.setup_accounts(ctx, s);
        if !s.named {
            let own = crate::profile::name();
            s.name = if own.is_empty() { s.accts.iter().take(3).find_map(|a| a.name.clone().filter(|_| a.on)).unwrap_or_default() } else { own };
        }
        // A linked phone gets its picture from the computer, a moment later.
        if s.step == Step::You && !s.linked && s.pic.is_none() && crate::profile::picture_uri().is_none() {
            if let Some(url) = s.accts.iter().find_map(|a| a.pic.clone()) {
                crate::profile::copy_from(ctx, url.clone());
                s.pic = Some(url);
            }
        }
        if s.step == Step::Hi && crate::phone::is_phone() && !s.linked && crate::sync::code().is_some() {
            (s.linked, s.scan) = (true, false);
            self.setup_go(ctx, s, 1);
        }
        if s.step == Step::Extra {
            self.scrobbler.poll_login(ctx, false);
            self.scrobbler.poll_lb_login(ctx);
            if !crate::phone::is_phone() && s.code.is_none() {
                let made = crate::sync::code().is_none();
                s.code = Some((crate::sync::new_code(), made));
            }
        }
        if let Some((_, made @ true)) = &mut s.code {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            *made = crate::sync::status().peers == 0;
        }
        if let Some(t0) = s.ending {
            let now = ctx.input(|i| i.time);
            let ready = matches!(&*self.data.home.lock(), State::Ready(_) | State::Failed(_));
            if ready || now - t0 > HOME_WAIT {
                (s.ending, s.left) = (None, Some(now));
                ACTIVE.store(false, Ordering::Relaxed);
                if !reduced_motion() {
                    let view = ctx.content_rect();
                    ctx.data_mut(|d| d.insert_temp(land_id(), (now, view)));
                }
            }
            ctx.request_repaint();
        }
    }

    fn setup_go(&mut self, ctx: &Context, s: &mut Setup, by: i32) {
        if s.ending.is_some() || s.left.is_some() {
            return;
        }
        let all = steps(s.linked);
        let to = s.at() as i32 + by;
        if s.step == Step::You && s.named && !s.name.trim().is_empty() || s.step == Step::You && by > 0 && !s.linked && !s.name.trim().is_empty() {
            crate::profile::save_name(&s.name);
        }
        if to >= all.len() as i32 {
            return self.setup_end(ctx, s);
        }
        let to = to.max(0);
        if to as usize == s.at() {
            return;
        }
        (s.step, s.turned) = (all[to as usize], (ctx.input(|i| i.time), by.signum() as f32));
        ctx.memory_mut(|m| m.stop_text_input());
        if s.step == Step::Extra {
            self.scrobbler.refresh(ctx);
        }
        ctx.request_repaint();
    }

    fn setup_end(&mut self, ctx: &Context, s: &mut Setup) {
        self.scrobbler.cancel_login();
        if self.scrobbler.lb_waiting() {
            self.scrobbler.cancel_lb_login(ctx);
        }
        // A code nobody scanned links nothing.
        if let Some((_, true)) = s.code.take() {
            crate::sync::unlink();
        }
        // The first song brings up the bar over the page; the side player waits to be opened.
        self.player_open = false;
        s.ending = Some(ctx.input(|i| i.time));
        ctx.request_repaint();
    }

    /// One page's content from `y` down, `w` wide at `x`; returns the y below it. `foot` puts the buttons under it (phone).
    fn setup_body(&mut self, ui: &mut Ui, s: &mut Setup, step: Step, (x, mut y, w): (f32, f32, f32), foot: bool) -> f32 {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let p = ui.painter().clone();
        match step {
            Step::Hi => {
                icon(ui, icon!("serafin"), pos2(x + 23., y + 28.), 60., t.ax);
                y = heading(ui, &t, x, y + 84., w, "Bring your music", "Connect what you already listen on.");
                if foot {
                    y += 96.;
                }
            }
            Step::Linked => {
                let name = crate::profile::name();
                self.avatar(ui, crate::profile::picture_uri().as_deref(), pos2(x + 36., y + 36.), 36., Some(&name));
                let hey = if name.is_empty() { "Hey again".to_string() } else { format!("Hey again, {name}") };
                y = heading(ui, &t, x, y + 92., w, &hey, "Sign in here and you're set.") + 8.;
            }
            Step::Accounts => {
                y = heading(ui, &t, x, y, w, "Your accounts", "Sign-ins stay on this device.") + 22.;
                for i in 0..ROWS.len() {
                    if i > 0 {
                        p.hline(x..=x + w, y, egui::Stroke::new(1., t.tx.gamma_multiply(0.08)));
                    }
                    let row = Rect::from_min_size(pos2(x, y), vec2(w, 62.));
                    self.setup_row(ui, &ctx, s, i, row, foot);
                    y += 62.;
                }
            }
            Step::You => {
                y = heading(ui, &t, x, y, w, if s.linked { "Still you?" } else { "What should we call you?" }, "Friends see this in parties.") + 22.;
                self.setup_faces(ui, s, x, y);
                y += 70. + 14.;
                let r = Rect::from_min_size(pos2(x, y), vec2(w, 42.));
                if field(ui, &t, "name", r, &mut s.name, "Your name", false).changed() {
                    s.named = true;
                }
                y += 42.;
            }
            Step::Extra => {
                y = heading(ui, &t, x, y, w, "Keep a record of what you play?", "") + 18.;
                let (fm, lb) = (self.scrobbler.cfg().unwrap_or_default(), self.scrobbler.lb().unwrap_or_default());
                let rows = [
                    ("Last.fm", "Scrobble every song", fm.configured, fm.logged_in, fm.username, self.scrobbler.waiting()),
                    ("ListenBrainz", "The open one", lb.configured, lb.logged_in, lb.username, self.scrobbler.lb_waiting()),
                ];
                for (i, (label, line, can, on, who, waiting)) in rows.into_iter().enumerate() {
                    if i > 0 {
                        p.hline(x..=x + w, y, egui::Stroke::new(1., t.tx.gamma_multiply(0.08)));
                    }
                    let row = Rect::from_min_size(pos2(x, y), vec2(w, 58.));
                    let cy = row.center().y;
                    let who = who.filter(|_| on);
                    trunc(&p, pos2(x, cy - 9.), w - 110., label, font_w(15., Weight::Semi), t.tx);
                    trunc(&p, pos2(x, cy + 10.), w - 110., who.as_deref().unwrap_or(line), font(12.5), t.tm);
                    if on {
                        icon(ui, icon!("check"), pos2(row.max.x - 16., cy), 18., t.ax);
                    } else {
                        let bw = if waiting { 84. } else { 80. };
                        let b = Rect::from_center_size(pos2(row.max.x - bw / 2., cy), vec2(bw, 34.));
                        let mut bui = ui.new_child(UiBuilder::new().max_rect(b));
                        if !can {
                            bui.disable();
                        }
                        if button(&bui, &t, ("scrobble", i), b, if waiting { "Cancel" } else { "Connect" }, false) {
                            match (i, waiting) {
                                (0, false) => self.scrobbler.start_login(&ctx),
                                (0, true) => self.scrobbler.cancel_login(),
                                (_, false) => self.scrobbler.start_lb_login(&ctx),
                                (_, true) => self.scrobbler.cancel_lb_login(&ctx),
                            }
                        }
                        if !can {
                            use crate::tip::Tip;
                            ui.interact(b, ui.scope_id().with(("scrobble-why", i)), egui::Sense::hover()).tip_unless(false, &t, "Needs an API key, in Settings");
                        }
                    }
                    y += 58.;
                }
                if let Some((code, unused)) = &s.code {
                    y += 26.;
                    p.text(pos2(x, y), Align2::LEFT_TOP, "Add your phone", font_w(18., Weight::Bold), t.tx);
                    y += 36.;
                    let side = modal::paint_qr(&p, ctx.pixels_per_point(), &crate::sync::link_url(code), pos2(x, y), 148.);
                    let at = pos2(x + side + 20., y + side / 2.);
                    if *unused {
                        trunc(&p, at, w - side - 20., "Point its camera here.", font(14.), t.tm);
                    } else {
                        icon(ui, icon!("check"), at + vec2(9., 0.), 18., t.ax);
                        trunc(&p, at + vec2(26., 0.), w - side - 46., "Your phone is linked.", font(14.), t.tx);
                    }
                    y += side;
                }
            }
        }
        if foot {
            y += 22.;
            let b = Rect::from_min_size(pos2(x, y), vec2(w, 50.));
            if button(ui, &t, ("next", step as u8), b, self.setup_next(s, step), true) {
                self.setup_go(&ctx, s, 1);
            }
            y += 50.;
            if step == Step::Hi {
                let b = b.translate(vec2(0., 56.));
                if button(ui, &t, "pc", b, "I use Serafin on my PC", false) {
                    s.scan = true;
                }
                y += 56.;
            }
        }
        y
    }

    fn setup_next(&self, s: &Setup, step: Step) -> &'static str {
        match step {
            Step::Hi => "Get started",
            Step::Accounts if !s.any() => "Skip for now",
            Step::Extra if s.ending.is_some() => "Getting things ready…",
            Step::Extra => "Start listening",
            _ => "Continue",
        }
    }

    fn setup_row(&mut self, ui: &mut Ui, ctx: &Context, s: &mut Setup, i: usize, row: Rect, phone: bool) {
        let (t, a, cy) = (self.t, s.accts[i].clone(), row.center().y);
        let p = ui.painter().clone();
        let (label, tx, tw) = (ROWS[i].1, row.min.x + 58., row.width() - 58. - 110.);
        let c = pos2(row.min.x + 22., cy);
        if a.on && !phone && i != 3 {
            self.setup_face(ui, s, i, c, 20., t.s1);
        } else {
            logo(ui, i, c, 28.);
        }
        let failed = s.failed == Some(i) && !a.on;
        let (top, sub, ink) = match (a.on, phone, failed) {
            (true, true, _) => (label, "Connected", t.tm),
            (true, false, _) => (a.name.as_deref().filter(|n| !n.is_empty()).unwrap_or("Connected"), label, t.tm),
            (_, _, true) => (label, "That didn't finish", BAD),
            _ => (label, "", t.tm),
        };
        let dy = if sub.is_empty() { 0. } else { 9. };
        trunc(&p, pos2(tx, cy - dy), tw, top, font_w(15., Weight::Semi), t.tx);
        if !sub.is_empty() {
            trunc(&p, pos2(tx, cy + 10.), tw, sub, font(12.5), ink);
        }
        if a.on {
            icon(ui, icon!("check"), pos2(row.max.x - 16., cy), 18., t.ax);
        } else if s.trying.is_some_and(|x| x.0 == i) {
            crate::page::spinner(&p, pos2(row.max.x - 20., cy), 9., ui.input(|i| i.time) as f32, t.ax);
        } else {
            let b = Rect::from_center_size(pos2(row.max.x - 40., cy), vec2(80., 34.));
            if button(ui, &t, ("connect", i), b, if failed { "Retry" } else { "Connect" }, false) {
                self.setup_connect(ctx, s, i);
            }
        }
    }

    /// An account's picture with its service's badge, cut out of `bg`.
    fn setup_face(&self, ui: &Ui, s: &Setup, i: usize, c: egui::Pos2, r: f32, bg: Color32) {
        let a = &s.accts[i];
        if a.pic.is_none() && i == 3 {
            ui.painter().circle_filled(c, r, self.t.s2);
            return logo(ui, i, c, r * 1.1);
        }
        self.avatar(ui, a.pic.as_deref(), c, r, a.name.as_deref());
        let b = c + vec2(r * 0.72, r * 0.72);
        ui.painter().circle_filled(b, r * 0.42, bg);
        logo(ui, i, b, r * 0.68);
    }

    fn setup_faces(&mut self, ui: &mut Ui, s: &mut Setup, x: f32, y: f32) {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let mut c = pos2(x + 35., y + 35.);
        let bg = if crate::phone::is_phone() || crate::glass::liquid_on() { t.s0 } else { t.s1 };
        let ring = |c| ui.painter().circle_stroke(c, 36., egui::Stroke::new(2., t.ax));
        for i in 0..4 {
            let Some(url) = s.accts[i].pic.clone().filter(|_| s.accts[i].on) else { continue };
            if press(ui, ("setup-face", i), Rect::from_center_size(c, vec2(70., 70.))).clicked() {
                crate::profile::copy_from(&ctx, url.clone());
                s.pic = Some(url.clone());
            }
            self.setup_face(ui, s, i, c, 32., bg);
            if s.pic.as_ref() == Some(&url) {
                ring(c);
            }
            c.x += 82.;
        }
        if let Some(own) = crate::profile::picture_uri().filter(|_| s.pic.is_none()) {
            self.avatar(ui, Some(&own), c, 32., Some(&s.name));
            ring(c);
            c.x += 82.;
        }
        let hit = press(ui, "setup-own", Rect::from_center_size(c, vec2(70., 70.)));
        let ink = if hit.hovered() { t.tx } else { t.tm };
        let dash: Vec<_> = (0..=64).map(|i| c + egui::Vec2::angled(i as f32 / 64. * std::f32::consts::TAU) * 34.).collect();
        ui.painter().extend(egui::Shape::dashed_line(&dash, egui::Stroke::new(1.5, ink), 4., 4.));
        icon(ui, icon!("plus"), c, 22., ink);
        if hit.clicked() {
            s.pic = None;
            crate::profile::pick(&ctx);
        }
    }

    /// The form for an own server, `w` wide from `(x, y)`; returns the y below it.
    fn setup_server(&mut self, ui: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let t = self.t;
        let kinds = ["Navidrome", "Jellyfin"];
        crate::phone::controls::segmented(ui, &t, "setup-kind", Rect::from_min_size(pos2(x, y), vec2(w, 40.)), &kinds, &mut self.sources.form.kind);
        y += 52.;
        let f = &mut self.sources.form;
        for (key, text, hint, secret) in [("url", &mut f.url, "Server address", false), ("user", &mut f.user, "Username", false), ("secret", &mut f.secret, "Password", true)] {
            field(ui, &t, key, Rect::from_min_size(pos2(x, y), vec2(w, 42.)), text, hint, secret);
            y += 50.;
        }
        if let (_, Some((false, e))) = self.sources.form_state() {
            let g = wrapped(ui.painter(), &e, font(12.5), BAD, w, 3);
            ui.painter().galley(pos2(x, y), g.clone(), BAD);
            y += g.size().y + 8.;
        }
        y + 4.
    }

    fn setup_server_ready(&self) -> bool {
        let f = &self.sources.form;
        !self.sources.form_state().0 && [&f.url, &f.user, &f.secret].iter().all(|v| !v.trim().is_empty())
    }

    // ---- Desktop ----

    /// Setup over the page area `r`, the rest of the window staying as it is.
    pub(crate) fn setup_desktop(&mut self, ui: &mut Ui, r: Rect, full: Rect) {
        let Some(mut s) = self.setup.take() else { return };
        let (t, ctx, now) = (self.t, ui.ctx().clone(), ui.input(|i| i.time));
        let away = s.left.map_or(0., |t0| if reduced_motion() { 1. } else { ((now - t0) / (LEAVE * 0.7)).min(1.) as f32 });
        if away >= 1. {
            return;
        }
        if s.covers() {
            self.setup_tick(&ctx, &mut s);
        } else {
            ctx.request_repaint();
        }
        let liquid = crate::glass::liquid_on();
        let mut owned = App::region(ui, if liquid { full } else { r });
        let ui = &mut owned;
        ui.set_opacity(1. - away);
        let area = if liquid { full } else { r };
        // Takes every click the page beneath would get.
        ui.interact(r, ui.scope_id().with("setup-cover"), egui::Sense::click_and_drag());
        if liquid {
            ui.painter().rect_filled(area, 0., if t.dark { t.s0 } else { t.s1 });
        } else {
            ui.painter().rect_filled(area, rad(18.), t.s1);
        }
        let mut inner = App::region(ui, r);
        let ui = &mut inner;
        backdrop(ui, &t, r, false);

        let (x, w) = (r.min.x + 56., (r.width() - 112.).min(520.));
        let top = r.min.y + self.page_top_inset() + if liquid { 30. } else { 44. };
        let k = if reduced_motion() { 1. } else { bezier(0.2, 0., 0., 1., ((now - s.turned.0) / 0.28).clamp(0., 1.) as f32) };
        if k < 1. {
            ctx.request_repaint();
        }
        let y = if s.step == Step::Hi { r.center().y - 90. } else { top };
        {
            let mut b = ui.new_child(UiBuilder::new().max_rect(r));
            b.multiply_opacity(k);
            let (step, slide) = (s.step, 18. * s.turned.1 * (1. - k));
            self.setup_body(&mut b, &mut s, step, (x + slide, y, w), false);
        }

        let (step, bottom) = (s.step, r.max.y - 20.);
        let label = self.setup_next(&s, step);
        let bw = |l: &str| text_w(ui.painter(), l, font_w(13.5, Weight::Semi)) + 36.;
        let next = Rect::from_min_max(pos2(r.max.x - 20. - bw(label), bottom - 36.), pos2(r.max.x - 20., bottom));
        let other = if step == Step::Hi { "Skip setup" } else { "Back" };
        let back = Rect::from_min_max(pos2(next.min.x - 8. - bw(other), next.min.y), pos2(next.min.x - 8., next.max.y));
        let enter = !s.server && self.link.is_none() && modal::enter(&ctx);
        if button(ui, &t, "next", next, label, true) || enter {
            self.setup_go(&ctx, &mut s, 1);
        }
        let hit = press(ui, "setup-back", back);
        ui.painter().text(back.center(), Align2::CENTER_CENTER, other, font_w(13.5, Weight::Semi), if hit.hovered() { t.tx } else { t.tm });
        if hit.clicked() && step == Step::Hi {
            self.setup_end(&ctx, &mut s);
        } else if hit.clicked() {
            self.setup_go(&ctx, &mut s, -1);
        }

        if s.server {
            let mut answer = None;
            let closed = modal::show(&ctx, &t, "setup-server", 360., |c| {
                c.title(icon!("src-jellyfin"), "Your server");
                c.y = self.setup_server(c.ui, c.l, c.y, c.w);
                let busy = self.sources.form_state().0;
                answer = c.actions(if busy { "Connecting…" } else { "Connect" }, Kind::Primary, self.setup_server_ready());
                if self.setup_server_ready() && modal::enter(&ctx) {
                    answer = Some(true);
                }
            });
            if answer == Some(true) {
                self.sources.submit(&ctx, false);
            } else if closed || answer == Some(false) {
                s.server = false;
                s.hue = s.accts.iter().rposition(|a| a.on).map(|i| ROWS[i].2);
            }
        }
        self.setup = Some(s);
    }

    // ---- Phone ----

    /// Setup over the whole phone screen; draws its sheets too.
    pub(crate) fn setup_phone(&mut self, ui: &mut Ui, full: Rect, ime: f32) {
        let Some(mut s) = self.setup.take() else { return };
        let (t, ctx, now) = (self.t, ui.ctx().clone(), ui.input(|i| i.time));
        let m = layout::metrics(&ctx, full);
        let away = s.left.map_or(0., |t0| if reduced_motion() { 1. } else { ((now - t0) / LEAVE).min(1.) as f32 });
        if away >= 1. {
            return;
        }
        if s.covers() {
            self.setup_tick(&ctx, &mut s);
        } else {
            ctx.request_repaint();
        }
        let mut owned = App::region(ui, full);
        let ui = &mut owned;
        ui.set_opacity(1. - away);
        ui.interact(full, ui.scope_id().with("setup-cover"), egui::Sense::click_and_drag());
        ui.painter().rect_filled(full, 0., t.s0);
        backdrop(ui, &t, full, true);
        // Leaving, its content lifts away while the ground fades where it is.
        let from = mark(ui);

        // Pages turn like a feed. The whole page is the handle, buttons included: a press that moves is no click.
        let (n, at) = (steps(s.linked).len(), s.at() as f32);
        let pan = scroll::vertical_in(&ctx, full, false).filter(|_| s.covers() && s.ending.is_none() && !scroll::modal(&ctx));
        let h = full.height();
        match pan {
            Some((dy, None)) => s.finger = Some(s.finger.unwrap_or(s.pos) - dy / h),
            Some((_, Some(v))) => {
                if let Some(f) = s.finger.take() {
                    let by = turn(f - at, -v / h);
                    // Only the last button ends setup, so a swipe there springs back.
                    if by != 0 && (0. ..n as f32).contains(&(at + by as f32)) {
                        self.setup_go(&ctx, &mut s, by);
                    }
                }
            }
            None => s.finger = None,
        }
        let give = |f: f32| if f < 0. { f * 0.3 } else if f > n as f32 - 1. { n as f32 - 1. + (f - n as f32 + 1.) * 0.3 } else { f };
        s.pos = motion::drag(&ctx, Id::NULL.with("setup-pos"), s.finger.map(give), s.at() as f32, motion::PAGE);

        let col = layout::column(full, 480.);
        let (x, w) = (col.min.x + 24., col.width() - 48.);
        let low = full.max.y - ime.max(m.bottom) - 24.;
        for (i, &step) in steps(s.linked).iter().enumerate() {
            let off = i as f32 - s.pos;
            if off.abs() >= 1. {
                continue;
            }
            // Content sits low, by the thumb, so its height places it: measured last frame, hidden on the first.
            let hid = Id::NULL.with(("setup-h", step as u8));
            let tall = ctx.data(|d| d.get_temp::<f32>(hid));
            let mut b = ui.new_child(UiBuilder::new().id_salt(("setup-page", step as u8)).max_rect(full));
            if tall.is_none() {
                b.set_opacity(0.);
                ctx.request_repaint();
            }
            if step != s.step || !s.covers() {
                b.visuals_mut().disabled_alpha = 1.;
                b.disable();
            }
            let y0 = low - tall.unwrap_or(0.) + off * h;
            let y1 = self.setup_body(&mut b, &mut s, step, (x, y0, w), true);
            if tall.is_none_or(|t| (t - (y1 - y0)).abs() > 0.5) {
                ctx.data_mut(|d| d.insert_temp(hid, y1 - y0));
                ctx.request_repaint();
            }
        }

        // What stays put: back, and the accounts gathered so far.
        let top = full.min.y + m.top + 34.;
        if s.at() > 0 {
            let hit = press(ui, "setup-back", Rect::from_center_size(pos2(col.min.x + 30., top), vec2(48., 48.)));
            icon(ui, icon!("back"), pos2(col.min.x + 30., top), 20., t.tm);
            if hit.clicked() {
                self.setup_go(&ctx, &mut s, -1);
            }
        }
        let x0 = full.center().x - (s.stack.len().saturating_sub(1)) as f32 * 17.;
        for (n, &(i, t0)) in s.stack.iter().enumerate() {
            let k = if reduced_motion() { 1. } else { bezier(0.2, 0., 0., 1., ((now - t0) / 0.45).clamp(0., 1.) as f32) };
            if k < 1. {
                ctx.request_repaint();
            }
            let mut f = ui.new_child(UiBuilder::new().max_rect(full));
            f.multiply_opacity(k);
            let c = pos2(x0 + n as f32 * 34., top - 14. * (1. - k));
            f.painter().circle_filled(c, 24., t.s0);
            self.setup_face(&f, &s, i, c, 22., t.s0);
        }
        if away > 0. {
            let up = egui::emath::TSTransform::from_translation(vec2(0., -0.35 * h * ease_out(away)));
            ctx.graphics_mut(|g| {
                let list = g.entry(ui.layer_id());
                list.transform_range(from, list.next_idx(), up);
            });
        }

        // The system's back turns a page back; with a sheet up it closes that instead (`phone_back`).
        if s.covers() && s.at() > 0 && !scroll::modal(&ctx) && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
            self.setup_go(&ctx, &mut s, -1);
        }
        #[cfg(target_os = "android")]
        crate::android::set_back(s.covers() && (s.at() > 0 || scroll::modal(&ctx)));

        self.setup_sheets(&ctx, &mut s);
        self.setup = Some(s);
    }

    fn setup_sheets(&mut self, ctx: &Context, s: &mut Setup) {
        let t = self.t;
        let was = (s.won.1, s.server);

        let (i, mut open) = s.won;
        let mut done = false;
        sheet::sheet(ctx, &t, "setup-won", &mut open, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 270.), egui::Sense::hover());
            let c = pos2(r.center().x, r.min.y + 64.);
            self.setup_face(ui, s, i, c, 48., t.s1);
            let name = s.accts[i].name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Connected".into());
            let g = wrapped(ui.painter(), &name, font_w(20., Weight::Bold), t.tx, r.width() - 32., 1);
            ui.painter().galley(pos2(c.x - g.size().x / 2., c.y + 66.), g, t.tx);
            ui.painter().text(pos2(c.x, c.y + 106.), Align2::CENTER_CENTER, ROWS[i].1, font(14.), t.tm);
            done = sheet::button(ui, "Done", t.ax, t.on_ax, Rect::from_min_max(pos2(r.min.x, r.max.y - 60.), pos2(r.max.x, r.max.y - 8.)));
        });
        s.won.1 = open && !done;
        if was.0 && !s.won.1 && !s.stack.iter().any(|x| x.0 == i) {
            s.stack.push((i, ctx.input(|i| i.time)));
        }

        let mut open = s.server;
        let mut go = false;
        sheet::full_sheet(ctx, &t, "setup-server", &mut open, false, false, |ui| {
            sheet::title(ui, &t, "Your server");
            let at = ui.cursor().min + vec2(0., 8.);
            let w = ui.available_width();
            let end = self.setup_server(ui, at.x, at.y, w);
            let b = Rect::from_min_size(pos2(at.x, end + 6.), vec2(w, 52.));
            let busy = self.sources.form_state().0;
            let ready = self.setup_server_ready();
            go = sheet::button(ui, if busy { "Connecting…" } else { "Connect" }, if ready { t.ax } else { t.s3 }, if ready { t.on_ax } else { t.tm }, b) && ready;
            ui.allocate_rect(Rect::from_min_max(at, b.max), egui::Sense::hover());
        });
        if go {
            self.sources.submit(ctx, false);
        }
        if was.1 && !open {
            s.hue = s.accts.iter().rposition(|a| a.on).map(|i| ROWS[i].2);
        }
        s.server = open;

        let mut open = s.scan;
        let mut typed = false;
        sheet::sheet(ctx, &t, "setup-scan", &mut open, |ui| {
            sheet::title(ui, &t, "Scan the code on your PC");
            sheet::message(ui, &t, "On your PC, open Settings, find Sync across devices and press Link. Then point this phone's camera at the code and tap Open in Serafin.", 15.);
            ui.add_space(8.);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), egui::Sense::hover());
            typed = sheet::button(ui, "Type the code instead", t.s3, t.tx, r);
        });
        if typed {
            open = false;
            self.link = Some(crate::link::Link::Enter(String::new()));
        }
        s.scan = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_turns_on_a_flick_or_a_long_enough_drag() {
        assert_eq!(turn(0.05, 1.2), 1);
        assert_eq!(turn(0.3, 0.), 1);
        assert_eq!(turn(0.1, 0.), 0);
        assert_eq!(turn(-0.3, 0.), -1);
        // Dragged on, then flicked back.
        assert_eq!(turn(0.3, -1.), -1);
    }

    #[test]
    fn preferences_from_before_setup_existed_skip_it() {
        let old: crate::app::Prefs = serde_json::from_str(r#"{"lib_open":true}"#).unwrap();
        assert!(old.onboarded);
    }

    #[test]
    fn home_lands_from_the_middle_out_and_is_done_in_time() {
        assert!(landed(300., 0.) > landed(300., 1.));
        assert_eq!(landed(LAND as f32 * 1000., 1.), 1.);
    }
}
