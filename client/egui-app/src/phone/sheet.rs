//! Phone UI: bottom sheets. 1:1 with the mockup's `sheetOpen` / `sheetList` / `confirmSheet`: scrim .55, radius 28, drag the handle to dismiss.

use super::gesture::{haptic, Haptic};
use super::layout::{metrics, PAD, ROW_H, SHEET_R};
use super::motion::{self, Spring};
use crate::gfx::{font, font_w, icon_scaled, press, trunc, Weight};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, CornerRadius, Id, Key, Modifiers, Rect, Sense, Ui, UiBuilder};

pub(super) const HANDLE_H: f32 = 28.;
const DANGER: Color32 = Color32::from_rgb(0xff, 0x9f, 0xb4);

pub struct Item<'a> {
    pub label: &'a str,
    pub desc: Option<&'a str>,
    pub icon: Option<&'static str>,
    pub icon_size: f32,
    pub danger: bool,
    /// Picture shown in place of the icon.
    pub art: Option<&'a str>,
    pub round: bool,
    /// Can't be used now; `desc` says why.
    pub dim: bool,
}

impl<'a> Item<'a> {
    pub fn new(label: &'a str) -> Self {
        Item { label, desc: None, icon: None, icon_size: 22., danger: false, art: None, round: false, dim: false }
    }
    pub fn desc(mut self, d: &'a str) -> Self {
        self.desc = Some(d);
        self
    }
    pub fn icon(mut self, i: &'static str) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// A sheet's drag state. One number places it: `u`, the points of sheet and content pulled up from below the screen.
/// Up to the screen it is the sheet's height; past that the sheet stays put and the rest scrolls its content.
#[derive(Clone, Copy, Default)]
struct Pos {
    /// Where the finger has `u`, while it drags.
    finger: Option<f32>,
    /// The height it last stood at, floating; it keeps that while sliding or sinking, so it moves as one piece.
    stood: f32,
    /// Where a release left it above the opening height; `None` is the opening height.
    up: Option<f32>,
    opened: f64,
}

/// Where the content of a sheet was painted last: from which shape on, how far aside, and its top.
#[derive(Clone, Copy)]
struct Painted {
    pass: u64,
    from: usize,
    aside: f32,
    top: f32,
}

/// The page a sheet turned from, in its place beside this one: which side that is (1 for one further in, -1 for back), and what
/// it looked like, how far aside and where its top was.
#[derive(Clone)]
struct Turn {
    dir: f32,
    born: u64,
    before: std::sync::Arc<Vec<egui::epaint::ClippedShape>>,
    aside: f32,
    top: f32,
    /// The turn that led to the page further out, which counts again once this one is back there.
    outer: Option<std::sync::Arc<Turn>>,
}

/// The sheet `from`, on screen right now, goes on as the sheet `to`, opened in this frame: the same sheet takes the new one's
/// height while their contents push each other aside, `to` coming in from the right, or from the left with `back`.
pub fn hand_over(ctx: &Context, from: &str, to: &str, back: bool) {
    let (a, b) = (Id::NULL.with(("sheet", from)), Id::NULL.with(("sheet", to)));
    let now = ctx.cumulative_pass_nr();
    let Some(was) = ctx.data(|d| d.get_temp::<Painted>(a.with("painted"))).filter(|p| p.pass == now) else { return };
    let Some(y) = ctx.data(|d| d.get_temp::<Spring>(a.with("y"))) else { return };
    let layer = egui::LayerId::new(egui::Order::Foreground, a.with("layer"));
    let shapes = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().skip(was.from + 1).filter(|s| !matches!(s.shape, egui::Shape::Noop | egui::Shape::Callback(_))).cloned().collect::<Vec<_>>())).unwrap_or_default();
    let wide = super::layout::screen(ctx).width();
    crate::menu::first_frame(ctx, b.with("layer"));
    ctx.data_mut(|d| {
        for key in ["k", "aim"] {
            if let Some(s) = d.get_temp::<Spring>(a.with(key)) {
                d.insert_temp(b.with(key), s);
            }
        }
        if let Some(h) = d.get_temp::<f32>(a.with("h")) {
            d.insert_temp(b.with("h"), h);
        }
        let pos = d.get_temp::<Pos>(a.with("pos")).unwrap_or_default();
        d.insert_temp(b.with("pos"), Pos { finger: None, up: None, ..pos });
        d.insert_temp(b.with("y"), y);
        d.remove::<Spring>(a.with("y"));
        // Let go of partway through a swipe back, it goes on from there.
        let from = if back { (was.aside.abs() / wide).min(1.) } else { 0. };
        let outer = d.get_temp::<Turn>(a.with("turn")).and_then(|t| if back || t.dir < 0. { t.outer } else { Some(std::sync::Arc::new(t)) });
        d.insert_temp(b.with("turn-k"), Spring::new(from, motion::P.0, motion::P.1));
        d.insert_temp(b.with("turn"), Turn { dir: if back { -1. } else { 1. }, born: now, before: std::sync::Arc::new(shapes), aside: was.aside, top: was.top, outer });
    });
    ctx.request_repaint();
}

/// [`progress`] for what belongs to the first page of the sheet: it is gone while another one is shown.
pub fn first_progress(ctx: &Context, id: &str) -> (f32, f32) {
    let (k, below) = progress(ctx, id);
    let key = Id::NULL.with(("sheet", id));
    let (turn, at) = ctx.data(|d| (d.get_temp::<Turn>(key.with("turn")), d.get_temp::<Spring>(key.with("turn-k")).map_or(1., |s| s.x.clamp(0., 1.))));
    let share = match turn {
        None => 1.,
        Some(t) if t.outer.is_some() => 0.,
        Some(t) if t.dir < 0. => at,
        Some(_) => 1. - at,
    };
    (k * share, below)
}

/// The content of the sheet `id` has a page of its own to go back from in this frame, and takes the gestures for that.
pub fn own_back(ctx: &Context, id: &str) {
    let now = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(("sheet", id)).with("own-back"), now));
}

/// How far a gesture to go back holds the page inside the sheet at `rect` aside, or that it was let go of far enough: a swipe
/// here, or the system's own (Android's predictive back), whose end comes as its key instead.
pub fn back_held(ctx: &Context, rect: Rect) -> Option<super::scroll::Back> {
    let system = super::scroll::peek(ctx);
    if system > 0. {
        // It shows where it leads without going there yet.
        return Some(super::scroll::Back::Held(0.6 * system));
    }
    super::scroll::sheet_back(ctx, rect)
}

/// Whether the sheet `id` is a page further in, with one to go back to.
pub fn deeper(ctx: &Context, id: &str) -> bool {
    ctx.data(|d| d.get_temp::<Turn>(Id::NULL.with(("sheet", id)).with("turn"))).is_some_and(|t| t.dir > 0. || t.outer.is_some())
}

/// Whether the page before the sheet `id` was asked for in this frame, by a swipe or the system's back. Ask after drawing it.
pub fn went_back(ctx: &Context, id: &str) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(Id::NULL.with(("sheet", id)).with("back"))).is_some()
}

/// How dark the page is behind an open sheet, of 255.
pub const SCRIM: f32 = 140.;

/// Share of the screen a tall sheet opens to; the rest is reached by pulling up.
const OPEN_SHARE: f32 = 0.66;

/// Bottom sheet while `*open`; slides in and out with the shared spring. `build` lays out the content (title, rows, buttons) in a ui of the sheet's inner width.
/// Pulling up grows a tall sheet to the top and then scrolls it (a short one gives a little). Closes (sets `*open = false`) on scrim tap, Esc, or a pull down.
pub fn sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, build: impl FnOnce(&mut Ui)) {
    sheet_inner(ctx, t, id, open, (false, true), false, false, 0., |_| {}, build);
}

/// [`sheet`] that keeps `above` points free over itself, however far it is pulled up, and has `behind` drawn between the page
/// and itself, clipped as its content is.
#[allow(clippy::too_many_arguments)]
pub fn sheet_over(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, above: f32, behind: impl FnOnce(&mut Ui), build: impl FnOnce(&mut Ui)) {
    sheet_inner(ctx, t, id, open, (false, true), false, false, above, behind, build);
}

/// Whether the sheet `id` is turning, or has turned, from another page.
pub fn turned(ctx: &Context, id: &str) -> bool {
    ctx.data(|d| d.get_temp::<Turn>(Id::NULL.with(("sheet", id)).with("turn"))).is_some()
}

/// How far the sheet `id` has come to its opening height, 0..1, and how many points it still lies below that. Both hold
/// steady when content loading in changes that height.
pub fn progress(ctx: &Context, id: impl std::hash::Hash + std::fmt::Debug) -> (f32, f32) {
    ctx.data(|d| d.get_temp(Id::NULL.with(("sheet", id)).with("progress"))).unwrap_or((0., 0.))
}

/// Bottom sheet that opens straight to its full content height (up to the status bar) instead of stopping at `OPEN_SHARE`.
/// `freeze_drag` suppresses sheet pull/scroll while an inner drag control owns the touch; `paused` lets a child sheet sit on top.
pub fn full_sheet(
    ctx: &Context,
    t: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    open: &mut bool,
    freeze_drag: bool,
    paused: bool,
    build: impl FnOnce(&mut Ui),
) {
    sheet_inner(ctx, t, id, open, (true, false), freeze_drag, paused, 0., |_| {}, build);
}

/// As tall as the screen allows whatever is in it, and floating on glass. `build` also gets where its content is when the sheet is at rest.
pub fn page_sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, build: impl FnOnce(&mut Ui, Rect)) {
    let scr = super::layout::screen(ctx);
    let m = metrics(ctx, scr);
    let float = crate::glass::liquid_on();
    let (side, under) = if float { (PAD - 4., (PAD - 4.).max(m.bottom)) } else { (0., 0.) };
    let tall = scr.height() - m.top - 32. - under;
    let span = super::layout::column(scr, 600.).shrink2(vec2(side + PAD, 0.));
    let top = scr.max.y - under - tall + HANDLE_H;
    let rest = Rect::from_min_max(pos2(span.min.x, top), pos2(span.max.x, top + tall - HANDLE_H - 16. - if float { 0. } else { m.bottom }));
    sheet_inner(ctx, t, id, open, (true, true), false, false, 0., |_| {}, |ui| {
        build(ui, rest);
        ui.allocate_exact_size(rest.size(), Sense::hover());
    });
}

#[allow(clippy::too_many_arguments)]
fn sheet_inner(
    ctx: &Context,
    t: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    open: &mut bool,
    // Opens to its whole height; floats on glass.
    (full_open, floats): (bool, bool),
    freeze_drag: bool,
    paused: bool,
    above: f32,
    behind: impl FnOnce(&mut Ui),
    build: impl FnOnce(&mut Ui),
) {
    let id = Id::NULL.with(("sheet", id));
    let (sp, hid, pid) = (id.with("y"), id.with("h"), id.with("pos"));
    let scr = super::layout::screen(ctx);
    let now = ctx.input(|i| i.time);
    let cur = ctx.data(|d| d.get_temp::<Spring>(sp));
    if cur.is_none() {
        if !*open {
            return;
        }
        ctx.data_mut(|d| {
            d.remove::<Turn>(id.with("turn"));
            d.insert_temp(sp, Spring::new(0., motion::P.0, motion::P.1));
            d.insert_temp(pid, Pos { opened: now, ..Default::default() });
            d.insert_temp(id.with("k"), Spring::new(0., motion::P.0, motion::P.1));
            d.remove::<Spring>(id.with("aim"));
            // The last menu's height; the first frame measures this one while the sheet is still off screen.
            d.remove::<f32>(hid);
        });
    } else if !*open && cur.is_some_and(|s| s.settled() && s.x < 0.5) {
        ctx.data_mut(|d| d.remove::<Spring>(sp));
        return;
    }
    // A page of a sheet: the one before it is still on screen in this very frame.
    let turn = ctx.data(|d| d.get_temp::<Turn>(id.with("turn")));
    if turn.as_ref().is_some_and(|t| t.born == ctx.cumulative_pass_nr()) {
        return;
    }
    let inner_page = turn.as_ref().is_some_and(|t| t.dir > 0.);
    if inner_page && *open && !paused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
        ctx.data_mut(|d| d.insert_temp(id.with("back"), true));
    }
    if *open && !paused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
        *open = false;
    }
    if *open {
        super::scroll::block(ctx, scr, true);
    }
    let m = metrics(ctx, scr);
    // On glass a sheet floats: clear of the edges by what the blob above it is, and of the navigation bar.
    let float = floats && crate::glass::liquid_on();
    let (side, under) = if float { (PAD - 4., (PAD - 4.).max(m.bottom)) } else { (0., 0.) };
    let kb = (super::shell::ime(ctx) - m.bottom).max(0.);
    // The content's whole height (measured last frame), the tallest the sheet gets, and the height it opens to.
    let all = ctx.data(|d| d.get_temp::<f32>(hid)).unwrap_or(0.);
    let full = all.min(scr.height() - kb - m.top - 8. - above - under);
    let rest = if full_open || kb > 0. { full } else { full.min(scr.height() * OPEN_SHARE) };
    let mut pos = ctx.data(|d| d.get_temp::<Pos>(pid)).unwrap_or_default();
    // Only a touch that began on this sheet: not the end of the long press that opened it.
    let fresh = ctx.input(|i| i.pointer.press_start_time()).is_some_and(|at| at > pos.opened);
    let pan = super::scroll::vertical_in(ctx, scr, true).filter(|_| *open && !paused && !freeze_drag && fresh);
    let mut release = None;
    if let Some((dy, up)) = pan {
        match up {
            Some(v) => release = pos.finger.map(|u| (u, -v)),
            None => pos.finger = Some((pos.finger.unwrap_or_else(|| cur.map_or(0., |s| s.x)) - dy).max(0.)),
        }
    } else if !*open || !ctx.input(|i| i.pointer.any_down()) {
        release = pos.finger.map(|u| (u, 0.));
    }
    if let Some((u, v)) = release {
        pos.finger = None;
        if u > full + 0.5 {
            // Scrolled into the content: coast on, but never back into shrinking the sheet.
            pos.up = Some((u + v * 0.25).clamp(full, all));
        } else {
            // Material's bottom sheet thresholds: 125 dp/s or 56 dp of travel settles it the way it went.
            if u < rest - 0.5 && (v < -125. || (rest - u > 56. && v < 125.)) {
                haptic(Haptic::Confirm);
                *open = false;
            }
            pos.up = (full > rest && u >= rest && (v > 125. || (v > -125. && u > (rest + full) / 2.))).then_some(full);
        }
        motion::kick(ctx, sp, v);
        if rest > 0. && u < rest {
            motion::kick(ctx, id.with("k"), v / rest);
        }
    }
    // Past the end it resists.
    let held = pos.finger.map(|u| if u > all { all + ((u - all) * 0.25).min(48.) } else { u });
    // The system's back gesture sinks it, and letting go raises it again.
    // It turns the page where there is one to go back to.
    let own_back = ctx.data(|d| d.get_temp::<u64>(id.with("own-back"))) == Some(ctx.cumulative_pass_nr());
    let peek = if paused || inner_page || own_back { 0. } else { super::scroll::peek(ctx) };
    let target = if *open { pos.up.map_or(rest, |u| u.clamp(rest, all.max(rest))) * (1. - 0.25 * peek) } else { 0. };
    ctx.data_mut(|d| d.insert_temp(pid, pos));
    let u = motion::drag(ctx, sp, held, target, motion::P).max(0.);
    // A sheet with nothing to scroll lifts with the pull; a taller one stops at the top and its content moves instead.
    let shown = if all <= full + 0.5 { u } else { u.min(full) };
    let scroll = (u - shown).max(0.);
    // `rest` eased with `u`'s own spring, and the progress on its own, so that late content does not wind either back.
    let aim = if rest > 0. { motion::tick(ctx, id.with("aim"), rest, motion::P) } else { 0. };
    let target_k = if *open && rest > 0. { 1. - 0.25 * peek } else { 0. };
    let held_k = held.filter(|_| rest > 0.).map(|u| (u / rest).min(1.));
    let progress = motion::drag(ctx, id.with("k"), held_k, target_k, motion::P).clamp(0., 1.);
    let (height, gap) = if float {
        if (u - rest).abs() < 0.5 || u > rest {
            pos.stood = rest;
            ctx.data_mut(|d| d.insert_temp(pid, pos));
        }
        floating(shown, aim, pos.stood, under)
    } else {
        (shown, 0.)
    };
    ctx.data_mut(|d| d.insert_temp(id.with("progress"), (progress, (aim - shown + under - gap).max(0.))));
    // One layer for scrim and sheet: as two areas the one last pressed (the scrim, on every dismissal) was raised over the other,
    // and the next sheet opened dimmed under its own scrim, with every tap on it landing on the scrim.
    egui::Area::new(id.with("layer")).order(egui::Order::Foreground).fixed_pos(scr.min).constrain(false).interactable(*open && !paused).fade_in(false).show(ctx, |ui| {
        // Sliding out, the sheet takes no touches: the next tap goes to the page.
        let sense = if *open && !paused { Sense::click_and_drag() } else { Sense::hover() };
        if ui.allocate_rect(scr, sense).clicked() && *open && !paused {
            *open = false;
        }
        ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((SCRIM * progress) as u8));
        let top = scr.max.y - kb * progress - gap - shown;
        let span = super::layout::column(scr, 600.);
        let bottom = if float { top + height } else { scr.max.y };
        let sheet = Rect::from_min_max(pos2(span.min.x + side, top), pos2(span.max.x - side, bottom.max(top + 1.)));
        let low = if float { SHEET_R as u8 } else { 0 };
        let mut back = ui.new_child(UiBuilder::new().id_salt(id.with("behind")).max_rect(sheet));
        back.set_clip_rect(Rect::from_min_max(pos2(sheet.min.x, top + HANDLE_H), sheet.max));
        behind(&mut back);
        super::player::paint_modal_bg(ui, sheet, CornerRadius { nw: SHEET_R as u8, ne: SHEET_R as u8, sw: low, se: low }, t);
        ui.allocate_rect(sheet, sense);
        handle(ui, sheet, 1.);
        let inner = Rect::from_min_size(pos2(sheet.min.x + PAD, top + HANDLE_H - scroll), vec2(sheet.width() - 2. * PAD, all.max(scr.height())));
        let clip = Rect::from_min_max(pos2(sheet.min.x, top + HANDLE_H), sheet.max);
        // The page before it leaves to the other side, or waits there for a swipe back.
        let mut aside = 0.;
        if let Some(t) = &turn {
            let mut held = None;
            if inner_page && *open && !paused && !own_back {
                match back_held(ctx, sheet) {
                    Some(super::scroll::Back::Held(k)) => held = Some(1. - k),
                    Some(super::scroll::Back::Commit) => {
                        ctx.data_mut(|d| d.insert_temp(id.with("back"), true));
                    }
                    _ => {}
                }
            }
            let k = motion::drag(ctx, id.with("turn-k"), held, 1., motion::P).clamp(0., 1.);
            // Back at a page that itself was turned to: a swipe goes on from there to the one before.
            if t.dir < 0. && k > 0.999 {
                ctx.data_mut(|d| match &t.outer {
                    Some(o) => drop(d.insert_temp(id.with("turn"), (**o).clone())),
                    None => d.remove::<Turn>(id.with("turn")),
                });
            }
            let w = scr.width();
            aside = t.dir * (1. - k) * w;
            if k < 1. {
                let by = vec2(-t.dir * k * w - t.aside, top - t.top);
                for s in t.before.iter() {
                    let mut shape = s.shape.clone();
                    shape.translate(by);
                    ui.painter().with_clip_rect(s.clip_rect.translate(by).intersect(clip)).add(shape);
                }
            }
        }
        let from = ui.painter().add(egui::Shape::Noop).0;
        let painted = Painted { pass: ctx.cumulative_pass_nr(), from, aside, top };
        ctx.data_mut(|d| d.insert_temp(id.with("painted"), painted));
        let mut body = ui.new_child(UiBuilder::new().id_salt(id.with("body")).max_rect(inner.translate(vec2(aside, 0.))));
        body.set_clip_rect(clip);
        build(&mut body);
        let new = HANDLE_H + body.min_rect().height() + 16. + if float { 0. } else { m.bottom };
        if (new - all).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(hid, new));
            ctx.request_repaint();
        }
    });
}

/// The drag handle of the sheet at `sheet`.
pub(super) fn handle(ui: &Ui, sheet: Rect, alpha: f32) {
    let at = pos2(sheet.center().x, sheet.min.y + HANDLE_H / 2.);
    ui.painter().rect_filled(Rect::from_center_size(at, vec2(36., 4.)), 2., Color32::from_white_alpha((64. * alpha) as u8));
}

/// A floating sheet `shown` points of the way up to `rest`: its height, and how far its bottom stands off the screen's. It
/// ends past the screen by enough to take its shadow with it.
fn floating(shown: f32, rest: f32, stood: f32, under: f32) -> (f32, f32) {
    const SHADOW: f32 = 24.;
    let base = if stood > 0. { stood.min(rest) } else { rest };
    let k = if base > 0. { (shown / base).clamp(0., 1.) } else { 0. };
    (shown.max(base), egui::lerp(-SHADOW..=under, k))
}

/// Whether the sheet `id` is still on screen (open, or sliding out).
pub fn visible(ctx: &Context, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    ctx.data(|d| d.get_temp::<Spring>(Id::NULL.with(("sheet", id)).with("y"))).is_some()
}

/// Sheet heading (20 / bold).
pub fn title(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_space(2.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    trunc(ui.painter(), r.left_center() + vec2(4., 0.), r.width() - 8., text, font_w(20., Weight::Bold), t.tx);
    ui.add_space(6.);
}

fn picture(ui: &Ui, url: &str, r: Rect, round: bool) {
    let c = crate::gfx::rad(if round { r.width() / 2. } else { 8. });
    // Empty while the address is still being looked up.
    crate::gfx::paint_slot(ui, Some(url).filter(|u| !u.is_empty()), r, c, false);
}

/// The heading of a page further in: a chevron to the one before it, and the title. True when that is pressed.
pub fn page_title(ui: &mut Ui, t: &Theme, text: &str, sub: &str, room: f32) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
    let back = crate::gfx::glyph_button(ui, "sheet-back", pos2(r.min.x + 16., r.center().y), 44., icon!("back"), 22., t.tx).clicked();
    let (x, w) = (r.min.x + 44., r.width() - 44. - room);
    let dy = if sub.is_empty() { 0. } else { 11. };
    trunc(ui.painter(), pos2(x, r.center().y - dy), w, text, font_w(20., Weight::Bold), t.tx);
    if !sub.is_empty() {
        trunc(ui.painter(), pos2(x, r.center().y + 12.), w, sub, font(13.), t.tm);
    }
    back
}

/// What the sheet is about: picture, title and subtitle, with an optional separator below.
pub fn head(ui: &mut Ui, t: &Theme, title: &str, sub: &str, art: Option<&str>, round: bool, sep: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::hover());
    let mut x = r.min.x + 4.;
    if let Some(u) = art {
        picture(ui, u, Rect::from_min_size(pos2(x, r.center().y - 28.), vec2(56., 56.)), round);
        x += 70.;
    }
    let w = r.max.x - x - 4.;
    let dy = if sub.is_empty() { 0. } else { 11. };
    trunc(ui.painter(), pos2(x, r.center().y - dy), w, title, font_w(17., Weight::Bold), t.tx);
    trunc(ui.painter(), pos2(x, r.center().y + dy), w, sub, font(13.), t.tm);
    if sep {
        divider(ui, t);
    } else {
        ui.add_space(12.);
    }
}

pub fn divider(ui: &mut Ui, t: &Theme) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.), Sense::hover());
    let col = if super::player::has_backdrop(ui.ctx()) { t.tx.gamma_multiply(0.12) } else { t.s3 };
    ui.painter().hline(r.x_range().shrink(4.), r.center().y, (1., col));
}

/// Tiles side by side: icon over a short label. Returns the id tapped.
pub fn quick(ui: &mut Ui, t: &Theme, items: &[(usize, &'static str, &str)]) -> Option<usize> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.), Sense::hover());
    let bw = (r.width() - 8. * (items.len() as f32 - 1.)) / items.len() as f32;
    let mut hit = None;
    let hl_base = if t.dark { Color32::WHITE } else { Color32::BLACK };
    for (n, (id, ic, label)) in items.iter().enumerate() {
        let b = Rect::from_min_size(pos2(r.min.x + n as f32 * (bw + 8.), r.min.y), vec2(bw, r.height()));
        let resp = press(ui, ("sheet-quick", id), b);
        let pe = super::liquid::PressEffect::update(ui, &resp, 0.8);
        let body = pe.rect;
        let p = ui.painter();
        p.rect_filled(body, 16., t.tx.gamma_multiply(0.06));
        let hl = hl_base.gamma_multiply(0.05 * pe.hover + 0.08 * pe.amount.max(0.0));
        if hl.a() > 0 {
            p.rect_filled(body, 16., hl);
        }
        icon_scaled(ui, ic, pos2(body.center().x, body.center().y - 10. * pe.scale), 22., pe.scale, t.tx);
        ui.painter().text(pos2(body.center().x, body.center().y + 16. * pe.scale), Align2::CENTER_CENTER, label, font(12. * pe.scale), t.tm);
        if resp.clicked() {
            hit = Some(*id);
        }
    }
    hit
}

/// Wrapped paragraph under the title.
pub fn message(ui: &mut Ui, t: &Theme, text: &str, size: f32) {
    let g = ui.painter().layout(text.into(), font(size), t.tm, ui.available_width() - 8.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 10.), Sense::hover());
    ui.painter().galley(r.min + vec2(4., 0.), g, t.tm);
}

/// One list row: 56 high, optional icon, label over description, check on the right when `checked`.
pub fn row(ui: &mut Ui, t: &Theme, it: &Item, checked: bool) -> egui::Response {
    let (_, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H.max(if it.desc.is_some() { 60. } else { 0. })), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let pe = super::liquid::PressEffect::update(ui, &resp, 0.8);
    let body = pe.rect;
    let p = ui.painter();
    let hl_base = if t.dark { Color32::WHITE } else { Color32::BLACK };
    let hl = hl_base.gamma_multiply(0.05 * pe.hover + 0.08 * pe.amount.max(0.0));
    if hl.a() > 0 {
        p.rect_filled(body, 16., hl);
    }
    let col = if it.danger { DANGER } else if it.dim { t.tf } else { t.tx };
    let mut x = body.min.x + 12.;
    // Icons and pictures share one centred column, so every label starts on the same line.
    if it.icon.is_some() || it.art.is_some() {
        match (it.art, it.icon) {
            (Some(u), _) => picture(ui, u, Rect::from_center_size(pos2(x + 18., body.center().y), vec2(36., 36.) * pe.scale), it.round),
            (None, Some(ic)) => icon_scaled(ui, ic, pos2(x + 18., body.center().y), it.icon_size, pe.scale, col),
            _ => {}
        }
        x += 50.;
    }
    let w = body.max.x - x - 12. - if checked { 34. } else { 0. };
    let dy = if it.desc.is_some() { 10. } else { 0. };
    trunc(p, pos2(x, body.center().y - dy), w, it.label, font_w(16., Weight::Medium), col);
    if let Some(d) = it.desc {
        trunc(p, pos2(x, body.center().y + dy + 1.), w, d, font(13.), if it.dim { t.tf } else { t.tm });
    }
    if checked {
        icon_scaled(ui, icon!("check"), pos2(body.max.x - 12. - 11., body.center().y), 22., pe.scale, t.tx);
    }
    resp
}

/// A row that is only there to be read: things that can't be picked now, how many and why, beside a fan of their covers.
pub fn stack(ui: &mut Ui, t: &Theme, label: &str, sub: &str, arts: &[Option<String>]) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::hover());
    crate::gfx::cover_stack(ui, arts, pos2(r.min.x + 30., r.center().y), 40.);
    let (x, w) = (r.min.x + 62., r.width() - 74.);
    trunc(ui.painter(), pos2(x, r.center().y - 10.), w, label, font_w(16., Weight::Medium), t.tf);
    trunc(ui.painter(), pos2(x, r.center().y + 11.), w, sub, font(13.), t.tf);
}

/// Pill button (52 high) that swells toward the pointer while pressed.
pub fn button(ui: &mut Ui, label: &str, bg: Color32, fg: Color32, r: Rect) -> bool {
    let resp = press(ui, ("sheet-btn", label), r);
    let pe = super::liquid::PressEffect::update(ui, &resp, 0.8);
    let body = pe.rect;
    let radius = body.height() * 0.5;
    let p = ui.painter();
    p.rect_filled(body, radius, bg);
    let hl_base = if (bg.r() as u16 * 3 + bg.g() as u16 * 6 + bg.b() as u16) < 1280 { Color32::WHITE } else { Color32::BLACK };
    let hl = hl_base.gamma_multiply(0.05 * pe.hover + 0.08 * pe.amount.max(0.0));
    if hl.a() > 0 {
        p.rect_filled(body, radius, hl);
    }
    p.text(body.center(), Align2::CENTER_CENTER, label, font_w(15. * pe.scale, Weight::Semi), fg);
    resp.clicked()
}

/// Title and rows; returns the index of the tapped row (the sheet closes). `cur` gets the check mark.
pub fn list_sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, heading: &str, items: &[Item], cur: Option<usize>) -> Option<usize> {
    let mut hit = None;
    sheet(ctx, t, id, open, |ui| {
        title(ui, t, heading);
        for (n, it) in items.iter().enumerate() {
            if row(ui, t, it, cur == Some(n)).clicked() {
                hit = Some(n);
            }
        }
    });
    if hit.is_some() {
        *open = false;
    }
    hit
}

/// Title, message and Cancel / confirm buttons. `Some(true)` on confirm, `Some(false)` on Cancel; either closes. Dismissing by scrim or drag gives `None`.
pub fn confirm_sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, heading: &str, msg: &str, confirm: &str, kind: crate::modal::Kind) -> Option<bool> {
    let mut out = None;
    sheet(ctx, t, id, open, |ui| {
        title(ui, t, heading);
        message(ui, t, msg, 15.);
        ui.add_space(8.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
        let (a, b) = (Rect::from_min_max(r.min, pos2(r.center().x - 5., r.max.y)), Rect::from_min_max(pos2(r.center().x + 5., r.min.y), r.max));
        if button(ui, "Cancel", t.s3, t.tx, a) {
            out = Some(false);
        }
        let (fill, ink) = if kind == crate::modal::Kind::Danger { crate::modal::fill(t, kind) } else { (t.axc, t.tx) };
        if button(ui, confirm, fill, ink, b) {
            out = Some(true);
        }
    });
    if out.is_some() {
        *open = false;
    }
    out
}

/// Three sheets to open from the `motion` gallery.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let st = Id::NULL.with("sheet-gallery");
    let mut s = ctx.data(|d| d.get_temp::<(bool, bool, u8)>(st)).unwrap_or((std::env::var_os("SERAFIN_GALLERY_SHEET").is_some(), false, 1));
    for (n, name) in ["List sheet", "Confirm sheet"].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(full.min.x + 16. + n as f32 * 150., full.min.y + 300.), vec2(140., 40.));
        if button(ui, name, t.s3, t.tx, r) {
            if n == 0 { s.0 = true } else { s.1 = true }
        }
    }
    let items = [Item::new("Play next").icon(icon!("mnext")), Item::new("Add to queue").desc("Plays after the current queue").icon(icon!("plus")), Item::new("Remove").danger()];
    if let Some(n) = list_sheet(&ctx, t, "g-list", &mut s.0, "Song options", &items, Some(s.2 as usize)) {
        s.2 = n as u8;
    }
    confirm_sheet(&ctx, t, "g-conf", &mut s.1, "Clear audio cache?", "This removes saved audio. Songs stream again the next time you play them.", "Clear cache", crate::modal::Kind::Danger);
    ctx.data_mut(|d| d.insert_temp(st, s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_floating_sheet_slides_whole_and_grows_past_its_height() {
        assert_eq!(floating(0., 300., 0., 24.), (300., -24.));
        assert_eq!(floating(300., 300., 300., 24.), (300., 24.));
        assert_eq!(floating(500., 300., 300., 24.), (500., 24.));
        // Content that grows: the bottom stays where it was.
        assert_eq!(floating(300., 400., 300., 24.), (300., 24.));
    }

    #[test]
    fn the_scrim_stays_as_a_menu_turns_its_first_page() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(pos2(0., 0.), vec2(400., 800.));
        let t = Theme::new(30., 0.1, 0.01, true);
        let (mut a, mut b) = (true, false);
        for n in 0..120 {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(n as f64 / 60.), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let turn = n == 90;
                sheet(&ctx, &t, "a", &mut a, |ui| {
                    ui.allocate_space(vec2(300., 300.));
                    if turn {
                        hand_over(&ctx, "a", "b", false);
                    }
                });
                if turn {
                    (a, b) = (false, true);
                }
                sheet(&ctx, &t, "b", &mut b, |ui| drop(ui.allocate_space(vec2(300., 200.))));
            });
            out.textures_delta.clear();
            let dim: u32 = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect == screen => Some(r.fill.a() as u32),
                _ => None,
            }).sum();
            assert!(n < 89 || (135..=140).contains(&dim), "frame {n}: {dim}");
        }
    }
}
