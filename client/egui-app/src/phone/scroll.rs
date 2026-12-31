//! Phone UI: touch panning. One gesture tracker for the whole screen decides the axis once (after the touch slop) and hands the
//! drag to exactly one consumer: the page under the finger (vertical, with a fling) or the horizontal strip it began on.
//! egui's own drag scrolling is switched off, so a vertical drag that starts on a strip scrolls the page, and pills, sheets
//! and the player never scroll what is behind them.

use eframe::egui::{emath::TSTransform, layers::ShapeIdx, scroll_area::{DragScroll, ScrollAreaOutput, ScrollSource}, vec2, Context, Id, LayerId, Pos2, Rect, ScrollArea, Ui, Vec2};

/// Movement before a touch counts as a drag (Android's touch slop; `UIPanGestureRecognizer` takes 10).
const SLOP: f32 = if IOS { 10. } else { 8. };
/// Lists glide, give and bounce as each system's own do.
pub(crate) const IOS: bool = cfg!(target_os = "ios");
/// `ViewConfiguration`'s fling limits, in dp/s (points are dp on a phone).
const MIN_FLING: f32 = 50.;
const MAX_FLING: f32 = 8000.;
/// A back swipe starting this close to the left edge wins over rows, strips and sliders (the system's own edge gesture sits outside it).
const BACK_BAND: f32 = 56.;

#[derive(Clone, Copy, Default)]
struct Pan {
    origin: Option<Pos2>,
    last: Pos2,
    /// 0 undecided, 1 horizontal, 2 vertical.
    axis: u8,
    d: Vec2,
    v: Vec2,
    up: bool,
    down: bool,
    strip: Option<Id>,
    hit_block: bool,
    hit_modal: bool,
    hit_handle: bool,
    /// Whether this drag is a back swipe; decided once, when the axis locks.
    back: Option<bool>,
    /// A back swipe is past the commit distance.
    armed: bool,
    /// Origin of a tap that ended this frame before locking an axis.
    tap_origin: Option<Pos2>,
    /// Last known pointer position while held (Android emits `PointerGone` on lift, clearing `latest_pos`).
    last_pos: Option<Pos2>,
    /// Recent finger positions with their times, for the release velocity (like Android's VelocityTracker: the last 100 ms).
    samples: [(f64, Pos2); 16],
    n: usize,
}

#[derive(Clone, Default)]
struct Lists {
    /// (rect, modal): areas whose touches never reach the page behind (dock, mini pill, open player; a sheet is modal).
    blocks: Vec<(Rect, bool)>,
    strips: Vec<(Id, Rect)>,
    /// Rows and sliders that keep a rightward drag for themselves.
    keeps: Vec<Rect>,
    /// Drag handles that own vertical drags, so page scrolling and back swipes ignore touches starting on them.
    handles: Vec<Rect>,
    /// The last scroll area drawn under the touch: areas are drawn bottom to top, so the topmost one owns the drag (read next frame).
    claim: Option<Id>,
}

#[derive(Clone, Default)]
struct Frames {
    cur: Lists,
    prev: Lists,
}

fn key() -> Id {
    Id::NULL.with("phone-pan")
}

/// Call once per frame before anything is drawn.
pub fn begin_frame(ctx: &Context) {
    // Every scroll area here gets its offset from this module each frame; egui's own rubber band would spring against
    // that past the end of a list, which shows as jitter. [`post`] draws the give itself.
    if ctx.global_style().spacing.scroll.kinetic.rubber_band {
        ctx.all_styles_mut(|s| s.spacing.scroll.kinetic.rubber_band = false);
    }
    let mut f: Frames = ctx.data(|d| d.get_temp(key())).unwrap_or_default();
    f.prev = std::mem::take(&mut f.cur);
    let mut p: Pan = ctx.data(|d| d.get_temp(key().with("pan"))).unwrap_or_default();
    let (pressed, down, pos, origin, released, now) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.latest_pos(), i.pointer.press_origin(), i.pointer.any_released(), i.time));
    // A lift can arrive with `PointerGone` in the same frame, which clears `latest_pos`.
    let pos = pos.or_else(|| ctx.input(|i| i.pointer.interact_pos()).filter(|_| released));
    if p.up || (!down && !released) || (pos.is_none() && !released) {
        p.origin = None;
    }
    (p.d, p.up, p.down, p.tap_origin) = (Vec2::ZERO, false, down, None);
    if pressed {
        p = Pan { origin, last: origin.unwrap_or_default(), last_pos: pos.or(origin), ..Pan::default() };
        if let Some(o) = origin {
            p.hit_block = f.prev.blocks.iter().any(|(r, m)| !m && r.contains(o));
            p.hit_modal = f.prev.blocks.iter().any(|(r, m)| *m && r.contains(o));
            p.hit_handle = f.prev.handles.iter().any(|r| r.contains(o));
        }
        p.down = true;
    }
    if let Some(pt) = pos {
        if down || pressed {
            p.last_pos = Some(pt);
        }
    }
    // Like VelocityTracker, the lift itself is no sample unless the finger moved with it: a repeat of the last position reads as a stop.
    if let (true, Some(pos)) = (down || (released && p.n > 0 && pos != Some(p.samples[p.n - 1].1)), pos) {
        if p.n < p.samples.len() {
            p.samples[p.n] = (now, pos);
            p.n += 1;
        } else {
            p.samples.rotate_left(1);
            p.samples[p.n - 1] = (now, pos);
        }
    }
    if let (Some(o), Some(pos)) = (p.origin, pos) {
        // The release frame counts too: a quick flick can move and lift within it, and would otherwise pass as a tap.
        if down || released {
            let tot = pos - o;
            if p.axis == 0 {
                let strip = f.prev.strips.iter().rev().find(|(_, r)| r.contains(o)).map(|s| s.0);
                let kept = f.prev.keeps.iter().any(|r| r.contains(o));
                // Where a back swipe is possible any rightward drag may lock horizontal, not just one from the edge: pages only
                // scroll vertically, so a sideways drag on plain content would otherwise never become a drag at all.
                let edge_back = tot.x > 0. && (o.x <= BACK_BAND || ctx.data(|d| d.get_temp::<bool>(key().with("back-ok"))).unwrap_or(false));
                let has_horiz = strip.is_some() || kept || p.hit_block || edge_back;
                if has_horiz {
                    if tot.x.abs().max(tot.y.abs()) > SLOP {
                        p.axis = if tot.x.abs() > tot.y.abs() { 1 } else { 2 };
                        p.last = if p.axis == 1 { o + vec2(SLOP * tot.x.signum(), 0.) } else { o + vec2(0., SLOP * tot.y.signum()) };
                        if p.axis == 1 {
                            p.strip = strip;
                        }
                    }
                } else if tot.y.abs() > SLOP {
                    p.axis = 2;
                    p.last = o + vec2(0., SLOP * tot.y.signum());
                }
            }
            if p.axis != 0 {
                p.d = pos - p.last;
                p.last = pos;
            }
        }
    }
    if released && !pressed {
        if p.axis != 0 {
            (p.up, p.v) = (true, release_velocity(&p.samples[..p.n], now));
        } else {
            p.tap_origin = p.origin;
            p.origin = None;
        }
    } else if released && p.axis == 0 {
        p.tap_origin = p.origin;
    }
    ctx.data_mut(|d| {
        d.insert_temp(key(), f);
        d.insert_temp(key().with("pan"), p);
        d.insert_temp(key().with("page-scroll"), PageScroll::default());
    });
    if p.origin.is_some() || p.up {
        ctx.request_repaint();
    }
}

/// Finger velocity at release, as Android's `VelocityTracker` computes it (its "impulse" strategy) over the last 100 ms; zero when the
/// finger rested before lifting.
fn release_velocity(s: &[(f64, Pos2)], now: f64) -> Vec2 {
    let Some(&(t1, _)) = s.last() else { return Vec2::ZERO };
    if now - t1 > 0.06 {
        return Vec2::ZERO;
    }
    let s = &s[s.iter().position(|(t, _)| t1 - t <= 0.1).unwrap_or(0)..];
    let speed = |work: f32| work.signum() * (2. * work.abs()).sqrt();
    let axis = |of: fn(Pos2) -> f32| {
        let mut work = 0.;
        for (i, w) in s.windows(2).enumerate() {
            let dt = (w[1].0 - w[0].0) as f32;
            if dt > 0. {
                let v = (of(w[1].1) - of(w[0].1)) / dt;
                work += (v - speed(work)) * v.abs();
                if i == 0 {
                    work *= 0.5;
                }
            }
        }
        speed(work)
    };
    vec2(axis(|p| p.x), axis(|p| p.y))
}

/// The release velocity of the drag that ended this frame.
pub fn velocity(ctx: &Context) -> Vec2 {
    pan(ctx).v
}

/// How far the system's back gesture is (0 when there is none), for what a back would close to show it coming.
pub fn peek(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp(key().with("peek"))).unwrap_or(0.)
}

pub fn set_peek(ctx: &Context, k: f32) {
    ctx.data_mut(|d| d.insert_temp(key().with("peek"), k));
}

/// Android's own fling: `OverScroller`'s spline (AOSP, Apache 2.0), in dp.
#[derive(Clone, Copy, Default)]
pub struct Spline {
    t: f32,
    duration: f32,
    distance: f32,
    done: f32,
    /// Current velocity; 0 at rest.
    pub v: f32,
}

impl Spline {
    pub fn new(v: f32) -> Self {
        if IOS {
            return Spline { v, ..Default::default() };
        }
        // ln 0.78 / ln 0.9, and ViewConfiguration's scroll friction times OverScroller's physical coefficient (g, inches, 160 dpi).
        const DECEL: f32 = 2.358_201_8;
        const DRAG: f32 = 0.015 * 9.80665 * 39.37 * 160. * 0.84;
        let v = v.clamp(-MAX_FLING, MAX_FLING);
        if v.abs() < MIN_FLING {
            return Spline::default();
        }
        let l = (0.35 * v.abs() / DRAG).ln();
        Spline { t: 0., duration: (l / (DECEL - 1.)).exp(), distance: v.signum() * DRAG * (DECEL / (DECEL - 1.) * l).exp(), done: 0., v }
    }

    /// How far it travels in the next `dt` seconds.
    pub fn step(&mut self, dt: f32) -> f32 {
        if self.v == 0. {
            return 0.;
        }
        if IOS {
            return ios_glide(&mut self.v, dt);
        }
        self.t += dt;
        let a = (self.t / self.duration).min(1.);
        let at = spline(a);
        let d = self.distance * at - self.done;
        self.done += d;
        self.v = if a < 1. { (spline(a + 0.01) - at) / 0.01 * self.distance / self.duration } else { 0. };
        d
    }
}

/// `UIScrollView`'s glide at its normal deceleration rate: the velocity keeps 0.998 of itself each millisecond.
fn ios_glide(v: &mut f32, dt: f32) -> f32 {
    const RATE: f32 = 2.002; // -1000 ln 0.998
    let left = (-RATE * dt).exp();
    let d = *v * (1. - left) / RATE;
    *v *= left;
    if v.abs() < 8. {
        *v = 0.;
    }
    d
}

/// `UIScrollView`'s give past an end: pulled `x` past it, a list `view` long shows this much.
pub(crate) fn ios_give(x: f32, view: f32) -> f32 {
    x.signum() * view * (1. - 1. / (x.abs() * 0.55 / view + 1.))
}

/// The offset shown for a finger that has moved a list to `raw`, and (`back`) the finger's offset for one shown.
pub(crate) fn ios_band(raw: f32, max: f32, view: f32, back: bool) -> f32 {
    let (end, view) = (raw.clamp(0., max), view.max(1.));
    let x = raw - end;
    end + if back { x.signum() * view / 0.55 * (1. / (1. - (x.abs() / view).min(0.99)) - 1.) } else { ios_give(x, view) }
}

/// Moves a list nobody touches: it glides, runs past an end with the speed it has left and springs back. False once at rest.
pub(crate) fn ios_settle(off: &mut f32, v: &mut f32, max: f32, dt: f32) -> bool {
    /// How fast the spring at the ends is, critically damped, per second.
    const SPRING: f32 = 11.;
    let end = off.clamp(0., max);
    let past = *off - end;
    if past == 0. {
        if *v == 0. {
            return false;
        }
        *off += ios_glide(v, dt);
        return true;
    }
    let (push, left) = (*v + SPRING * past, (-SPRING * dt).exp());
    let now = (past + push * dt) * left;
    *v = (*v - SPRING * push * dt) * left;
    if now * past <= 0. || (now.abs() < 0.3 && v.abs() < 10.) {
        (*off, *v) = (end, 0.);
        return false;
    }
    *off = end + now;
    true
}

/// Share of the distance covered at share `a` of the time: OverScroller's Bezier (inflexion 0.35, tensions 0.5 and 1), solved for `a`.
fn spline(a: f32) -> f32 {
    if a >= 1. {
        return 1.;
    }
    let curve = |x: f32, p1: f32, p2: f32| 3. * x * (1. - x) * ((1. - x) * p1 + x * p2) + x * x * x;
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let x = (lo + hi) / 2.;
        if curve(x, 0.175, 0.35) > a {
            hi = x;
        } else {
            lo = x;
        }
    }
    curve(lo, 0.5, 1.)
}

/// While on, what is drawn is only there to be seen (a page sliding away, or both pages under a finger): its scrollers,
/// strips and rows ignore the touch, and so do its widgets once its `Ui` is passed to [`mute`]. Returns what it was.
pub fn set_inert(ctx: &Context, on: bool) -> bool {
    ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(key().with("inert")), on))
}

pub fn inert(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(key().with("inert"))).unwrap_or(false)
}

/// Takes an inert page's touches away without dimming it.
pub fn mute(ui: &mut Ui) {
    if inert(ui.ctx()) {
        ui.visuals_mut().disabled_alpha = 1.;
        ui.disable();
    }
}

/// A sheet was up last frame.
pub fn modal(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Frames>(key())).is_some_and(|f| f.prev.blocks.iter().any(|b| b.1))
}

/// Touches that begin inside `r` never reach the page behind it. `modal`: nothing but modal consumers (sheets) gets them.
pub fn block(ctx: &Context, r: Rect, modal: bool) {
    // The list is only emptied by `begin_frame`, which the desktop layout never runs.
    if !super::is_phone() {
        return;
    }
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.blocks.push((r, modal));
        d.insert_temp(key(), f);
    });
}

/// True while an active touch pan has crossed touch slop and locked onto a scroll/drag axis.
pub fn is_dragging(ctx: &Context) -> bool {
    let p = pan(ctx);
    p.axis != 0 && (p.down || p.up)
}

type Vetoes = Vec<(u64, eframe::egui::LayerId, Rect)>;

/// [`touch_hold_tap`] reads raw input, so a cover drawn over a control has to say so; lasts into the next pass.
pub fn veto(ui: &Ui, r: Rect) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx().data_mut(|d| {
        let v = d.get_temp_mut_or_default::<Vetoes>(key().with("veto"));
        v.retain(|x| x.0 + 1 >= pass);
        v.push((pass, ui.layer_id(), r));
    });
}

/// Touch hold & tap state for controls without a long-press action: stays held even past `max_click_duration`
/// until the finger moves off `rect` or starts scrolling (`p.axis != 0`).
pub fn touch_hold_tap(ui: &Ui, rect: Rect) -> (bool, bool) {
    let ctx = ui.ctx();
    if inert(ctx) || !ui.is_enabled() {
        return (false, false);
    }
    let p = pan(ctx);
    if p.axis != 0 || p.up {
        return (false, false);
    }
    if ui.layer_id().order == eframe::egui::Order::Background && (p.hit_block || p.hit_modal) {
        return (false, false);
    }
    let (released, pos) = ctx.input(|i| (i.pointer.primary_released(), i.pointer.latest_pos()));
    let origin = if released { p.tap_origin.or(p.origin) } else { p.origin };
    let Some(o) = origin else { return (false, false) };
    if !rect.contains(o) || !ui.clip_rect().contains(o) || ctx.layer_id_at(o) != Some(ui.layer_id()) {
        return (false, false);
    }
    let pass = ctx.cumulative_pass_nr();
    if ctx.data(|d| d.get_temp::<Vetoes>(key().with("veto"))).is_some_and(|v| v.iter().any(|x| x.0 + 1 >= pass && x.1 == ui.layer_id() && x.2.contains(o))) {
        return (false, false);
    }
    let cur_pos = if released { pos.or(p.last_pos) } else { pos };
    let in_hit = cur_pos.is_some_and(|pt| rect.expand(8.).contains(pt));
    (p.down && !released && in_hit, released && in_hit)
}

/// Whether a back swipe is possible this frame (read by the next frame's axis decision).
pub fn allow_back(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(key().with("back-ok"), on));
}

/// A rightward drag starting inside `r` is its own, not a back swipe.
pub fn keep(ctx: &Context, r: Rect) {
    if !super::is_phone() || inert(ctx) {
        return;
    }
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.keeps.push(r);
        d.insert_temp(key(), f);
    });
}

/// A list inside a list: the vertical drags that start in `r` are its own, sideways ones are still a back swipe. Call after
/// the outer list's [`pre`], every frame.
pub(crate) fn claim(ctx: &Context, r: Rect, id: Id) {
    if !super::is_phone() || inert(ctx) || !pan(ctx).origin.is_some_and(|o| r.contains(o)) {
        return;
    }
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.claim = Some(id);
        d.insert_temp(key(), f);
    });
}

/// Touches starting inside `r` belong to a vertical drag handle, so page scrolling, flings and back swipes ignore them.
pub fn keep_vertical(ctx: &Context, r: Rect) {
    if (!cfg!(test) && !super::is_phone()) || inert(ctx) || !r.is_positive() {
        return;
    }
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.handles.push(r);
        d.insert_temp(key(), f);
    });
}

/// What a back swipe does this frame.
#[derive(Clone, Copy)]
pub enum Back {
    /// The page follows the finger: this share of the width gone to the right.
    Held(f32),
    /// Released far or fast enough: go back.
    Commit,
}

/// Call right after [`begin_frame`]. `can`: there is something to go back to, and the layer at the press origin belongs to it.
/// A drag becomes a back swipe only if it is clearly rightward, so a slanted scroll never turns into one.
pub fn back_swipe(ctx: &Context, screen: Rect, can: impl FnOnce(Pos2) -> bool) -> Option<Back> {
    let mut p = pan(ctx);
    let o = p.origin?;
    if p.axis != 1 {
        return None;
    }
    if p.back.is_none() {
        let tot = p.last - o + p.d;
        let band = o.x < screen.min.x + BACK_BAND;
        let kept = p.strip.is_some() || ctx.data(|d| d.get_temp::<Frames>(key())).is_some_and(|f| f.prev.keeps.iter().any(|r| r.contains(o)));
        let yes = tot.x > 0. && tot.x > 1.5 * tot.y.abs() && !p.hit_block && !p.hit_modal && !p.hit_handle && (band || !kept) && can(o);
        p.back = Some(yes);
        if yes {
            p.strip = None;
        }
    }
    let mut out = None;
    if p.back == Some(true) {
        let w = screen.width();
        let dx = (p.last.x - o.x - SLOP).max(0.);
        let far = dx > w * 0.35;
        if p.up {
            // A flick back to the left cancels however far the page went.
            if (far && p.v.x > -125.) || (p.v.x > 400. && dx > 25.) {
                out = Some(Back::Commit);
            }
        } else {
            if far != p.armed {
                p.armed = far;
                if far {
                    super::gesture::haptic(super::gesture::Haptic::Tick);
                }
            }
            out = Some(Back::Held((dx / w).min(1.)));
        }
    }
    ctx.data_mut(|d| d.insert_temp(key().with("pan"), p));
    out
}

/// [`back_swipe`] for a page inside the sheet at `rect`, which the one for the screen leaves alone. `None` is also a swipe let
/// go too early.
pub fn sheet_back(ctx: &Context, rect: Rect) -> Option<Back> {
    let mut p = pan(ctx);
    let o = p.origin?;
    if p.axis != 1 || !rect.contains(o) || p.strip.is_some() {
        return None;
    }
    let dx = p.last.x - o.x - SLOP;
    let far = dx > rect.width() * 0.35;
    if p.up {
        return ((far && p.v.x > -125.) || (p.v.x > 400. && dx > 25.)).then_some(Back::Commit);
    }
    if far != p.armed {
        p.armed = far;
        if far {
            super::gesture::haptic(super::gesture::Haptic::Tick);
        }
        ctx.data_mut(|d| d.insert_temp(key().with("pan"), p));
    }
    (dx > 0.).then(|| Back::Held((dx / rect.width()).min(1.)))
}

/// True when the press that just began landed on a [`keep_vertical`] handle.
pub fn on_handle(ctx: &Context) -> bool {
    pan(ctx).hit_handle
}

/// True when a layer above the page (settings, a sheet, a dialog) is under `o`. The raw-pointer gestures read presses straight from
/// the input, so they ask this before starting a drag on whatever the page drew beneath.
pub fn covered(ctx: &Context, o: Pos2) -> bool {
    ctx.layer_id_at(o).is_some_and(|l| l.order != eframe::egui::Order::Background)
}

/// True when the press that just began landed on the dock, the mini pill, the open player or a sheet, which own their touches.
pub fn blocked(ctx: &Context) -> bool {
    let p = pan(ctx);
    p.hit_block || p.hit_modal
}

fn pan(ctx: &Context) -> Pan {
    ctx.data(|d| d.get_temp(key().with("pan"))).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// The axis the current touch was locked to after the slop; `None` until it has moved that far. Every gesture and every scroller on the
/// phone decides from this one answer (never from its own thresholds or egui's `drag_delta`), so a drag belongs to one axis everywhere.
pub fn axis(ctx: &Context) -> Option<Axis> {
    match pan(ctx).axis {
        1 => Some(Axis::Horizontal),
        2 => Some(Axis::Vertical),
        _ => None,
    }
}

/// Whether a horizontal slider still has its finger. A touch that locked vertical is a scroll: the slider lets go for the rest of it.
pub fn slider_held(r: &eframe::egui::Response) -> bool {
    (r.dragged() || r.is_pointer_button_down_on()) && axis(&r.ctx) != Some(Axis::Vertical)
}

/// The finger's vertical movement this frame, but only once the touch is locked vertical: widgets that scroll from a drag read this
/// instead of `drag_delta().y`, which also moves on a sideways swipe.
pub fn dy(ctx: &Context) -> f32 {
    let p = pan(ctx);
    if p.axis == 2 {
        p.d.y
    } else {
        0.
    }
}

/// What a horizontal strip gets this frame.
#[derive(Clone, Copy, Default)]
pub struct StripPan {
    /// A finger is down on the strip (stops a fling).
    pub touched: bool,
    /// The strip owns the current drag: move it by `dx`.
    pub dragging: bool,
    pub dx: f32,
    /// The drag ended this frame, with this velocity (points/s).
    pub up: bool,
    pub vx: f32,
}

/// Registers a horizontal strip for this frame and reports what its finger did.
pub fn strip(ctx: &Context, id: Id, rect: Rect) -> StripPan {
    strip_inner(ctx, id, rect, false)
}

/// Like [`strip`], for a strip inside a modal overlay.
pub fn strip_modal(ctx: &Context, id: Id, rect: Rect) -> StripPan {
    strip_inner(ctx, id, rect, true)
}

fn strip_inner(ctx: &Context, id: Id, rect: Rect, modal: bool) -> StripPan {
    if inert(ctx) {
        return StripPan::default();
    }
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.strips.push((id, rect));
        d.insert_temp(key(), f);
    });
    let p = pan(ctx);
    let on = p.origin.is_some_and(|o| rect.contains(o)) && (modal || (!p.hit_modal && !p.hit_block));
    let mine = p.strip == Some(id) && on;
    StripPan { touched: on && p.down, dragging: mine && p.down && !p.up, dx: if mine { p.d.x } else { 0. }, up: mine && p.up, vx: p.v.x }
}

/// Vertical touch panning over `rect` (a sheet's handle, say): the drag's vertical delta while it is down, and the velocity when it ends.
pub fn vertical_in(ctx: &Context, rect: Rect, modal: bool) -> Option<(f32, Option<f32>)> {
    let p = pan(ctx);
    let o = p.origin?;
    if !rect.contains(o) || p.axis != 2 || (!modal && (p.hit_block || p.hit_modal)) {
        return None;
    }
    Some((p.d.y, p.up.then_some(p.v.y)))
}

/// Vertical scroll telemetry of the active page for this frame.
#[derive(Clone, Copy, Default)]
pub struct PageScroll {
    pub delta: f32,
    pub offset: f32,
    pub active: bool,
}

/// The active page's vertical scroll telemetry for this frame.
pub fn page_scroll(ctx: &Context) -> PageScroll {
    ctx.data(|d| d.get_temp(key().with("page-scroll"))).unwrap_or_default()
}

#[derive(Clone, Copy, Default)]
struct Fling {
    /// Past an end while an iOS list gives under a finger.
    off: f32,
    /// How far the finger has pulled an Android list past an end, in view heights: positive at the top. And how fast that changes.
    stretch: f32,
    stretch_v: f32,
    /// The furthest the area scrolled last frame.
    max: f32,
    fling: Spline,
    rect: Option<Rect>,
    shown: f32,
    init: bool,
}

/// Forgets where the area `id` was scrolled to.
pub fn reset(ctx: &Context, id: impl std::hash::Hash + std::fmt::Debug) {
    ctx.data_mut(|d| d.remove::<Fling>(key().with(("fling", id))));
}

/// Carried from [`pre`] to [`post`].
pub struct Pending {
    sid: Id,
    st: Fling,
    /// The area's layer and the first shape it will paint.
    from: (LayerId, usize),
    modal: bool,
}

/// Android's fling ends where the list does. One released from the give past the bottom keeps that give, to spring back.
/// One frame of an Android list: the finger's `dy`, the fling and the spring at the ends. True while something still moves.
#[allow(clippy::too_many_arguments)]
pub(crate) fn android_step(off: &mut f32, stretch: &mut f32, stretch_v: &mut f32, fling: &mut Spline, dy: f32, held: bool, freeze: bool, max: f32, view: f32, dt: f32) -> bool {
    let mut moving = false;
    if held {
        *stretch_v = 0.;
    }
    if dy != 0. && !freeze && max > 0.5 {
        // What is already pulled goes back before the list moves again.
        let mut d = dy;
        if *stretch * d < 0. {
            let to = *stretch + d / view;
            (*stretch, d) = if to * *stretch > 0. { (to, 0.) } else { (0., to * view) };
        }
        let to = *off - d;
        *off = to.clamp(0., max);
        *stretch = (*stretch + (*off - to) / view).clamp(-1., 1.);
    }
    if !freeze && fling.v != 0. {
        let (from, v) = (*off, fling.v);
        *off += fling.step(dt);
        stop_at_ends(off, fling, from, max);
        if fling.v == 0. && max > 0.5 && (*off <= 0. || *off >= max) {
            *stretch_v = -v / view; // the speed it hit the end with goes into the pull
        }
        moving = true;
    }
    if !held && (*stretch != 0. || *stretch_v != 0.) {
        unstretch(stretch, stretch_v, dt);
        moving = true;
    }
    moving
}

/// `EdgeEffect`'s spring back (AOSP): 24.657 rad/s, damped 0.98.
fn unstretch(x: &mut f32, v: &mut f32, dt: f32) {
    const W: f32 = 24.657;
    let step = dt / 4.;
    for _ in 0..4 {
        *v += (-W * W * *x - 2. * 0.98 * W * *v) * step;
        *x += *v * step;
    }
    if x.abs() < 0.0005 && v.abs() < 0.01 {
        (*x, *v) = (0., 0.);
    }
}

fn stop_at_ends(off: &mut f32, fling: &mut Spline, from: f32, max: f32) {
    let to = off.clamp(from.min(0.), from.max(max.max(0.)));
    if to != *off {
        (*off, *fling) = (to, Spline::default());
    }
}

/// Vertical page scrolling that follows the finger and flings: configure the area with `pre`, show it, then call `post` with its output.
/// `modal`: a sheet's body, which gets touches even under a modal block. `freeze`: the drag is used elsewhere (a sheet being pulled down).
pub fn pre(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug, area: ScrollArea, modal: bool, freeze: bool) -> (ScrollArea, Pending) {
    let ctx = ui.ctx();
    let sid = key().with(("fling", id));
    let mut st: Fling = ctx.data(|d| d.get_temp(sid)).unwrap_or_default();
    let p = pan(ctx);
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let open = modal || (!p.hit_block && !p.hit_modal);
    let inside = p.origin.is_some_and(|o| st.rect.is_some_and(|r| r.contains(o))) && open && !inert(ctx);
    let mut dy = 0.;
    if inside {
        ctx.data_mut(|d| {
            let mut f: Frames = d.get_temp(key()).unwrap_or_default();
            f.cur.claim = Some(sid);
            d.insert_temp(key(), f);
        });
    }
    let freeze = freeze || (p.hit_handle && (p.origin.is_some() || p.up));
    let owner = ctx.data(|d| d.get_temp::<Frames>(key())).and_then(|f| f.prev.claim).or(Some(sid));
    if p.axis == 2 && inside && owner == Some(sid) {
        if p.up {
            if !freeze {
                st.fling = Spline::new(-p.v.y);
                if IOS && (st.off < 0. || st.off > st.max) {
                    st.fling.v *= 0.3; // the list moved less than the finger there
                }
            }
        } else if p.down {
            dy = p.d.y;
            st.fling = Spline::default();
        }
    } else if p.origin.is_some() && p.axis == 0 && inside {
        st.fling = Spline::default(); // a touch stops a fling
    }
    if IOS {
        let (max, view) = (st.max.max(0.), st.rect.map_or(1., |r| r.height()));
        let held = p.down && !p.up && inside && owner == Some(sid);
        if held {
            st.fling = Spline::default();
            if dy != 0. && !freeze && max > 0. {
                st.off = ios_band(ios_band(st.off, max, view, true) - dy, max, view, false);
            }
        } else if max == 0. {
            st.fling = Spline::default(); // nothing to scroll
        } else if (!freeze || st.off < 0.) && ios_settle(&mut st.off, &mut st.fling.v, max, dt) {
            ctx.request_repaint();
        }
    } else {
        // Android's: the list stops at its ends and what is pulled past them is kept apart, to spring back as `EdgeEffect` does.
        // One too short to scroll does neither.
        let (max, view) = (st.max.max(0.), st.rect.map_or(1., |r| r.height()).max(1.));
        let held = p.down && !p.up && inside && owner == Some(sid);
        if android_step(&mut st.off, &mut st.stretch, &mut st.stretch_v, &mut st.fling, dy, held, freeze, max, view, dt) {
            ctx.request_repaint();
        }
    }
    let area = area.scroll_source(ScrollSource { drag: DragScroll::Never, ..Default::default() }).vertical_scroll_offset(st.off.max(0.));
    let area = super::home::dev_scroll(area);
    (area, Pending { sid, st, from: (ui.layer_id(), super::morph::next(ui)), modal })
}

pub fn post<R>(ctx: &Context, mut pend: Pending, out: &ScrollAreaOutput<R>) {
    let shown = out.state.clamped_offset().y;
    let max = (out.content_size.y - out.inner_rect.height()).max(0.);
    if !pend.modal && !inert(ctx) && pend.st.init && (max - pend.st.max).abs() < 2. && max > 40. {
        let delta = shown - pend.st.shown;
        let existing = page_scroll(ctx);
        if !existing.active || delta.abs() > existing.delta.abs() {
            ctx.data_mut(|d| d.insert_temp(key().with("page-scroll"), PageScroll { delta, offset: shown, active: true }));
        }
    }
    // Content that just changed height is not being pulled past its end.
    let mut over = if max > 0. && (max - pend.st.max).abs() < 1. { pend.st.off - pend.st.off.clamp(0., max) } else { 0. };
    if pend.st.stretch != 0. {
        // An Android list's offset stays at its end; the pull past it is shown the way an iOS list gives.
        let view = out.inner_rect.height().max(1.);
        over = -ios_give(pend.st.stretch * view, view);
    }
    if over != 0. {
        let (layer, start) = pend.from;
        let lift = TSTransform::from_translation(vec2(0., -over));
        let end = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end = list.next_idx().0;
            for i in start..end {
                list.mutate_shape(ShapeIdx(i), |s| {
                    s.shape.transform(lift);
                    s.clip_rect = s.clip_rect.translate(lift.translation).intersect(out.inner_rect);
                });
            }
            end
        });
        crate::glass::transform_want(ctx, layer, start..end, lift);
    } else {
        if (shown - pend.st.off).abs() > 0.5 {
            pend.st.fling = Spline::default(); // an end of the list: the fling stops there
        }
        pend.st.off = shown;
    }
    pend.st.shown = shown;
    pend.st.init = true;
    pend.st.max = max;
    pend.st.rect = Some(out.inner_rect);
    ctx.data_mut(|d| d.insert_temp(pend.sid, pend.st));
}

#[derive(Clone, Copy, Default)]
struct PullState {
    raw: f32,
    disp: f32,
    armed: bool,
    active: bool,
}

/// Pull-to-refresh state for a vertical scroll area.
pub struct PullRefresh {
    /// Visual pull distance in points (0 when hidden).
    pub disp: f32,
    /// True once pulled past the trigger threshold.
    pub armed: bool,
    /// True while a user-initiated refresh is in flight.
    pub refreshing: bool,
    /// True on the release frame when a refresh should start.
    pub triggered: bool,
    /// Pass as `freeze` to [`pre`] so the list does not scroll or fling while pulling down.
    pub grabbing: bool,
}

pub fn pull_refresh(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug, refreshing: bool) -> PullRefresh {
    const TRIGGER: f32 = 52.;
    const HOLD: f32 = 48.;
    const MAX_DISP: f32 = 112.;

    let ctx = ui.ctx();
    let sid = key().with(("fling", id));
    let pid = sid.with("ptr");
    let st: Fling = ctx.data(|d| d.get_temp(sid)).unwrap_or_default();
    let mut pull: PullState = ctx.data(|d| d.get_temp(pid)).unwrap_or_default();
    let p = pan(ctx);
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let open = !p.hit_block && !p.hit_modal && !p.hit_handle;
    let inside = p.origin.is_some_and(|o| st.rect.is_some_and(|r| r.contains(o))) && open && !inert(ctx);
    let owner = ctx.data(|d| d.get_temp::<Frames>(key())).and_then(|f| f.prev.claim).or(Some(sid));

    let mut triggered = false;
    let mut was_pulling = false;
    let on_this = p.axis == 2 && inside && owner == Some(sid);

    if on_this && p.down && !p.up {
        if pull.raw > 0. || (st.off <= 2.0 && p.d.y > 0.) {
            pull.raw = (pull.raw + p.d.y).max(0.);
            pull.disp = MAX_DISP * (1. - (-pull.raw / 115.).exp());
            let now_armed = pull.disp >= TRIGGER;
            if now_armed && !pull.armed {
                super::gesture::haptic(super::gesture::Haptic::Tick);
            }
            pull.armed = now_armed;
        }
    } else {
        if on_this && p.up && pull.armed && !refreshing {
            super::gesture::haptic(super::gesture::Haptic::Confirm);
            triggered = true;
            pull.active = true;
        }
        if !refreshing && !triggered {
            pull.active = false;
        }
        was_pulling = pull.raw > 0.;
        pull.raw = 0.;
        pull.armed = false;
        let target = if (refreshing || triggered) && pull.active { HOLD } else { 0. };
        if (pull.disp - target).abs() > 0.5 {
            pull.disp += (target - pull.disp) * (1. - (-16. * dt).exp());
            ctx.request_repaint();
        } else {
            pull.disp = target;
        }
    }

    ctx.data_mut(|d| d.insert_temp(pid, pull));
    PullRefresh {
        disp: pull.disp,
        armed: pull.armed,
        refreshing: (refreshing || triggered) && pull.active,
        triggered,
        grabbing: pull.raw > 0. || was_pulling || triggered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn an_android_stretch_springs_back_without_bouncing_through() {
        let (mut x, mut v) = (0.4, 0.);
        for _ in 0..120 {
            unstretch(&mut x, &mut v, 1. / 120.);
            assert!(x > -0.01);
        }
        assert_eq!((x, v), (0., 0.));
    }

    #[test]
    fn a_fling_travels_as_far_as_androids() {
        let mut s = Spline::new(3000.);
        let mut far = 0.;
        let mut t = 0.;
        while s.v != 0. {
            far += s.step(1. / 120.);
            t += 1. / 120.;
        }
        assert!((far - 1309.).abs() < 5. && (t - 1.246f32).abs() < 0.02, "{far} in {t}");
    }

    #[test]
    fn an_android_fling_stops_at_either_end() {
        for (from, v, end) in [(100., -5000., 0.), (900., 5000., 1000.), (1040., 500., 1040.)] {
            let (mut off, mut s) = (from, Spline::new(v));
            while s.v != 0. {
                let from = off;
                off += s.step(1. / 120.);
                stop_at_ends(&mut off, &mut s, from, 1000.);
            }
            assert_eq!(off, end);
        }
    }

    #[test]
    fn an_ios_list_glides_bounces_and_comes_to_rest_at_its_end() {
        // Far from the end it goes v / 2.002, as `UIScrollView` does.
        let run = |mut off: f32, mut v: f32, max: f32| {
            let mut furthest = off;
            for _ in 0..2000 {
                if !ios_settle(&mut off, &mut v, max, 1. / 120.) && v == 0. {
                    break;
                }
                furthest = furthest.max(off);
            }
            (off, furthest)
        };
        assert!((run(0., 2002., 1e6).0 - 1000.).abs() < 10.);
        let (off, furthest) = run(900., 3000., 1000.);
        assert!(off == 1000. && furthest > 1040. && furthest < 1140., "{off} {furthest}");
        for raw in [-200., 300., 1500.] {
            assert!((ios_band(ios_band(raw, 1000., 700., false), 1000., 700., true) - raw).abs() < 0.1);
        }
    }

    #[test]
    fn a_steady_drag_has_its_own_speed() {
        let s: [(f64, Pos2); 6] = std::array::from_fn(|i| (i as f64 * 0.01, pos2(0., i as f32 * 8.)));
        assert!((release_velocity(&s, 0.05).y - 800.).abs() < 1.);
        assert_eq!(release_velocity(&s, 0.2), Vec2::ZERO);
    }

    #[test]
    fn pull_to_refresh_arms_and_triggers_on_release() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let mut time = 0.;
        let mut step = |events: Vec<Event>, refreshing: bool| {
            time += 1. / 60.;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 800.))),
                events,
                ..Default::default()
            };
            let mut pr_out = None;
            ctx.run_ui(input, |ui| {
                begin_frame(ui.ctx());
                let pr = pull_refresh(ui, "test-ptr", refreshing);
                let (area, pend) = pre(ui, "test-ptr", ScrollArea::vertical().auto_shrink(false), false, pr.grabbing);
                let out = area.show(ui, |ui| {
                    ui.allocate_space(vec2(400., 1600.));
                });
                post(ui.ctx(), pend, &out);
                pr_out = Some(pr);
            })
            .textures_delta
            .clear();
            pr_out.unwrap()
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

        // Frame 0: lay out ScrollArea so st.rect is populated.
        let pr = step(vec![], false);
        assert_eq!(pr.disp, 0.);

        // Frame 1: pointer press at (200, 200).
        step(vec![Event::PointerMoved(pos2(200., 200.)), button(pos2(200., 200.), true)], false);

        // Frames 2..10: pointer drag down to (200, 295) in ~10dp steps.
        let mut pr = step(vec![Event::PointerMoved(pos2(200., 210.))], false);
        assert!(pr.disp > 0., "expected disp > 0 after clearing slop, got {}", pr.disp);
        for y in [220., 230., 240., 250., 260., 270., 280., 295.] {
            pr = step(vec![Event::PointerMoved(pos2(200., y))], false);
            assert!(pr.disp > 0.);
        }
        assert!(pr.armed, "expected pull-to-refresh to arm, disp={}", pr.disp);

        // Frame 11: pointer release triggers refresh.
        let pr = step(vec![button(pos2(200., 295.), false)], false);
        assert!(pr.triggered);
        assert!(pr.refreshing);

        // Frame 12+: refreshing = false settles disp back toward 0.
        let mut settled = pr;
        for _ in 0..60 {
            settled = step(vec![], false);
        }
        assert!(settled.disp < 0.5, "expected disp to settle toward 0, got {}", settled.disp);
    }

    #[test]
    fn sideways_drag_without_horizontal_consumer_still_scrolls_vertically() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let mut time = 0.;
        let mut step = |events: Vec<Event>| {
            time += 1. / 60.;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 800.))),
                events,
                ..Default::default()
            };
            let mut res = (None, false);
            ctx.run_ui(input, |ui| {
                begin_frame(ui.ctx());
                res = (axis(ui.ctx()), is_dragging(ui.ctx()));
            })
            .textures_delta
            .clear();
            res
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

        step(vec![Event::PointerMoved(pos2(200., 300.)), button(pos2(200., 300.), true)]);
        // Sideways movement past SLOP without a strip/keep/block/left-edge must NOT lock axis=Horizontal.
        let (ax, drag) = step(vec![Event::PointerMoved(pos2(215., 304.))]);
        assert_eq!(ax, None);
        assert!(!drag);
        // Continuing vertically past SLOP locks axis=Vertical and reports dragging.
        let (ax, drag) = step(vec![Event::PointerMoved(pos2(215., 312.))]);
        assert_eq!(ax, Some(Axis::Vertical));
        assert!(drag);
    }

    #[test]
    fn touch_hold_tap_survives_past_max_click_duration() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        ctx.options_mut(|o| o.input_options.max_click_duration = 0.4);
        let rect = Rect::from_min_size(pos2(40., 100.), vec2(200., 60.));
        let mut time = 0.;
        let mut step = |dt: f64, events: Vec<Event>| {
            time += dt;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 800.))),
                events,
                ..Default::default()
            };
            let mut out = (false, false);
            ctx.run_ui(input, |ui| {
                begin_frame(ui.ctx());
                out = touch_hold_tap(ui, rect);
            })
            .textures_delta
            .clear();
            out
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

        assert_eq!(step(0.016, vec![Event::PointerMoved(pos2(100., 130.)), button(pos2(100., 130.), true)]), (true, false));
        // Hold for 0.8s (> max_click_duration 0.4s) with tiny jitter < SLOP.
        assert_eq!(step(0.8, vec![Event::PointerMoved(pos2(103., 132.))]), (true, false));
        // Release after 0.8s still registers tap!
        assert_eq!(step(0.016, vec![button(pos2(103., 132.), false)]), (false, true));
    }

    #[test]
    fn a_vertical_swipe_starting_on_a_control_leaves_it_alone() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let t = crate::theme::Theme::idle(true);
        let seg = Rect::from_min_size(pos2(20., 200.), vec2(300., 48.));
        let (mut sel, mut on, mut time) = (0usize, false, 0.);
        let mut step = |events: Vec<Event>| {
            time += 1. / 60.;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 800.))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                begin_frame(ui.ctx());
                crate::liquid::segmented(ui, &t, "seg", seg, &["a", "b", "c"], &mut sel);
                crate::liquid::switch(ui, &t, "sw", Rect::from_min_size(pos2(20., 300.), vec2(340., 48.)), 340., 324., &mut on);
            })
            .textures_delta
            .clear();
            (sel, on)
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        step(vec![]);
        for from in [pos2(270., 224.), pos2(310., 324.), pos2(100., 324.)] {
            step(vec![Event::PointerMoved(from), button(from, true)]);
            for i in 1..=6 {
                step(vec![Event::PointerMoved(from - vec2(i as f32, i as f32 * 15.))]);
            }
            step(vec![button(from - vec2(6., 90.), false)]);
            assert_eq!(step(vec![]), (0, false), "swipe from {from:?}");
        }
        // A thumb's arc: more sideways than not as it clears the slop, then plainly a scroll.
        let from = pos2(295., 324.);
        step(vec![Event::PointerMoved(from), button(from, true)]);
        for d in [vec2(10., -9.), vec2(16., -30.), vec2(20., -70.)] {
            step(vec![Event::PointerMoved(from + d)]);
        }
        step(vec![button(from + vec2(20., -70.), false)]);
        assert_eq!(step(vec![]), (0, false), "diagonal swipe");
        // A flick quick enough that its movement and lift land in one frame (with the `PointerGone` Android adds).
        for from in [pos2(270., 224.), pos2(310., 324.), pos2(100., 324.)] {
            step(vec![Event::PointerMoved(from), button(from, true)]);
            let to = from - vec2(0., 30.);
            step(vec![Event::PointerMoved(to), button(to, false), Event::PointerGone]);
            assert_eq!(step(vec![]), (0, false), "flick from {from:?}");
        }
        // The thumb slides it on and back off.
        for (from, dx, want) in [(pos2(299., 324.), 30., true), (pos2(321., 324.), -30., false)] {
            step(vec![Event::PointerMoved(from), button(from, true)]);
            for i in 1..=3 {
                step(vec![Event::PointerMoved(from + vec2(dx * i as f32 / 3., 0.))]);
            }
            step(vec![button(from + vec2(dx, 0.), false)]);
            assert_eq!(step(vec![]), (0, want), "thumb slide from {from:?}");
        }
        // Taps still work.
        for at in [pos2(270., 224.), pos2(310., 324.)] {
            step(vec![Event::PointerMoved(at), button(at, true)]);
            step(vec![button(at, false)]);
        }
        assert_eq!(step(vec![]), (2, true));
    }

    #[test]
    fn keep_vertical_freezes_scroll_for_handle_drags_only() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let handle = Rect::from_min_size(pos2(16., 100.), vec2(48., 60.));
        let mut time = 0.;
        let mut step = |events: Vec<Event>| {
            time += 1. / 60.;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 800.))),
                events,
                ..Default::default()
            };
            let mut off = 0.;
            ctx.run_ui(input, |ui| {
                begin_frame(ui.ctx());
                let area = ScrollArea::vertical().id_salt("handle-test").auto_shrink(false);
                let (area, pend) = pre(ui, "handle-test", area, false, false);
                let po = area.show(ui, |ui| {
                    ui.allocate_space(vec2(400., 2000.));
                    keep_vertical(ui.ctx(), handle);
                });
                post(ui.ctx(), pend, &po);
                off = po.state.clamped_offset().y;
            })
            .textures_delta
            .clear();
            off
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

        // Prime layout & handle registration.
        assert_eq!(step(vec![]), 0.);

        // Dragging inside the handle must not scroll the page.
        step(vec![Event::PointerMoved(pos2(36., 130.)), button(pos2(36., 130.), true)]);
        for y in [120., 100., 80., 60.] {
            assert_eq!(step(vec![Event::PointerMoved(pos2(36., y))]), 0.);
        }
        assert_eq!(step(vec![button(pos2(36., 60.), false)]), 0.);
        // No fling after releasing a handle drag.
        for _ in 0..5 {
            assert_eq!(step(vec![]), 0.);
        }

        // Dragging outside the handle still scrolls the page normally.
        step(vec![Event::PointerMoved(pos2(200., 300.)), button(pos2(200., 300.), true)]);
        let mut scrolled = 0.;
        for y in [280., 250., 210.] {
            scrolled = step(vec![Event::PointerMoved(pos2(200., y))]);
        }
        assert!(scrolled > 20., "expected page to scroll when dragging outside handle, got {scrolled}");
    }
}
