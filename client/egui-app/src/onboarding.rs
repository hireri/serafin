//! One-time setup on a fresh install: a greeting, a sentence to fill in (name, picture, accounts) and a wall of covers to
//! start from, with the code that links a phone. On desktop the window is small and only that until it opens up into the
//! app; on the phone it is a stack of full-screen pages swiped vertically. `SERAFIN_ONBOARDING=1` shows it again.

use crate::app::App;
use crate::backend;
use crate::data::{Section, State};
use crate::gfx::*;
use crate::modal::{self, Kind};
use crate::phone::{layout, motion, scroll, sheet};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, FontId, Id, Key, Modifiers, Pos2, Rect, Ui, UiBuilder, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Setup is up, so sign-ins report in their own rows instead of toasts.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Hi,
    You,
    Last,
}

const STEPS: [Step; 3] = [Step::Hi, Step::You, Step::Last];

#[derive(Clone, Default)]
struct Acct {
    on: bool,
    name: Option<String>,
    pic: Option<String>,
    /// Which source it is, for the row that can be one of several.
    kind: &'static str,
}

/// Accounts in order: key (also the source type) and label.
const ROWS: [(&str, &str); 4] = [("youtube", "YouTube Music"), ("spotify", "Spotify"), ("soundcloud", "SoundCloud"), ("server", "My server")];
const BAD: Color32 = Color32::from_rgb(0xe8, 0x6a, 0x5c);
/// Setup going away, in seconds.
const LEAVE: f64 = 0.26;
/// How long the last button waits for Home, so it is there to be revealed.
const HOME_WAIT: f64 = 2.5;
/// A sign-in that went through but never shows as signed in counts as failed after this.
const SETTLE: f64 = 12.;

pub struct Setup {
    step: Step,
    /// Phone: paired with a computer since setup began.
    linked: bool,
    accts: [Acct; 4],
    /// The row being signed in, and since when.
    trying: Option<(usize, f64)>,
    failed: Option<usize>,
    server: bool,
    /// The server form passed its test and is being saved.
    adding: bool,
    name: String,
    named: bool,
    /// The account picture chosen; `None` with a picture set means the user's own.
    pic: Option<String>,
    /// An account's picture was copied by itself once; one that fails is not tried again.
    copied: bool,
    /// Desktop: the other pictures, in an arc over the picture button.
    fan: Fan,
    /// Phone: the sheet of pictures to choose from.
    choosing: bool,
    /// Phone: how to scan the computer's code.
    scan: bool,
    /// The pairing code shown on the computer; `true` when it was made here and nothing has used it.
    code: Option<(String, bool)>,
    /// The code's modules, so it isn't encoded each frame.
    qr: Option<(String, usize, Vec<bool>)>,
    /// Covers of the last page's wall, and the Home and explore data they were taken from.
    wall: Vec<String>,
    wall_of: (usize, usize),
    /// When setup was first drawn, for the greeting's entrance.
    born: Option<f64>,
    /// Desktop: when each page's entrance began, and how opaque the page was last drawn.
    entered: [f64; 3],
    shown: [f32; 3],
    /// The name field was given the keyboard by itself, which happens once.
    focused: bool,
    /// Phone: when the last page's wall began to arrive.
    popped: Option<f64>,
    /// Home is worth drawing beneath, which is costly.
    home: bool,
    /// Phone: how far the keyboard has pushed the sentence up.
    kb: f32,
    /// Phone: how much of the header the sentence leaves room for.
    head: f32,
    /// Phone: page position, and where the finger has it.
    pos: f32,
    finger: Option<f32>,
    /// The last button was pressed, waiting for Home.
    ending: Option<f64>,
    left: Option<f64>,
    /// Asked for in Settings: the player stays as the user has it.
    again: bool,
    /// Desktop: the size the window goes to afterwards, and whether maximized; set once setup has made it small.
    win: Option<(Option<Vec2>, bool)>,
    /// Desktop: when the window was told to open up.
    grown: Option<f64>,
    /// Desktop: when the wheel last moved.
    wheel: f64,
}

/// A picture to choose: an account's row, or `None` for the user's own.
type Choice = Option<usize>;

#[derive(Default)]
struct Fan {
    open: bool,
    /// Since when the pointer has been off it.
    away: Option<f64>,
    /// Who is in it, from the left; `None` for an own picture still to be added. Each keeps its place while others come and go.
    faces: Vec<(Choice, Option<String>)>,
    /// Those trading places: how far from the button's centre each is, and its radius.
    moving: Vec<(Choice, [motion::Spring; 3])>,
}

/// The desktop window during setup, in points. It can't be resized, which also has tiling window managers float it.
pub const WINDOW: Vec2 = vec2(780., 480.);

/// Whether this launch begins with setup, asked before there is a window or an app.
pub fn due() -> bool {
    std::env::var_os("SERAFIN_ONBOARDING").is_some()
        || eframe::storage_dir("serafin").is_some_and(|d| std::fs::read_to_string(d.join("app.ron")).map_or(true, |s| s.contains("onboarded:false")))
}

/// The size a new window opens up to: generous, with some of the screen left around it.
fn roomy(ctx: &Context) -> Vec2 {
    let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1455., 910.));
    (screen * 0.88).min(vec2(1600., 1000.)).max(vec2(800., 560.))
}

/// Resizes the window about its centre, where the system lets a window place itself.
fn resize(ctx: &Context, size: Vec2) {
    use egui::ViewportCommand as Cmd;
    ctx.send_viewport_cmd(Cmd::InnerSize(size));
    if let Some(o) = ctx.input(|i| i.viewport().outer_rect) {
        ctx.send_viewport_cmd(Cmd::OuterPosition((o.center() - size / 2.).max(pos2(o.min.x.min(0.), o.min.y.min(0.)))));
    }
}

impl Setup {
    /// Setup for a fresh install, or when asked for again.
    pub fn start(fresh: bool) -> Option<Setup> {
        let on = fresh || std::env::var_os("SERAFIN_ONBOARDING").is_some();
        ACTIVE.store(on, Ordering::Relaxed);
        on.then(|| Setup {
            step: Step::Hi,
            linked: false,
            accts: Default::default(),
            trying: None,
            failed: None,
            server: false,
            adding: false,
            name: String::new(),
            named: false,
            pic: None,
            copied: false,
            fan: Default::default(),
            choosing: false,
            scan: false,
            code: None,
            qr: None,
            wall: Vec::new(),
            wall_of: (0, 0),
            born: None,
            entered: [f64::NEG_INFINITY; 3],
            shown: [0.; 3],
            focused: false,
            popped: None,
            home: false,
            kb: 0.,
            head: 1.,
            pos: 0.,
            finger: None,
            ending: None,
            left: None,
            again: false,
            win: None,
            grown: None,
            wheel: 0.,
        })
    }

    /// Still in the way of the app.
    pub fn covers(&self) -> bool {
        self.left.is_none()
    }

    /// Worth having Home ready behind it.
    pub fn wants_home(&self) -> bool {
        self.home || self.ending.is_some() || !self.covers()
    }

    fn at(&self) -> usize {
        self.step as usize
    }

    /// A new window counts its time from zero again: whatever was on its way in is there.
    pub fn reset_clock(&mut self) {
        (self.born, self.entered, self.wheel, self.grown) = (self.born.map(|_| f64::NEG_INFINITY), [f64::NEG_INFINITY; 3], 0., None);
        (self.popped, self.ending) = (self.popped.map(|_| f64::NEG_INFINITY), self.ending.map(|_| 0.));
        self.trying = self.trying.map(|(i, _)| (i, 0.));
        (self.fan, self.finger) = (Fan::default(), None);
    }

    /// On its first page, where the system's back leaves the app.
    pub fn first(&self) -> bool {
        self.step == Step::Hi
    }
}

/// `k` of the way from `p` to `q` along the curve that `bend` pulls towards itself.
fn arc(p: Pos2, bend: Pos2, q: Pos2, k: f32) -> Pos2 {
    p.lerp(bend, k).lerp(bend.lerp(q, k), k)
}

/// The header's logo box (about four fifths of it is the shape) and the space between its shape and the title.
const HEAD_LOGO: f32 = 42.;
const HEAD_GAP: f32 = 9.;
const TITLE: &str = "Who's listening?";

/// Where the logo and the title are, `k` of the way from the greeting (`from`, one over the other) to the header (`to`,
/// side by side). `apart` is how far to the logo's right the title has to be to clear it at their sizes now.
fn lockup(from: [Pos2; 2], to: [Pos2; 2], apart: f32, k: f32) -> [Pos2; 2] {
    let (p, q) = (from[0].lerp(from[1], 0.5), to[0].lerp(to[1], 0.5));
    let mid = arc(p, pos2(p.x, egui::lerp(p.y..=q.y, 0.7)), q, k);
    // The title swings round from under the logo to its side, wide enough not to cross it.
    let (sin, cos) = (k * std::f32::consts::FRAC_PI_2).sin_cos();
    let n = (sin.powi(4) + cos.powi(4)).powf(0.25);
    let off = vec2(apart * sin, (from[1].y - from[0].y) * egui::lerp(1.0..=0.2, k) * cos) / n;
    [mid - off / 2., mid + off / 2.]
}

/// The title on its way, centred on `c`. It is laid out large and scaled down while it moves, and drawn small at rest.
fn title(ui: &mut Ui, t: &Theme, c: Pos2, [big, small]: [f32; 2], k: f32, opacity: f32) {
    let mut art = ui.new_child(UiBuilder::new().id_salt("setup-title"));
    // Scaling takes the clip along, which would cut what is off screen at the large size.
    art.set_clip_rect(Rect::EVERYTHING);
    art.multiply_opacity(opacity);
    let rest = k >= 0.999;
    let from = mark(&art);
    art.painter().text(c, Align2::CENTER_CENTER, TITLE, font_w(if rest { small } else { big }, Weight::Display), t.tx.lerp_to_gamma(t.tm, k));
    if !rest {
        squish(&art, from, c, egui::lerp(1.0..=small / big, k));
    }
}

/// The pictures to choose from besides the one worn: the accounts' by row (those with one), then the user's own.
fn others(accounts: &[Option<&str>], chosen: Option<&str>, own_spare: bool) -> Vec<Choice> {
    let mut v: Vec<Choice> = (0..accounts.len()).filter(|&i| accounts[i].is_some_and(|url| Some(url) != chosen)).map(Some).collect();
    v.extend(own_spare.then_some(None));
    v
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

/// Time since setup left in ms, and the view. While the phone's last page is being pulled away its height stands in for time.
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

fn part_id() -> Id {
    Id::NULL.with("setup-part")
}

/// The page comes back into place from now on, as it does after setup.
pub(crate) fn land(ctx: &Context, now: f64, view: Rect) {
    ctx.data_mut(|d| {
        d.remove::<(f64, Rect, Pos2)>(part_id());
        if !reduced_motion() {
            d.insert_temp(land_id(), (now, view));
        }
    });
}

/// The other way around: from now on everything on the page flies out past the viewer, what is nearest `from` first.
pub(crate) fn part(ctx: &Context, now: f64, view: Rect, from: Pos2) {
    ctx.data_mut(|d| {
        d.remove::<(f64, Rect)>(land_id());
        d.insert_temp(part_id(), (now, view, from));
    });
}

/// Seconds since the page started to come apart, the view and the point it does so from.
fn parting(ctx: &Context) -> Option<(f32, Rect, Pos2)> {
    let (t0, view, from) = ctx.data(|d| d.get_temp::<(f64, Rect, Pos2)>(part_id()))?;
    Some(((ctx.input(|i| i.time) - t0) as f32, view, from))
}

/// How far something `d` (0..1) away from that point has gone, `t` seconds in.
fn parted(t: f32, d: f32) -> f32 {
    bezier(0.5, 0., 0.6, 0.6, ((t - 0.1 - 0.16 * d) / 0.62).clamp(0., 1.))
}

/// Right after setup, brings what was painted on `ui` since `from` (an element at `r`) in from further out and larger, as
/// icons do when a phone is unlocked. Does nothing at any other time.
pub fn settle(ui: &Ui, from: egui::layers::ShapeIdx, r: Rect) {
    let far = |v: Vec2, view: Rect| (vec2(v.x / (view.width() / 2.), v.y / (view.height() / 2.)).length() / 1.3).min(1.);
    let c = r.center();
    let (v, k, out) = if let Some((t, view, from)) = parting(ui.ctx()) {
        let v = c - from;
        let gone = parted(t, far(v, view));
        (v, 1. - gone, gone * 1.1)
    } else if let Some((ms, view)) = landing(ui.ctx()) {
        let v = c - view.center();
        let k = landed(ms, far(v, view));
        (v, k, (1. - bezier(0.17, 0.84, 0.24, 1., k)) * if crate::phone::is_phone() { 0.55 } else { 0.28 })
    } else {
        return;
    };
    if k >= 1. {
        return;
    }
    let s = 1. + out;
    let tf = egui::emath::TSTransform::new(c.to_vec2() * (1. - s) + v * out, s);
    let (alpha, clip) = ((k / 0.3).min(1.), ui.clip_rect());
    let layer = ui.layer_id();
    let end = ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx().0;
        for i in from.0..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                s.transform(tf);
                s.clip_rect = s.clip_rect.intersect(clip);
                egui::epaint::shape_transform::adjust_colors(&mut s.shape, move |c| *c = c.gamma_multiply(alpha));
            });
        }
        end
    });
    crate::glass::transform_want(ui.ctx(), layer, from.0..end, tf);
}

/// How far what frames the page still is from its place, 1 being out of sight: the phone's dock, the desktop's sidebar and bars.
pub fn aside(ctx: &Context) -> f32 {
    if let Some((t, ..)) = parting(ctx) {
        return parted(t, 0.);
    }
    landing(ctx).map_or(0., |(ms, _)| 1. - bezier(0.17, 0.84, 0.24, 1., ((ms - 110.) / 620.).clamp(0., 1.)))
}

// ---- Drawing ----

/// Pill button, or with `primary` off a quiet one of text alone; true when pressed.
fn button(ui: &Ui, t: &Theme, key: &str, r: Rect, label: &str, size: f32, primary: bool) -> bool {
    let hit = press(ui, ("setup", key), r);
    let k = held(ui, &hit);
    let from = mark(ui);
    let over = hit.hovered() && !crate::phone::is_phone();
    if primary {
        ui.painter().rect_filled(r, rad(r.height() / 2.), t.ax.lerp_to_gamma(t.tx, if over { 0.12 } else { 0. }));
    }
    let ink = if primary { t.on_ax } else if over { t.tx } else { t.tm };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, font_w(size, Weight::Semi), ink);
    squish(ui, from, r.center(), 1. - 0.03 * k);
    hit.clicked()
}

/// `big` is the sentence's own field: its font and ground.
fn field(ui: &mut Ui, t: &Theme, key: &str, r: Rect, text: &mut String, hint: &str, secret: bool, big: Option<(FontId, Color32)>) -> egui::Response {
    let id = Id::NULL.with(("setup-field", key));
    let (face, bg, round) = match big {
        Some((face, bg)) => (face, bg, 13.),
        None => (font(14.5), if crate::liquid::is_on_glass() { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 }, 10.),
    };
    ui.painter().rect_filled(r, rad(round), bg);
    if ui.memory(|m| m.has_focus(id)) {
        focus_edge(ui.painter(), r, rad(round), t);
    }
    let inner = r.shrink2(vec2(13., 0.));
    let edit = egui::TextEdit::singleline(text).id(id).password(secret).frame(egui::Frame::NONE).font(face.clone()).text_color(t.tx).align(Align2::LEFT_CENTER);
    let mut te = ui.put(inner, edit.hint_text(egui::RichText::new(hint).font(face).color(t.tm)).desired_width(inner.width()));
    // What Android's keyboard types arrives here, unseen by the field itself.
    if crate::phone::ime::bind(ui.ctx(), &te, text) {
        te.mark_changed();
    }
    te
}

fn logo(ui: &Ui, i: usize, c: Pos2, size: f32) {
    let (plain, colour) = crate::settings::source_icons(ROWS[i].0);
    icon(ui, colour.unwrap_or(plain), c, size, Color32::WHITE);
}

/// One faint wash of the accent from below.
fn backdrop(ui: &Ui, t: &Theme, r: Rect, opacity: f32) {
    let ink = t.ax.gamma_multiply(if t.dark { 0.10 } else { 0.08 } * opacity);
    glow(ui.painter(), pos2(r.center().x, r.max.y + r.height() * 0.12), r.width().max(r.height()) * 0.62, ink);
}

/// How far something is that starts `delay` after `t0` and takes `secs`; asks for frames until it is there.
fn progress(ctx: &Context, t0: f64, delay: f64, secs: f64) -> f32 {
    if reduced_motion() {
        return 1.;
    }
    let k = ((ctx.input(|i| i.time) - t0 - delay) / secs).clamp(0., 1.) as f32;
    if k < 1. {
        ctx.request_repaint();
    }
    bezier(0.2, 0., 0., 1., k)
}

/// A child of `ui` for something that comes up into place, with how far below it still is.
fn rise(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, t0: f64, delay: f64, secs: f64) -> (Ui, f32) {
    let k = progress(ui.ctx(), t0, delay, secs);
    let mut c = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(ui.max_rect()));
    c.multiply_opacity(k);
    (c, 10. * (1. - k))
}

/// Draws one thing of the wall, `k` of the way out from its middle: growing from `origin`, a point off to that side.
fn emerge(ui: &mut Ui, k: f32, origin: Pos2, draw: impl FnOnce(&mut Ui)) {
    if k >= 1. {
        return draw(ui);
    }
    let mut c = ui.new_child(UiBuilder::new().id_salt("setup-emerge").max_rect(ui.max_rect()));
    c.multiply_opacity((k / 0.45).min(1.));
    let from = mark(&c);
    draw(&mut c);
    squish(&c, from, origin, 0.5 + 0.5 * k);
}

/// Where pieces `(width, starts a line)` go in lines `width` wide: each one's x and line.
fn flow(pieces: impl IntoIterator<Item = (f32, bool)>, width: f32, space: f32) -> Vec<(f32, usize)> {
    let (mut x, mut line) = (0f32, 0);
    pieces
        .into_iter()
        .map(|(w, new)| {
            if x > 0. && (new || x + w > width + 0.5) {
                (x, line) = (0., line + 1);
            }
            let at = (x, line);
            x += w + space;
            at
        })
        .collect()
}

/// The side of one of the wall's square tiles.
fn tile(screen: Rect) -> f32 {
    if crate::phone::is_phone() { (screen.width() / 5.).min(screen.height() / 7.).min(110.) } else { WINDOW.x / 7. }
}

/// Adds the covers of `shelves` that `wall` doesn't have yet, up to as many as it can show.
fn gather(wall: &mut Vec<String>, shelves: &[Section]) {
    for url in shelves.iter().flat_map(|s| &s.items).filter_map(|i| i.thumbnail.as_ref()) {
        if wall.len() >= 60 {
            return;
        }
        if !wall.contains(url) {
            wall.push(url.clone());
        }
    }
}

impl App {
    /// Setup is up and hides the app: its shortcuts and navigation are off.
    pub(crate) fn in_setup(&self) -> bool {
        self.setup.as_ref().is_some_and(Setup::covers)
    }

    /// Setup once more, from Settings; it ends on Home.
    pub(crate) fn setup_again(&mut self, ctx: &Context) {
        self.phone.dock.tab = Default::default();
        self.go(crate::app::Route::Home);
        // Where the last run's pages and its way out came to rest.
        ctx.data_mut(|d| ["setup-pos", "setup-up"].map(|k| d.remove::<motion::Spring>(Id::NULL.with(k))));
        self.setup = Setup::start(true).map(|s| Setup { again: true, ..s });
        ctx.request_repaint();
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
                s.accts[i] = Acct { on: a.logged_in, name: a.user.as_ref().map(|u| u.name.clone()), pic, kind: ROWS[i].0 };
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
            s.accts[2] = Acct { on, name, pic, kind: ROWS[2].0 };
            let own = list.iter().find_map(|s| Some((s, *crate::sources::TYPES.iter().find(|k| **k == s.r#type)?)));
            s.accts[3] = Acct { on: own.is_some(), name: own.map(|(s, _)| if s.name.is_empty() { s.url.clone().unwrap_or_default() } else { s.name.clone() }), pic: None, kind: own.map_or("", |o| o.1) };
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
                    crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Confirm);
                }
            } else if (i < 2 && busy.is_none() && err.is_some()) || (i == 2 && fresh[2] && now - since > 0.5) || (fresh[i] && now - since > SETTLE && i != 2) {
                (s.trying, s.failed) = (None, Some(i));
            }
        }
    }

    fn setup_connect(&mut self, ctx: &Context, s: &mut Setup, i: usize) {
        if s.trying.is_some() {
            return;
        }
        s.failed = None;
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
    fn setup_tick(&mut self, ui: &Ui, s: &mut Setup) {
        let ctx = ui.ctx().clone();
        self.setup_accounts(&ctx, s);
        if !s.named {
            let own = crate::profile::name();
            s.name = if own.is_empty() { s.accts.iter().take(3).find_map(|a| a.name.clone().filter(|_| a.on)).unwrap_or_default() } else { own };
        }
        if s.step == Step::You {
            if let Some(f) = ctx.input(|i| i.raw.dropped_files.first().cloned()) {
                if let Err(e) = crate::profile::set_avatar_from_file(f.path()) {
                    crate::toast::error(e);
                }
            }
            if crate::profile::take_own_again() {
                s.pic = None;
            }
            // One from before setup, or from a linked computer, counts as the user's own.
            if s.pic.is_none() && crate::profile::own_uri().is_none() {
                crate::profile::keep_own();
            }
            // A linked phone gets its picture from the computer, a moment later.
            if !s.linked && !s.copied && s.pic.is_none() && crate::profile::picture_uri().is_none() {
                if let Some((i, url)) = s.accts.iter().enumerate().find_map(|(i, a)| Some((i, a.pic.clone()?))) {
                    Self::setup_wear(&ctx, s, Some(i), &url);
                    s.copied = true;
                }
            }
        }
        if s.step == Step::Hi && crate::phone::is_phone() && !s.linked && crate::sync::code().is_some() {
            (s.linked, s.scan) = (true, false);
        }
        if s.step == Step::Last && !crate::phone::is_phone() && s.code.is_none() {
            let made = crate::sync::code().is_none();
            s.code = Some((crate::sync::new_code(), made));
        }
        if let Some((_, made @ true)) = &mut s.code {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            *made = crate::sync::status().peers == 0;
        }
        // From the sentence on, signed in or not, so the wall has covers by the time it arrives.
        if s.covers() && s.step != Step::Hi {
            self.home_prep(ui);
        }
        self.setup_wall(&ctx, s);
        if let Some(t0) = s.ending {
            let now = ctx.input(|i| i.time);
            let ready = matches!(&*self.data.home.lock(), State::Ready(_) | State::Failed(_));
            if ready || now - t0 > HOME_WAIT {
                self.setup_leave(&ctx, s);
            }
            ctx.request_repaint();
        }
    }

    /// Collects the wall's covers from Home. It follows Home until the last page, where it only gets longer, so that no
    /// cover changes place in front of the user.
    fn setup_wall(&self, ctx: &Context, s: &mut Setup) {
        if s.step == Step::Hi {
            return;
        }
        let ready = |st: &State<Vec<Section>>| match st {
            State::Ready(v) => Some(v.clone()),
            _ => None,
        };
        let (home, settled) = {
            let g = self.data.home.lock();
            (ready(&g), matches!(&*g, State::Ready(_) | State::Failed(_)))
        };
        let explore = ready(&self.data.explore.lock());
        let ptr = |v: &Option<Arc<Vec<Section>>>| v.as_ref().map_or(0, |a| Arc::as_ptr(a) as usize);
        let of = (ptr(&home), ptr(&explore));
        if of != s.wall_of {
            s.wall_of = of;
            if s.step == Step::You {
                s.wall.clear();
            }
            gather(&mut s.wall, home.as_deref().map_or(&[], |v| v));
            if s.wall.len() < 45 {
                gather(&mut s.wall, explore.as_deref().map_or(&[], |v| v));
            }
        }
        if s.step == Step::Last && settled && s.wall.len() < 45 {
            self.data.ensure_explore(ctx);
        }
        if s.step == Step::You {
            let side = Vec2::splat(tile(ctx.content_rect()));
            s.wall.iter().take(30).for_each(|url| preload_cover(ctx, url, side));
        }
    }

    /// Hands over to the app.
    fn setup_leave(&mut self, ctx: &Context, s: &mut Setup) {
        let now = ctx.input(|i| i.time);
        (s.ending, s.left) = (None, Some(now));
        ACTIVE.store(false, Ordering::Relaxed);
        if crate::phone::is_phone() {
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Confirm);
            // The desktop lands once its window has opened up.
            if !reduced_motion() {
                let view = ctx.content_rect();
                // Pulled into sight, Home is already part of the way in and carries on from there.
                ctx.data_mut(|d| {
                    let t0 = d.get_temp::<(f64, Rect)>(land_id()).map_or(now, |l| l.0);
                    d.insert_temp(land_id(), (t0, view));
                });
            }
        }
    }

    fn setup_go(&mut self, ctx: &Context, s: &mut Setup, by: i32) {
        if s.ending.is_some() || s.left.is_some() {
            return;
        }
        let to = s.at() as i32 + by;
        if s.step == Step::You && (s.named || by > 0 && !s.linked) && !s.name.trim().is_empty() {
            crate::profile::save_name(&s.name);
        }
        if to >= STEPS.len() as i32 {
            return self.setup_end(ctx, s);
        }
        let to = to.max(0) as usize;
        if to == s.at() {
            return;
        }
        // The entrance plays on the way forward to a page that is out of sight, not on the way back to one.
        if by > 0 && s.shown[to] < 0.01 {
            s.entered[to] = ctx.input(|i| i.time);
        }
        s.step = STEPS[to];
        ctx.memory_mut(|m| m.stop_text_input());
        ctx.request_repaint();
    }

    fn setup_end(&mut self, ctx: &Context, s: &mut Setup) {
        // A code nobody scanned links nothing.
        if let Some((_, true)) = s.code.take() {
            crate::sync::unlink();
        }
        // The first song brings up the bar over the page; the side player waits to be opened.
        self.player_open &= s.again;
        s.ending = Some(ctx.input(|i| i.time));
        ctx.request_repaint();
    }

    // ---- The picture ----

    /// The pictures not worn, each with what it shows.
    fn setup_others(s: &Setup, chosen: Option<&str>) -> Vec<(Choice, String)> {
        let own = crate::profile::own_uri();
        let pics: [Option<&str>; 4] = std::array::from_fn(|i| s.accts[i].pic.as_deref().filter(|_| s.accts[i].on));
        let spare = own.is_some() && !(s.pic.is_none() && own == crate::profile::picture_uri());
        let url = |c: Choice| match c {
            Some(i) => pics[i].map(str::to_string),
            None => own.clone(),
        };
        others(&pics, chosen, spare).into_iter().filter_map(|c| Some((c, url(c)?))).collect()
    }

    fn setup_wear(ctx: &Context, s: &mut Setup, choice: Choice, url: &str) {
        if choice.is_some() {
            crate::profile::copy_from(ctx, url.to_string());
            s.pic = Some(url.to_string());
        } else {
            crate::profile::wear_own();
            s.pic = None;
        }
    }

    /// The picture worn: an account's by its own address, so nothing changes when the copy of it arrives a moment later.
    fn setup_shown(s: &Setup) -> Option<String> {
        s.pic.clone().or_else(crate::profile::picture_uri)
    }

    /// Where picture `choice` comes from, at its lower right: the service's logo, or a plus on the user's own.
    fn setup_badge(&self, ui: &Ui, choice: Choice, c: Pos2, r: f32, ground: Color32) {
        let b = c + Vec2::splat(r * 0.72);
        ui.painter().circle_filled(b, 10., ground);
        match choice {
            Some(i) => logo(ui, i, b, 16.),
            None => {
                ui.painter().circle_filled(b, 8., self.t.ax);
                icon(ui, icon!("plus"), b, 11., self.t.on_ax);
            }
        }
    }

    /// The picture button, `d` across at `pc`. On desktop the other pictures fan out over it under the pointer; the one
    /// chosen trades places with the one worn, each going round the other.
    fn setup_picture(&self, ui: &mut Ui, s: &mut Setup, pc: Pos2, d: f32, ground: Color32) {
        /// A picture in the arc: its radius, how far from the button's centre it is, and the angle to the next.
        const R: f32 = 22.;
        const OUT: f32 = 70.;
        const TURN: f32 = 40.;
        /// Critically damped, and the push to the side that bends their ways, in points a second.
        const SWAP: (f32, f32) = (220., 29.7);
        const PUSH: f32 = 650.;
        let (t, ctx, now, phone) = (self.t, ui.ctx().clone(), ui.input(|i| i.time), crate::phone::is_phone());
        let id = Id::NULL.with("setup-fan");
        let secs = if reduced_motion() { 0. } else { 0.28 };
        let button = Rect::from_center_size(pc, Vec2::splat(d));
        let dt = ui.input(|i| i.unstable_dt);
        s.fan.moving.retain_mut(|(_, at)| {
            at.iter_mut().for_each(|a| a.step(dt));
            !reduced_motion() && at.iter().any(|a| (a.to - a.x).abs() > 0.05 || a.v.abs() > 1.)
        });
        if !s.fan.moving.is_empty() {
            ctx.request_repaint();
        }
        let moving = |s: &Setup, c: Choice| s.fan.moving.iter().find(|m| m.0 == c).map(|m| m.1);
        let shown = Self::setup_shown(s);
        // Whose the worn one is; no account's means the user's own.
        let whose = s.pic.as_ref().and_then(|p| s.accts.iter().position(|a| a.pic.as_ref() == Some(p)));
        let hit = press(ui, "setup-own", button);

        let mut chosen = None;
        if !phone {
            let mut faces: Vec<_> = Self::setup_others(s, s.pic.as_deref()).into_iter().map(|(c, url)| (c, Some(url))).collect();
            if s.pic.is_some() && crate::profile::own_uri().is_none() {
                faces.push((None, None));
            }
            let find = |c: Choice| faces.iter().find(|f| f.0 == c).cloned();
            let kept: Vec<_> = s.fan.faces.iter().filter_map(|f| find(f.0)).collect();
            s.fan.faces = if kept.len() == faces.len() { kept } else { faces };
            // Loaded before the first look at them.
            s.fan.faces.iter().filter_map(|f| f.1.as_ref()).for_each(|url| [R * 2., d].into_iter().for_each(|w| preload_cover(&ctx, url, Vec2::splat(w))));

            let n = s.fan.faces.len();
            let place = |j: usize| pc + OUT * Vec2::angled(((j as f32 - (n as f32 - 1.) / 2.) * TURN - 90.).to_radians());
            let k = tween(&ctx, id, s.fan.open as u8 as f32, secs, |k| bezier(0.2, 0., 0., 1., k));
            // Closed, only the picture opens it; while any of it is out, everything up to the arc keeps it so.
            let inside = n > 0 && ui.is_enabled() && !s.server && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
                button.expand(8.).contains(p) || (s.fan.open || k > 0.) && p.y < button.min.y && p.distance(pc) < OUT + R + 8.
            });
            if inside {
                (s.fan.open, s.fan.away) = (true, None);
            } else if s.fan.open {
                s.fan.open = ui.is_enabled() && now - *s.fan.away.get_or_insert(now) < 0.12;
                ctx.request_repaint();
            }
            for j in 0..n {
                let late = 0.12 * j as f32;
                let kj = ((k - late) / (1. - late)).clamp(0., 1.);
                if kj <= 0. {
                    continue;
                }
                let (choice, url) = &s.fan.faces[j];
                let at = moving(s, *choice);
                let (off, r) = at.map_or((place(j) - pc, R), |a| (vec2(a[0].x, a[1].x), a[2].x));
                let c = pc + off * kj;
                let hover = id.with(("over", *choice));
                let mut size = r / R * (0.8 + 0.2 * kj);
                if s.fan.open && kj > 0.9 {
                    let h = press(ui, ("setup-face", j), Rect::from_center_size(c, Vec2::splat(R * 2.)));
                    size *= (1. + 0.08 * tween(&ctx, hover, h.hovered() as u8 as f32, secs / 2., ease_out)) * (1. - 0.07 * held(ui, &h));
                    if h.clicked() {
                        chosen = Some((j, off, R * size));
                    }
                } else {
                    size *= 1. + 0.08 * tween(&ctx, hover, 0., secs / 2., ease_out);
                }
                let from = mark(ui);
                if at.is_some() {
                    ui.painter().circle_filled(c, R + 2., ground);
                }
                match url {
                    Some(url) => {
                        self.avatar(ui, Some(url), c, R, Some(&s.name));
                        self.setup_badge(ui, *choice, c, R, ground);
                    }
                    None => {
                        ui.painter().circle_filled(c, R, self.setup_fills().1);
                        icon(ui, icon!("plus"), c, 19., t.tm);
                    }
                }
                squish(ui, from, c, size);
            }
        }

        // Over the rest, so the one that was worn passes behind it.
        let at = moving(s, whose);
        let (c, r) = at.map_or((pc, d / 2.), |a| (pc + vec2(a[0].x, a[1].x), a[2].x));
        let from = mark(ui);
        match &shown {
            Some(uri) => {
                if at.is_some() {
                    ui.painter().circle_filled(c, d / 2. + 2., ground);
                }
                self.avatar(ui, Some(uri), c, d / 2., Some(&s.name));
                self.setup_badge(ui, whose, c, d / 2., ground);
            }
            None => {
                ui.painter().circle_filled(c, d / 2., self.setup_fills().1);
                icon(ui, icon!("plus"), c, 22., if hit.hovered() && !phone { t.tx } else { t.tm });
            }
        }
        squish(ui, from, c, r / (d / 2.) * (1. - 0.05 * held(ui, &hit)));

        if let Some((j, off, size)) = chosen {
            let (choice, Some(url)) = s.fan.faces[j].clone() else { return crate::profile::pick(&ctx) };
            // From wherever either is, also midway through the last swap. The new one comes towards the user a little.
            let speed = |a: Option<[motion::Spring; 3]>| a.map_or([0.; 3], |a| a.map(|a| a.v));
            let out = s.fan.faces.iter().position(|f| f.0 == choice).map_or(Vec2::ZERO, |j| Vec2::angled(((j as f32 - (s.fan.faces.len() as f32 - 1.) / 2.) * TURN - 90.).to_radians()));
            let side = if out.x < -0.01 { out.rot90() } else { -out.rot90() } * PUSH;
            let go = |x: [f32; 3], v: [f32; 3], push: [f32; 3], to: [f32; 3]| std::array::from_fn(|i| motion::Spring { x: x[i], v: v[i] + push[i], to: to[i], k: SWAP.0, c: SWAP.1 });
            let new = go([off.x, off.y, size], speed(moving(s, choice)), [side.x, side.y, 160.], [0., 0., d / 2.]);
            let old = go([c.x - pc.x, c.y - pc.y, r], speed(at), [-side.x, -side.y, -120.], [out.x * OUT, out.y * OUT, R]);
            s.fan.moving.retain(|m| m.0 != choice && m.0 != whose);
            s.fan.moving.extend([(choice, new), (whose, old)]);
            // They trade places, so nobody else in the arc moves.
            s.fan.faces[j] = (whose, shown);
            Self::setup_wear(&ctx, s, choice, &url);
            ctx.request_repaint();
        } else if hit.clicked() {
            if phone && !Self::setup_others(s, s.pic.as_deref()).is_empty() {
                s.choosing = true;
            } else {
                crate::profile::pick(&ctx);
            }
        }
    }

    // ---- Pages ----

    /// One page in `r`: the window's setup rect on desktop (all of it for the last), the page's own on the phone.
    fn setup_page(&mut self, ui: &mut Ui, s: &mut Setup, step: Step, r: Rect) {
        match step {
            Step::Hi => self.setup_hi(ui, s, r),
            Step::You => self.setup_say(ui, s, r),
            Step::Last => self.setup_last(ui, s, r),
        }
    }

    /// The greeting; the logo above it, and on the way to the sentence the title too, are drawn over the pages.
    fn setup_hi(&mut self, ui: &mut Ui, s: &mut Setup, r: Rect) {
        let (t, ctx, born) = (self.t, ui.ctx().clone(), s.born.unwrap_or(f64::NEG_INFINITY));
        let next;
        let mut skip = false;
        if !crate::phone::is_phone() {
            let (c, dy) = rise(ui, "hi-me", born, 1.15, 0.42);
            let w = text_w(c.painter(), "Me", font_w(14.5, Weight::Semi)) + 48.;
            next = button(&c, &t, "me", Rect::from_center_size(pos2(r.center().x, r.min.y + 374. + dy), vec2(w, 44.)), "Me", 14.5, true);
            let (c, dy) = rise(ui, "hi-skip", born, 1.23, 0.42);
            let w = text_w(c.painter(), "Skip setup", font_w(14.5, Weight::Semi)) + 28.;
            let b = Rect::from_min_size(pos2(r.max.x - 22. - w, r.max.y - 64. + dy), vec2(w, 44.));
            skip = button(&c, &t, "skip", b, "Skip setup", 14.5, false);
        } else {
            let m = layout::metrics(&ctx, layout::screen(&ctx));
            let col = layout::column(r, 480.);
            // "Who's listening?" travels to the header (`setup_phone_logo`); the welcome back stays with its page.
            if s.linked {
                let (c, dy) = rise(ui, "hi-title", born, 0.65, 0.56);
                let name = s.name.trim();
                let text = if name.is_empty() { "Hi again.".into() } else { format!("Hi again,\n{name}.") };
                let mut job = egui::text::LayoutJob::simple(text, font_w(36., Weight::Display), t.tx, col.width() - 48.);
                job.halign = egui::Align::Center;
                let g = c.painter().layout_job(job);
                c.painter().galley(pos2(col.center().x, r.min.y + r.height() * 0.538 - g.size().y / 2. + dy), g, t.tx);
            }
            let (x, w, low) = (col.min.x + 24., col.width() - 48., r.max.y - m.bottom);
            // The buttons are gone before the header on its way up crosses them.
            let gone = (1. - 3. * s.pos).clamp(0., 1.);
            let (mut c, dy) = rise(ui, "hi-me", born, 1.15, 0.42);
            c.multiply_opacity(gone);
            let label = if s.linked { "Next" } else { "Me" };
            next = button(&c, &t, "me", Rect::from_min_size(pos2(x, low - 64. - 54. + dy), vec2(w, 54.)), label, 16., true);
            if !s.linked {
                let (mut c, dy) = rise(ui, "hi-pc", born, 1.23, 0.42);
                c.multiply_opacity(gone);
                let b = Rect::from_min_size(pos2(x, low - 4. - 48. + dy), vec2(w, 48.));
                let hit = press(&c, "setup-pc", b);
                let ink = t.tx.gamma_multiply(1. - 0.4 * held(&c, &hit));
                c.painter().text(b.center(), Align2::CENTER_CENTER, "I use Serafin on my PC", font_w(15., Weight::Semi), ink);
                if hit.clicked() {
                    s.scan = true;
                }
            }
        }
        if next {
            self.setup_go(&ctx, s, 1);
        }
        if skip {
            self.setup_end(&ctx, s);
        }
    }

    /// The chips' grounds, idle and on, a step up from whatever they stand on.
    fn setup_fills(&self) -> (Color32, Color32) {
        let t = self.t;
        if self.setup_ground() == t.s1 { (t.s2, t.s3) } else { (t.s1, t.s2) }
    }

    /// "I'm (picture) name. My music is on ..." laid out as running text, the accounts being its buttons.
    fn setup_say(&mut self, ui: &mut Ui, s: &mut Setup, r: Rect) {
        #[derive(Clone, Copy)]
        enum Bit {
            Word(&'static str),
            Who,
            Chip(usize),
        }
        let (t, ctx, phone) = (self.t, ui.ctx().clone(), crate::phone::is_phone());
        let t0 = if phone { f64::NEG_INFINITY } else { s.entered[1] };
        let full = layout::screen(&ctx);
        let m = layout::metrics(&ctx, full);
        let col = layout::column(r, if layout::rail(full) { 640. } else { 480. });
        let (left, width) = if phone { (col.min.x + 24., col.width() - 48.) } else { (r.min.x + 48., 692.) };
        let (size, line, pic, chip_h, ic) = if phone { (34., 61., 50., 50., 30.) } else { (40., 68.8, 52., 54., 33.) };
        let face = font_w(size, Weight::Display);
        let p = ui.painter().clone();
        let tw = |text: &str| text_w(&p, text, face.clone());
        let (space, dot) = (tw(" "), tw("."));
        let around = |i: usize| [("", ","), ("", ","), ("", ""), ("and ", ".")][i];
        let label = |i: usize| if i == 3 { "my server" } else { ROWS[i].1 };

        // The name's field follows its text, with a little to spare so it doesn't scroll.
        let fit = tw("your name").max(tw(&s.name)) + 26. + 6.;
        let (lead, gap) = if phone { (0., 8.) } else { (5., 3. + space) };
        let beside = lead + pic + gap + dot;
        // On the phone, a name too long to share the first line takes the next one whole.
        let alone = phone && tw("I'm") + space + beside + fit > width + 8.;
        let fw = if alone { width - beside } else if phone { fit } else { fit.min(330.) };
        let mut bits = vec![(Bit::Word("I'm"), tw("I'm"), false, 0), (Bit::Who, beside + fw, alone, 0)];
        let words: &[&str] = if phone { &["My music is on"] } else { &["My", "music", "is", "on"] };
        bits.extend(words.iter().map(|w| (Bit::Word(w), tw(w), phone, 1)));
        bits.extend((0..4).map(|i| {
            let (pre, post) = around(i);
            (Bit::Chip(i), tw(pre) + 10. + ic + 10. + tw(label(i)) + 14. + tw(post), phone && i == 0, 2 + i)
        }));
        let at = flow(bits.iter().map(|b| (b.1, b.2)), width, space);
        let tall = (at.last().map_or(0, |a| a.1) + 1) as f32 * line;
        let foot_low = r.max.y - m.bottom - 10.;
        let mut top = if phone { foot_low - 90. - tall } else { r.min.y + 88. };
        // The keyboard pushes it all up, but never the sentence's start off the screen.
        s.kb = if phone { (s.kb - m.bottom).min(top - r.min.y - m.top - 16.).max(0.) } else { 0. };
        top -= s.kb;
        s.head = if phone { ((top - r.min.y - m.top - 36.) / 24.).clamp(0., 1.) } else { 1. };

        let (idle, lit) = self.setup_fills();
        let mut connect = None;
        for (n, (&(bit, w, _, order), &(x, row))) in bits.iter().zip(&at).enumerate() {
            // Once the title is past where the sentence goes.
            let delay = if n == 0 { 0.4 } else { 0.5 + 0.075 * order as f64 };
            let (mut c, dy) = rise(ui, ("say", n), t0, delay, 0.42);
            let (x, cy) = (left + x, top + line * (row as f32 + 0.5) + dy);
            let text = |c: &Ui, x: f32, text: &str, ink: Color32| c.painter().text(pos2(x, cy), Align2::LEFT_CENTER, text, face.clone(), ink);
            match bit {
                Bit::Word(word) => {
                    text(&c, x, word, if n == 0 { t.tx } else { t.tm });
                }
                Bit::Who => {
                    let b = Rect::from_min_size(pos2(x + lead + pic + gap, cy - chip_h / 2.), vec2(fw, chip_h));
                    let te = field(&mut c, &t, "name", b, &mut s.name, "your name", false, Some((face.clone(), lit)));
                    if te.changed() {
                        s.named = true;
                    }
                    if !phone && !s.focused && s.step == Step::You {
                        if ctx.input(|i| i.time) - t0 > 0.9 {
                            s.focused = true;
                            if s.name.is_empty() {
                                te.request_focus();
                            }
                        }
                        ctx.request_repaint();
                    }
                    text(&c, b.max.x, ".", t.tm);
                    // After the name, for the arc over it goes on top of everything here.
                    self.setup_picture(&mut c, s, pos2(x + lead + pic / 2., cy), pic, self.setup_ground());
                }
                Bit::Chip(i) => {
                    let ((pre, post), mut x) = (around(i), x);
                    text(&c, x, pre, t.tm);
                    x += tw(pre);
                    let b = Rect::from_min_size(pos2(x, cy - chip_h / 2.), vec2(w - tw(pre) - tw(post), chip_h));
                    let on = s.accts[i].on;
                    let hit = press(&c, ("setup-chip", i), b);
                    let k = tween(&ctx, Id::NULL.with(("setup-chip", i)), (on || hit.hovered() && !phone) as u8 as f32, 0.25, ease_out);
                    let from = mark(&c);
                    c.painter().rect_filled(b, rad(13.), idle.lerp_to_gamma(lit, k));
                    // Fades in and out while its sign-in runs.
                    let pulse = if s.trying.is_some_and(|x| x.0 == i) {
                        ctx.request_repaint();
                        let phase = (ctx.input(|i| i.time) / 0.7 % 2.) as f32;
                        1. - 0.8 * (1. - (phase - 1.).abs())
                    } else {
                        1.
                    };
                    let (plain, colour) = crate::settings::source_icons(if i == 3 { s.accts[3].kind } else { ROWS[i].0 });
                    let ico = pos2(b.min.x + 10. + ic / 2., cy);
                    icon(&c, plain, ico, ic, t.tm.gamma_multiply(0.6 * (1. - k) * pulse));
                    icon(&c, colour.unwrap_or(plain), ico, ic, if colour.is_some() { Color32::WHITE } else { t.tx }.gamma_multiply(k * pulse));
                    text(&c, ico.x + ic / 2. + 10., label(i), t.tm.lerp_to_gamma(t.tx, k));
                    squish(&c, from, b.center(), 1. - 0.03 * held(&c, &hit));
                    text(&c, b.max.x, post, t.tm);
                    // Never signs out: a chip that is on does nothing.
                    if hit.clicked() && !on {
                        connect = Some(i);
                    }
                }
            }
        }
        if let Some(i) = connect {
            self.setup_connect(&ctx, s, i);
        }

        // The foot: how private this is, or what went wrong, and on.
        let (c, dy) = rise(ui, "say-foot", t0, 0.5 + 0.075 * 6., 0.42);
        let (note, ink) = match s.failed.filter(|i| !s.accts[*i].on) {
            Some(i) => (format!("{} sign-in didn't finish", ROWS[i].1), BAD),
            None => ("Sign-ins stay on this device.".into(), t.tm),
        };
        let (bh, pad, bs) = if phone { (54., 32., 16.) } else { (44., 24., 14.5) };
        let cy = if phone { foot_low - 27. - s.kb } else { r.min.y + 434. } + dy;
        let right = if phone { col.max.x - 24. } else { r.max.x - 28. };
        let bw = text_w(c.painter(), "Next", font_w(bs, Weight::Semi)) + 2. * pad;
        let next = Rect::from_min_size(pos2(right - bw, cy - bh / 2.), vec2(bw, bh));
        let mut nx = left;
        if ink != BAD {
            icon(&c, icon!("lock"), pos2(nx + 7., cy), 15., ink);
            nx += 21.;
        }
        let g = wrapped(c.painter(), &note, font(13.), ink, if phone { next.min.x - 10. - nx } else { 420. }, 2);
        c.painter().galley(pos2(nx, cy - g.size().y / 2.), g, ink);
        if !phone {
            let w = text_w(c.painter(), "Back", font_w(14.5, Weight::Semi)) + 28.;
            if button(&c, &t, "back", Rect::from_min_size(pos2(next.min.x - 4. - w, next.min.y), vec2(w, 44.)), "Back", 14.5, false) {
                return self.setup_go(&ctx, s, -1);
            }
        }
        if button(&c, &t, "next", next, "Next", bs, true) {
            self.setup_go(&ctx, s, 1);
        }
    }

    /// The wall of covers around the middle, which has the code for a phone, or on the phone itself a send-off.
    fn setup_last(&mut self, ui: &mut Ui, s: &mut Setup, r: Rect) {
        let (t, ctx, phone) = (self.t, ui.ctx().clone(), crate::phone::is_phone());
        let full = layout::screen(&ctx);
        let m = layout::metrics(&ctx, full);
        let (side, centre, ppp, ground) = (tile(full), r.center(), ctx.pixels_per_point(), self.setup_ground());
        // Edges on whole pixels, so the tiles meet without gaps.
        let snap = |v: f32| (v * ppp).round() / ppp;
        let (ex, ey) = (|x: i32| snap(centre.x + (x as f32 - 0.5) * side), |y: i32| snap(centre.y + (y as f32 - 0.5) * side));
        let cells = |x0, y0, x1, y1| Rect::from_min_max(pos2(ex(x0), ey(y0)), pos2(ex(x1), ey(y1)));
        let (nx, ny) = (((r.width() - side) / 2. / side).ceil() as i32, ((r.height() - side) / 2. / side).ceil() as i32);
        // The phone's button is three tiles wide, from the lowest row that leaves it room to the page's foot.
        let need = if layout::rail(full) { 0.99 * side } else { 110. };
        let low = (((r.max.y - need - centre.y) / side + 0.5).floor() as i32).max(2);
        let taken = |x: i32, y: i32| {
            x.abs() <= 1 && y.abs() <= 1
                || if phone { y >= low && x.abs() <= 1 } else { y == -2 && x <= -2 || y == 2 && (x == -3 || x >= 2) }
        };

        let (start, dur, gap, base) = if phone { (s.popped, 0.76, 0.15, 0.06) } else { (Some(s.entered[2]), 0.64, 0.17, 0.14) };
        let arrive = |e: Pos2| {
            let d = (e - centre).length() / side;
            let k = start.map_or(0., |t0| progress(&ctx, t0, base + (d - 1.8).max(0.) as f64 * gap, dur));
            (k, e + (centre - e) * 0.6)
        };

        no_glint(&ctx, true);
        let mut n = 0;
        for y in -ny..=ny {
            for x in -nx..=nx {
                if taken(x, y) {
                    continue;
                }
                let b = cells(x, y, x + 1, y + 1);
                let (k, from) = arrive(b.center());
                let url = s.wall.get(n).map(String::as_str);
                n += 1;
                emerge(ui, k, from, |ui| paint_slot(ui, url, b, rad(0.), false));
            }
        }
        no_glint(&ctx, false);

        let (mut back, mut go) = (false, false);
        let start_r = if phone { Rect::from_min_max(pos2(ex(-1), ey(low)), pos2(ex(2), r.max.y)) } else { cells(2, 2, 4, 3).intersect(r) };
        if !phone {
            let cap = cells(-3, -2, -1, -1).intersect(r);
            let linked = s.code.as_ref().is_some_and(|c| !c.1);
            let (k, from) = arrive(cap.center());
            emerge(ui, k, from, |ui| {
                ui.painter().rect_filled(cap, 0., ground);
                let text = if linked { "Your phone is linked" } else { "Scan to add your phone" };
                ui.painter().text(cap.center(), Align2::CENTER_CENTER, text, font_w(17., Weight::Bold), t.tx);
            });
            let b = cells(-3, 2, -2, 3).intersect(r);
            let (k, from) = arrive(b.center());
            emerge(ui, k, from, |ui| {
                let hit = press(ui, "setup-back", b);
                ui.painter().rect_filled(b, 0., if hit.hovered() { t.s2 } else { ground });
                ui.painter().text(b.center(), Align2::CENTER_CENTER, "Back", font_w(16., Weight::Semi), t.tx);
                back = hit.clicked();
            });
        }
        let (k, from) = arrive(start_r.center());
        let ending = s.ending.is_some();
        emerge(ui, k, from, |ui| {
            let hit = press(ui, "setup-start", start_r);
            let over = hit.hovered() && !phone;
            // Flush with the window's edges, so it darkens under a press instead of shrinking.
            let fill = t.ax.lerp_to_gamma(t.tx, if over { 0.12 } else { 0. }).lerp_to_gamma(Color32::BLACK, 0.1 * held(ui, &hit));
            ui.painter().rect_filled(start_r, 0., fill);
            let at = if phone { start_r.with_max_y(r.max.y - m.bottom).center() } else { start_r.center() };
            if ending {
                crate::page::spinner(ui.painter(), at, 10., ui.input(|i| i.time) as f32, t.on_ax);
            } else {
                ui.painter().text(at, Align2::CENTER_CENTER, "Start listening", font_w(if phone { 19. } else { 18. }, Weight::Semi), t.on_ax);
            }
            go = hit.clicked() && !ending;
        });

        let panel = cells(-1, -1, 2, 2);
        if phone {
            self.setup_sendoff(ui, s, panel);
        } else {
            let k = progress(&ctx, s.entered[2], 0.08, 0.46);
            let mut c = ui.new_child(UiBuilder::new().id_salt("setup-code").max_rect(panel));
            c.multiply_opacity(k);
            let from = mark(&c);
            self.setup_code(&mut c, s, panel);
            squish(&c, from, centre, 0.94 + 0.06 * k);
        }
        if back {
            self.setup_go(&ctx, s, -1);
        }
        if go {
            self.setup_end(&ctx, s);
        }
    }

    /// Desktop: the code that links a phone, with the logo in it, giving way to the user once it has.
    fn setup_code(&self, ui: &mut Ui, s: &mut Setup, panel: Rect) {
        let (t, ctx, ground) = (self.t, ui.ctx().clone(), self.setup_ground());
        let linked = tween(&ctx, Id::NULL.with("setup-linked"), s.code.as_ref().is_some_and(|c| !c.1) as u8 as f32, if reduced_motion() { 0. } else { 0.3 }, ease_out);
        // Gone once the user is in its place, or it would show through as the page fades.
        if linked < 1. {
            self.setup_qr(ui, s, panel);
        }
        if linked <= 0. {
            return;
        }
        ui.multiply_opacity(linked);
        ui.painter().rect_filled(panel, 0., ground);
        let c = panel.center();
        match Self::setup_shown(s) {
            Some(uri) => self.avatar(ui, Some(&uri), c, 88., Some(&s.name)),
            None => {
                ui.painter().circle_filled(c, 88., t.s2);
                icon(ui, icon!("serafin"), c, 132., t.ax);
            }
        }
        // A phone, cut out of the picture's edge: its body, screen and button.
        let phone = Rect::from_center_size(c + Vec2::splat(60.), vec2(46., 70.));
        let p = ui.painter();
        p.rect_filled(phone.expand(8.), rad(20.), ground);
        p.rect_filled(phone, rad(12.), t.ax);
        p.rect_filled(Rect::from_min_max(phone.min + vec2(7., 9.), phone.max - vec2(7., 18.)), rad(4.), ground);
        p.circle_filled(pos2(phone.center().x, phone.max.y - 9.), 3.5, ground);
    }

    fn setup_qr(&self, ui: &Ui, s: &mut Setup, panel: Rect) {
        let ctx = ui.ctx();
        ui.painter().rect_filled(panel, 0., Color32::WHITE);
        if let Some((code, _)) = &s.code {
            if s.qr.as_ref().is_none_or(|q| &q.0 != code) {
                // The highest correction level, for the logo covers part of it.
                if let Ok(qr) = qrcode::QrCode::with_error_correction_level(crate::sync::link_url(code), qrcode::EcLevel::H) {
                    s.qr = Some((code.clone(), qr.width(), qr.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect()));
                }
            }
        }
        if let Some((_, n, dark)) = &s.qr {
            let (n, ppp) = (*n, ctx.pixels_per_point());
            // Whole pixels to a module, or some would come out wider than others.
            let m = (290. * ppp / n as f32).floor().max(1.) / ppp;
            let half = m * n as f32 / 2.;
            let o = pos2(((panel.center().x - half) * ppp).round() / ppp, ((panel.center().y - half) * ppp).round() / ppp);
            let mut mesh = egui::Mesh::default();
            for i in dark.iter().enumerate().filter(|d| *d.1).map(|d| d.0) {
                mesh.add_colored_rect(Rect::from_min_size(o + vec2((i % n) as f32 * m, (i / n) as f32 * m), Vec2::splat(m)), Color32::BLACK);
            }
            ui.painter().add(mesh);
            // The mark is 15 modules; its picture is a quarter larger, for the outline round it.
            icon(ui, icon!("serafin-code"), o + Vec2::splat(half), m * 15. * 320. / 256., Color32::WHITE);
        }
    }

    /// Phone: the user, ready.
    fn setup_sendoff(&self, ui: &Ui, s: &Setup, panel: Rect) {
        let t = self.t;
        let k = (panel.width() / 228.).clamp(0.7, 1.2);
        let name = s.name.trim();
        let text = if name.is_empty() { "You're good to go.".into() } else { format!("You're good to go, {name}.") };
        let mut job = egui::text::LayoutJob::simple(text, font_w(20. * k, Weight::Bold), t.tx, 200. * k);
        job.halign = egui::Align::Center;
        let g = ui.painter().layout_job(job);
        let top = panel.center().y - (112. * k + 14. * k + g.size().y) / 2.;
        let c = pos2(panel.center().x, top + 56. * k);
        match Self::setup_shown(s) {
            Some(uri) => self.avatar(ui, Some(&uri), c, 56. * k, Some(name)),
            None => icon(ui, icon!("serafin"), c, 92. * k, t.ax),
        }
        ui.painter().galley(pos2(c.x, top + 126. * k), g, t.tx);
    }

    /// The form for an own server, `w` wide from `(x, y)`; returns the y below it.
    fn setup_server(&mut self, ui: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let t = self.t;
        let kinds = ["Navidrome", "Jellyfin"];
        crate::phone::controls::segmented(ui, &t, "setup-kind", Rect::from_min_size(pos2(x, y), vec2(w, 40.)), &kinds, &mut self.sources.form.kind);
        y += 52.;
        let f = &mut self.sources.form;
        for (key, text, hint, secret) in [("url", &mut f.url, "Server address", false), ("user", &mut f.user, "Username", false), ("secret", &mut f.secret, "Password", true)] {
            field(ui, &t, key, Rect::from_min_size(pos2(x, y), vec2(w, 42.)), text, hint, secret, None);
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

    /// What setup is drawn on: the window's own ground, so opening up doesn't change it.
    fn setup_ground(&self) -> Color32 {
        if !crate::phone::is_phone() && crate::glass::liquid_on() && !self.t.dark { self.t.s1 } else { self.t.s0 }
    }

    /// The app's logo, `size` wide. A click swaps it for the next kind. It is drawn once at `made` and scaled from there, so
    /// that moving it does not draw it anew every frame.
    pub(crate) fn setup_logo(&mut self, ui: &mut Ui, c: egui::Pos2, size: f32, made: f32, live: bool) {
        const POP: f64 = 0.28;
        let (t, ctx, now) = (self.t, ui.ctx().clone(), ui.input(|i| i.time));
        let id = Id::NULL.with("setup-logo");
        let (at, was, from) = ctx.data(|d| d.get_temp::<(f64, u8, f32)>(id)).unwrap_or((f64::NEG_INFINITY, 0, 1.));
        let p = if reduced_motion() { 1. } else { ((now - at) / POP).min(1.) as f32 };
        // The old one shrinks, the new one comes out of it a little too big.
        let (which, pop) = if p < 0.35 { (was, from - (from - 0.8) * p / 0.35) } else { (self.opts.logo.min(3), 0.8 + 0.2 * ease_out((p - 0.35) / 0.65) + 0.08 * ((p - 0.35) / 0.65 * std::f32::consts::PI).sin()) };
        if p < 1. {
            ctx.request_repaint();
        }
        let mut art = ui.new_child(UiBuilder::new());
        if crate::phone::is_phone() {
            // A drag there turns the page, not the logo.
            art.visuals_mut().disabled_alpha = 1.;
            art.disable();
        }
        match which {
            1 => crate::logo3d::show(&mut art, c, made, size / made * pop, t.ax),
            2 | 3 => crate::logo3d::show_still(&mut art, c, made, size / made * pop, t.ax, which == 3),
            _ => icon_scaled(ui, icon!("serafin"), c, made * 1.07, size / made * pop, t.ax),
        }
        let hit = press(ui, "setup-logo", Rect::from_center_size(c, vec2(size, size)));
        if live && hit.clicked() {
            // While the old one is still shrinking it just carries on; the new pick is what comes out.
            if p >= 0.35 {
                ctx.data_mut(|d| d.insert_temp(id, (now, self.opts.logo.min(3), pop)));
            }
            self.opts.logo = (self.opts.logo.min(3) + 1) % 4;
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
            #[cfg(target_os = "android")]
            crate::android::plan_app_icon(self.opts.logo);
            if self.opts.logo == 1 {
                crate::logo3d::push(&ctx, hit.interact_pointer_pos().map_or(Vec2::ZERO, |m| (m - c) / (size / 2.)));
            }
            ctx.request_repaint();
        }
    }

    /// Setup, alone in the window; false once it is over and the app may show.
    pub(crate) fn setup_desktop(&mut self, ui: &mut Ui, full: Rect) -> bool {
        use egui::ViewportCommand as Cmd;
        let Some(mut s) = self.setup.take() else { return false };
        let (t, ctx, now) = (self.t, ui.ctx().clone(), ui.input(|i| i.time));
        let (before, maximized) = *s.win.get_or_insert_with(|| {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if max {
                ctx.send_viewport_cmd(Cmd::Maximized(false));
            }
            ctx.send_viewport_cmd(Cmd::MinInnerSize(WINDOW));
            ctx.send_viewport_cmd(Cmd::MaxInnerSize(WINDOW));
            resize(&ctx, WINDOW);
            ((s.again && !max).then(|| full.size()), max)
        });
        let away = s.left.map_or(0., |t0| if reduced_motion() { 1. } else { ((now - t0) / (LEAVE * 0.7)).min(1.) as f32 });
        ui.painter().rect_filled(full, 0., self.setup_ground());
        if away >= 1. {
            let t0 = *s.grown.get_or_insert_with(|| {
                // Only now: Wayland doesn't say which screen a window is on until it has been shown.
                let size = before.unwrap_or_else(|| roomy(&ctx));
                // Held to its new size until it has it: Hyprland, for one, goes by the limits and not by what is asked for.
                ctx.send_viewport_cmd(Cmd::MaxInnerSize(if maximized { Vec2::INFINITY } else { size }));
                if maximized {
                    ctx.send_viewport_cmd(Cmd::Maximized(true));
                } else {
                    ctx.send_viewport_cmd(Cmd::MinInnerSize(size));
                    resize(&ctx, size);
                }
                now
            });
            ctx.request_repaint();
            // Lands when the window has its room; a tiled one never changes.
            if full.width() > WINDOW.x + 40. && now - t0 > 0.05 || now - t0 > 0.6 {
                ctx.send_viewport_cmd(Cmd::MaxInnerSize(Vec2::INFINITY));
                crate::settings::set_scale(&ctx, self.opts.ui_scale);
                if !reduced_motion() {
                    ctx.data_mut(|d| d.insert_temp(land_id(), (now, full)));
                }
                return false;
            }
            self.setup = Some(s);
            return true;
        }
        if s.covers() {
            self.setup_tick(ui, &mut s);
        } else {
            ctx.request_repaint();
        }
        let mut owned = App::region(ui, full);
        let ui = &mut owned;
        ui.set_opacity(1. - away);
        // Takes every click the page beneath would get, and moves the window.
        if ui.interact(full, ui.scope_id().with("setup-cover"), egui::Sense::click_and_drag()).drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(Cmd::StartDrag);
        }
        // A window that can't be made small has setup in its middle.
        let r = Rect::from_center_size(full.center(), WINDOW.min(full.size()));
        let secs = |v: f32| if reduced_motion() { 0. } else { v };
        let page_id = |i: usize| Id::NULL.with(("setup-page", i));
        let (glow_id, corner_id, logo_id) = (Id::NULL.with("setup-glow"), Id::NULL.with("setup-corner"), Id::NULL.with("setup-logo-on"));
        if s.born.is_none() {
            s.born = Some(now);
            // Where an earlier run left off is not where this one starts.
            (0..STEPS.len()).for_each(|i| tween_set(&ctx, page_id(i), (i == 0) as u8 as f32));
            let rest = [(glow_id, 1.), (corner_id, 0.), (logo_id, 1.), (Id::NULL.with("setup-linked"), 0.), (Id::NULL.with("setup-fan"), 0.)];
            rest.into_iter().for_each(|(id, v)| tween_set(&ctx, id, v));
        }
        // Pages turn with their buttons, the keys, or one push of the wheel each.
        let free = s.covers() && s.ending.is_none() && !s.server && self.link.is_none();
        let (wheel, keys) = ctx.input(|i| {
            let dy: f32 = i.events.iter().map(|e| if let egui::Event::MouseWheel { delta, .. } = e { delta.y } else { 0. }).sum();
            let any = |ks: &[Key]| ks.iter().any(|k| i.key_pressed(*k));
            (dy, any(&[Key::ArrowDown, Key::PageDown]) as i32 - any(&[Key::ArrowUp, Key::PageUp]) as i32)
        });
        let mut by = if ctx.memory(|m| m.focused().is_some()) { 0 } else { keys };
        if wheel != 0. {
            // A touchpad keeps sending long after the push.
            if now - s.wheel > 0.14 {
                by = -wheel.signum() as i32;
            }
            s.wheel = now;
        }
        // Enter goes on, from the name's field too.
        if modal::enter(&ctx) {
            by = 1;
        } else if !(0..STEPS.len() as i32).contains(&(s.at() as i32 + by)) {
            // Only a button, or Enter, ends setup.
            by = 0;
        }
        // Before the pages, so the key that turns one isn't seen by the next.
        if free && by != 0 {
            self.setup_go(&ctx, &mut s, by);
        }
        backdrop(ui, &t, full, tween(&ctx, glow_id, (s.step == Step::Hi) as u8 as f32, secs(0.42), ease_out));
        let cur = s.step;
        for i in 0..STEPS.len() {
            s.shown[i] = tween(&ctx, page_id(i), (i == cur as usize) as u8 as f32, secs(0.26), ease_out);
        }
        // The one in front last, to take the clicks.
        let mut order = STEPS;
        order.sort_by_key(|&step| step == cur);
        for step in order {
            let i = step as usize;
            if s.shown[i] <= 0. && step != cur {
                continue;
            }
            let mut page = ui.new_child(UiBuilder::new().id_salt(("setup-page", i)).max_rect(full));
            page.multiply_opacity(s.shown[i]);
            if step != cur || !s.covers() {
                page.visuals_mut().disabled_alpha = 1.;
                page.disable();
            }
            self.setup_page(&mut page, &mut s, step, if step == Step::Last { full } else { r });
        }
        s.home = s.step == Step::Last && now - s.entered[2] > 1.4;
        if s.step == Step::Last && !s.home {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // From the middle of the greeting to a header at the top left: up, then across, and back the same way.
        let k = tween(&ctx, corner_id, (s.step != Step::Hi) as u8 as f32, secs(0.82), |k| bezier(0.5, 0.05, 0.2, 1., k));
        let born = s.born.unwrap_or(now);
        let enter = progress(&ctx, born, 0.15, 0.8);
        let shown = tween(&ctx, logo_id, (s.step != Step::Last && s.covers()) as u8 as f32, secs(0.25), ease_out);
        if shown > 0. {
            let scale = egui::lerp(1.0..=HEAD_LOGO / 245., k);
            let size = 245. * scale * (0.9 + 0.1 * enter);
            let p = ui.painter();
            let [wide, narrow] = [40., 17.].map(|v| text_w(p, TITLE, font_w(v, Weight::Display)));
            // Its shape, not its box, on the sentence's left edge.
            let head = r.min + vec2(48. + HEAD_LOGO * 0.4, 28.);
            let beside = head + vec2(HEAD_LOGO * 0.4 + HEAD_GAP + narrow / 2., 0.);
            let apart = size * 0.4 + HEAD_GAP + egui::lerp(wide..=narrow, k) / 2.;
            let from = [r.min + vec2(390., 160.), r.min + vec2(390., 286.)];
            let [c, tc] = lockup(from, [head, beside], apart, k);
            let rise = progress(&ctx, born, 0.65, 0.56);
            title(ui, &t, tc + vec2(0., 10. * (1. - rise)), [40., 17.], k, shown * rise);
            let mut art = ui.new_child(UiBuilder::new().id_salt("setup-art").max_rect(full));
            art.multiply_opacity(shown * enter);
            self.setup_logo(&mut art, c, size, if k >= 0.999 { HEAD_LOGO } else { 245. }, s.covers() && s.step == Step::Hi);
        }
        if self.opts.custom_titlebar {
            let c = pos2(full.max.x - 28., full.min.y + 28.);
            let hit = press(ui, "setup-close", Rect::from_center_size(c, vec2(32., 32.)));
            // Over covers it needs a ground of its own.
            let last = s.step == Step::Last;
            if last {
                ui.painter().circle_filled(c, 16., self.setup_ground());
            }
            icon(ui, icon!("x"), c, 15., if last || hit.hovered() { t.tx } else { t.tm });
            if hit.clicked() {
                ctx.send_viewport_cmd(Cmd::Close);
            }
        }

        if s.server {
            let mut answer = None;
            let closed = modal::show(&ctx, &t, "setup-server", 360., |c| {
                c.title(crate::settings::source_icons(crate::sources::TYPES[self.sources.form.kind.min(1)]).0, "Your server");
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
            }
        }
        self.setup = Some(s);
        true
    }

    // ---- Phone ----

    /// Setup over the whole phone screen; draws its sheets too.
    pub(crate) fn setup_phone(&mut self, ui: &mut Ui, full: Rect, ime: f32) {
        let Some(mut s) = self.setup.take() else { return };
        let (t, ctx, now) = (self.t, ui.ctx().clone(), ui.input(|i| i.time));
        let m = layout::metrics(&ctx, full);
        let h = full.height();
        let up = Id::NULL.with("setup-up");
        if !s.covers() && (reduced_motion() || ctx.data(|d| d.get_temp::<motion::Spring>(up)).is_none_or(|l| l.x > h)) {
            return;
        }
        // Whether Home was drawn beneath this frame.
        let under = s.wants_home();
        s.born.get_or_insert(now);
        // The sentence's page cuts this down to how far it moves.
        s.kb = ime;
        if s.covers() {
            self.setup_tick(ui, &mut s);
        } else {
            ctx.request_repaint();
        }
        let mut owned = App::region(ui, full);
        let ui = &mut owned;
        if s.covers() {
            ui.interact(full, ui.scope_id().with("setup-cover"), egui::Sense::click_and_drag());
        }

        // Pages turn like a feed. The whole page is the handle, buttons included: a press that moves is no click.
        let (n, at) = (STEPS.len(), s.at() as f32);
        let pan = scroll::vertical_in(&ctx, full, false).filter(|_| s.covers() && s.ending.is_none() && !scroll::modal(&ctx));
        let last = s.step == Step::Last;
        match pan {
            Some((dy, None)) => s.finger = Some(s.finger.unwrap_or(s.pos) - dy / h),
            Some((_, Some(v))) => {
                if let Some(f) = s.finger.take() {
                    let by = turn(f - at, -v / h);
                    if by > 0 && last {
                        // Past the last page is the app, there at once: the hand has already opened it.
                        self.setup_go(&ctx, &mut s, by);
                        self.setup_leave(&ctx, &mut s);
                        motion::kick(&ctx, up, -v);
                    } else if by > 0 || at > 0. {
                        self.setup_go(&ctx, &mut s, by);
                    }
                }
            }
            None => s.finger = None,
        }
        let give = |f: f32| if f < 0. { f * 0.3 } else { f.min(n as f32 - 1.) };
        // Pulled up past the last page, it slides off what is beneath.
        let pulled = s.finger.filter(|_| last).map(|f| (f - at).max(0.) * h);
        let lift = motion::drag(&ctx, up, pulled, if s.covers() { 0. } else { h * 1.1 }, motion::P).max(0.);
        if s.covers() && !reduced_motion() {
            // Home comes in as far as the page is pulled, and goes back out with it.
            ctx.data_mut(|d| {
                if lift > 0.5 {
                    d.insert_temp(land_id(), (now - (0.6 * lift / h) as f64, full));
                } else {
                    d.remove::<(f64, Rect)>(land_id());
                }
            });
        }
        s.pos = motion::drag(&ctx, Id::NULL.with("setup-pos"), s.finger.map(give), s.at() as f32, motion::PAGE);

        // The wall arrives in its own time, once its page is nearly there.
        if s.pos < 1.3 {
            s.popped = None;
        } else if s.pos > 1.8 {
            s.popped.get_or_insert(now);
        }
        s.home = s.step == Step::Last && s.popped.is_some_and(|t0| now - t0 > 1.4) || lift > 0.5 || pulled.is_some_and(|p| p > 0.);
        if s.step == Step::Last && !s.home {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // With the last page over all of it, the ground would only hide the Home it slides off.
        if s.covers() && !(s.pos > 1.999 && under) {
            ui.painter().rect_filled(full, 0., t.s0);
            backdrop(ui, &t, full, (1. - s.pos).clamp(0., 1.));
        }
        let cur = s.step;
        for step in STEPS {
            // Under the last page, over the others.
            if step == Step::Last {
                self.setup_phone_logo(ui, &mut s, full, m.top);
            }
            let off = step as usize as f32 - s.pos;
            if off.abs() >= 1. || !s.covers() && step != Step::Last {
                continue;
            }
            let lifted = if step == Step::Last { lift } else { 0. };
            let r = full.translate(vec2(0., off * h - lifted));
            let mut page = ui.new_child(UiBuilder::new().id_salt(("setup-page", step as usize)).max_rect(r));
            // The wall's bottom row reaches past its page, which slides away with something else beneath.
            page.set_clip_rect(if step == Step::Last { r.intersect(full) } else { full });
            if step != cur || !s.covers() {
                page.visuals_mut().disabled_alpha = 1.;
                page.disable();
            }
            if step != Step::Last {
                self.setup_page(&mut page, &mut s, step, r);
                continue;
            }
            // The last page is a sheet of its own, rounded like the screen while it is on the move.
            let p = ui.painter().clone();
            let saved = (r != full).then(|| crate::phone::corners::save(&p, r));
            p.rect_filled(r, 0., t.s0);
            self.setup_page(&mut page, &mut s, step, r);
            if let Some(k) = saved {
                crate::phone::corners::restore(&p, r, k);
            }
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

    /// The logo and title as far along their way from the greeting to the header as the page is, then off with the sentence.
    fn setup_phone_logo(&mut self, ui: &mut Ui, s: &mut Setup, full: Rect, top: f32) {
        if !s.covers() {
            return;
        }
        let (ctx, w, h, k) = (ui.ctx().clone(), full.width(), full.height(), s.pos.clamp(0., 1.));
        let col = layout::column(full, if layout::rail(full) { 640. } else { 480. });
        let born = s.born.unwrap_or(f64::NEG_INFINITY);
        let enter = progress(&ctx, born, 0.15, 0.8);
        // A sentence pushed up into the header's room takes it.
        let room = 1. - k * (1. - s.head);
        if room <= 0. {
            return;
        }
        let made = (245. * h / 790.).min(245.);
        let size = made * egui::lerp(1.0..=HEAD_LOGO / made, k) * (0.9 + 0.1 * enter);
        let start = pos2(full.min.x + w / 2., full.min.y + h * 0.38);
        let head = pos2(col.min.x + 24. + HEAD_LOGO * 0.4, full.min.y + top + 28.);
        let off = vec2(0., -(s.pos - 1.).max(0.) * h - s.pos.min(0.) * h);
        let c = if s.linked {
            arc(start, pos2(start.x, egui::lerp(start.y..=head.y, 0.7)), head, k)
        } else {
            let p = ui.painter();
            let [wide, narrow] = [36., 18.5].map(|v| text_w(p, TITLE, font_w(v, Weight::Display)));
            let beside = head + vec2(HEAD_LOGO * 0.4 + HEAD_GAP + narrow / 2., 0.);
            let apart = size * 0.4 + HEAD_GAP + egui::lerp(wide..=narrow, k) / 2.;
            let [c, tc] = lockup([start, pos2(start.x, full.min.y + h * 0.538)], [head, beside], apart, k);
            let rise = progress(&ctx, born, 0.65, 0.56);
            title(ui, &self.t, tc + off + vec2(0., 10. * (1. - rise)), [36., 18.5], k, rise * room);
            c
        };
        let mut art = ui.new_child(UiBuilder::new().id_salt("setup-art").max_rect(full));
        art.multiply_opacity(enter * room);
        self.setup_logo(&mut art, c + off, size, if k >= 0.999 { HEAD_LOGO } else { made }, s.step == Step::Hi);
    }

    fn setup_sheets(&mut self, ctx: &Context, s: &mut Setup) {
        let t = self.t;
        let mut open = s.choosing;
        let mut pick = None;
        sheet::sheet(ctx, &t, "setup-picture", &mut open, |ui| {
            sheet::title(ui, &t, "Profile picture");
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(10.);
                let chip = |ui: &mut Ui| ui.allocate_exact_size(Vec2::splat(48.), egui::Sense::click());
                let (r, files) = chip(ui);
                ui.painter().circle_filled(r.center(), 24., t.s3);
                icon(ui, icon!("dir"), r.center(), 20., t.tx);
                if files.clicked() {
                    pick = Some(None);
                }
                for (choice, url) in Self::setup_others(s, None) {
                    let (r, hit) = chip(ui);
                    self.avatar(ui, Some(&url), r.center(), 24., Some(&s.name));
                    let worn = choice.is_some() && s.pic.as_ref() == Some(&url);
                    if worn {
                        ui.painter().circle_stroke(r.center(), 27., egui::Stroke::new(2., t.ax));
                    }
                    if hit.clicked() {
                        pick = Some(Some((choice, url, worn)));
                    }
                }
            });
            ui.add_space(12.);
        });
        let picked = pick.is_some();
        match pick {
            Some(None) => crate::profile::pick(ctx),
            Some(Some((choice, url, false))) => Self::setup_wear(ctx, s, choice, &url),
            _ => {}
        }
        s.choosing = open && !picked;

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
        s.server = open;

        let mut open = s.scan;
        let mut typed = false;
        let mut read = None;
        sheet::full_sheet(ctx, &t, "setup-scan", &mut open, false, false, |ui| {
            sheet::title(ui, &t, "Scan the code on your PC");
            ui.add_space(8.);
            read = crate::phone::scan::view(ui, &t);
            ui.add_space(16.);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), egui::Sense::hover());
            typed = sheet::button(ui, "Type the code instead", t.s3, t.tx, r);
        });
        if typed {
            open = false;
            self.link = Some(crate::link::Link::Enter(String::new()));
        }
        if let Some(code) = read.filter(|_| open) {
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Confirm);
            open = !crate::link::pair(&code);
        }
        s.scan = open;
        if !open && !sheet::visible(ctx, "setup-scan") {
            crate::phone::scan::close(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_starts_stacked_and_ends_side_by_side() {
        let (from, to) = ([pos2(390., 160.), pos2(390., 286.)], [pos2(65., 28.), pos2(150., 28.)]);
        for (k, want) in [(0., from), (1., to)] {
            let got = lockup(from, to, 85., k);
            assert!(got.iter().zip(want).all(|(a, b)| a.distance(b) < 0.01), "{got:?}");
        }
    }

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
    fn the_sentence_wraps_where_it_must_and_where_told() {
        let at = flow([(40., false), (50., false), (30., false), (10., true)], 100., 5.);
        assert_eq!(at, [(0., 0), (45., 0), (0., 1), (0., 2)]);
        // One too wide for any line still gets one, without an empty one before it.
        assert_eq!(flow([(200., false)], 100., 5.), [(0., 0)]);
    }

    #[test]
    fn the_pictures_to_choose_leave_out_the_worn_one() {
        let pics = [Some("a"), None, Some("c"), None];
        assert_eq!(others(&pics, Some("a"), true), [Some(2), None]);
        assert_eq!(others(&pics, None, false), [Some(0), Some(2)]);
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
