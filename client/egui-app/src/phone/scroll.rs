//! Phone UI: touch panning. One gesture tracker for the whole screen decides the axis once (after the touch slop) and hands the
//! drag to exactly one consumer: the page under the finger (vertical, with a fling) or the horizontal strip it began on.
//! egui's own drag scrolling is switched off, so a vertical drag that starts on a strip scrolls the page, and pills, sheets
//! and the player never scroll what is behind them.

use eframe::egui::{scroll_area::{DragScroll, ScrollAreaOutput, ScrollSource}, vec2, Context, Id, Pos2, Rect, ScrollArea, Vec2};

/// Movement before a touch counts as a drag (Android's touch slop).
const SLOP: f32 = 8.;
/// Fling friction: velocity decays as e^(-K t), about what Android's scroller does.
const FRICTION: f32 = 2.4;
const MIN_FLING: f32 = 60.;
const MAX_FLING: f32 = 9000.;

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
    owner: Option<Id>,
    hit_block: bool,
    hit_modal: bool,
    /// Recent finger positions with their times, for the release velocity (like Android's VelocityTracker: the last 100 ms).
    samples: [(f64, Pos2); 8],
    n: usize,
}

#[derive(Clone, Default)]
struct Lists {
    /// (rect, modal): areas whose touches never reach the page behind (dock, mini pill, open player; a sheet is modal).
    blocks: Vec<(Rect, bool)>,
    strips: Vec<(Id, Rect)>,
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
    let mut f: Frames = ctx.data(|d| d.get_temp(key())).unwrap_or_default();
    f.prev = std::mem::take(&mut f.cur);
    let mut p: Pan = ctx.data(|d| d.get_temp(key().with("pan"))).unwrap_or_default();
    let (pressed, down, pos, origin, released, now) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.latest_pos(), i.pointer.press_origin(), i.pointer.any_released(), i.time));
    if p.up || (!down && !released) {
        p.origin = None;
    }
    (p.d, p.up, p.down) = (Vec2::ZERO, false, down);
    if pressed {
        p = Pan { origin, last: origin.unwrap_or_default(), ..Pan::default() };
        if let Some(o) = origin {
            p.hit_block = f.prev.blocks.iter().any(|(r, m)| !m && r.contains(o));
            p.hit_modal = f.prev.blocks.iter().any(|(r, m)| *m && r.contains(o));
        }
        p.down = true;
    }
    if let (true, Some(pos)) = (down, pos) {
        if p.n < p.samples.len() {
            p.samples[p.n] = (now, pos);
            p.n += 1;
        } else {
            p.samples.rotate_left(1);
            p.samples[p.n - 1] = (now, pos);
        }
    }
    if let (Some(o), Some(pos)) = (p.origin, pos) {
        if down {
            let tot = pos - o;
            if p.axis == 0 && tot.x.abs().max(tot.y.abs()) > SLOP {
                p.axis = if tot.x.abs() > tot.y.abs() { 1 } else { 2 };
                p.last = if p.axis == 1 { o + vec2(SLOP * tot.x.signum(), 0.) } else { o + vec2(0., SLOP * tot.y.signum()) };
                if p.axis == 1 {
                    p.strip = f.prev.strips.iter().rev().find(|(_, r)| r.contains(o)).map(|s| s.0);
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
            p.origin = None;
        }
    }
    ctx.data_mut(|d| {
        d.insert_temp(key(), f);
        d.insert_temp(key().with("pan"), p);
    });
    if p.origin.is_some() || p.up {
        ctx.request_repaint();
    }
}

/// Finger velocity at release from the last 100 ms of samples; zero when the finger rested before lifting.
fn release_velocity(s: &[(f64, Pos2)], now: f64) -> Vec2 {
    let Some(&(t1, p1)) = s.last() else { return Vec2::ZERO };
    if now - t1 > 0.06 {
        return Vec2::ZERO;
    }
    let (t0, p0) = s.iter().copied().find(|(t, _)| t1 - t <= 0.1).unwrap_or((t1, p1));
    if t1 - t0 < 0.01 {
        return Vec2::ZERO;
    }
    (p1 - p0) / (t1 - t0) as f32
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
    ctx.data_mut(|d| {
        let mut f: Frames = d.get_temp(key()).unwrap_or_default();
        f.cur.strips.push((id, rect));
        d.insert_temp(key(), f);
    });
    let p = pan(ctx);
    let on = p.origin.is_some_and(|o| rect.contains(o)) && !p.hit_modal && !p.hit_block;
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

#[derive(Clone, Copy, Default)]
struct Fling {
    off: f32,
    v: f32,
    rect: Option<Rect>,
}

/// Carried from [`pre`] to [`post`].
pub struct Pending {
    sid: Id,
    st: Fling,
    dy: f32,
    released: Option<f32>,
}

/// What a drag did to the area this frame.
pub struct Scrolled {
    /// The vertical drag delta while this area owns the drag (downwards positive), also while frozen.
    pub dy: f32,
    /// The area sits at its top.
    pub top: bool,
    /// The drag ended this frame, with this vertical velocity.
    pub released: Option<f32>,
}

/// Vertical page scrolling that follows the finger and flings: configure the area with `pre`, show it, then call `post` with its output.
/// `modal`: a sheet's body, which gets touches even under a modal block. `freeze`: the drag is used elsewhere (a sheet being pulled down).
pub fn pre(ctx: &Context, id: impl std::hash::Hash + std::fmt::Debug, area: ScrollArea, modal: bool, freeze: bool) -> (ScrollArea, Pending) {
    let sid = key().with(("fling", id));
    let mut st: Fling = ctx.data(|d| d.get_temp(sid)).unwrap_or_default();
    let p = pan(ctx);
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let open = modal || (!p.hit_block && !p.hit_modal);
    let inside = p.origin.is_some_and(|o| st.rect.is_some_and(|r| r.contains(o))) && open;
    let mut dy = 0.;
    let mut released = None;
    if inside {
        ctx.data_mut(|d| {
            let mut f: Frames = d.get_temp(key()).unwrap_or_default();
            f.cur.claim = Some(sid);
            d.insert_temp(key(), f);
        });
    }
    let owner = ctx.data(|d| d.get_temp::<Frames>(key())).and_then(|f| f.prev.claim);
    if p.axis == 2 && inside && owner == Some(sid) {
        if p.up {
            released = Some(p.v.y);
            if !freeze && p.v.y.abs() > MIN_FLING {
                st.v = -p.v.y.clamp(-MAX_FLING, MAX_FLING);
            }
        } else if p.down {
            dy = p.d.y;
            st.v = 0.;
        }
    } else if p.origin.is_some() && p.axis == 0 && inside {
        st.v = 0.; // a touch stops a fling
    }
    if !freeze {
        st.off -= dy;
        if st.v.abs() > 20. {
            st.off += st.v * dt;
            st.v *= (-FRICTION * dt).exp();
            ctx.request_repaint();
        } else {
            st.v = 0.;
        }
    }
    let area = area.scroll_source(ScrollSource { drag: DragScroll::Never, ..Default::default() }).vertical_scroll_offset(st.off.max(0.));
    (area, Pending { sid, st, dy, released })
}

pub fn post<R>(ctx: &Context, mut pend: Pending, out: &ScrollAreaOutput<R>) -> Scrolled {
    let shown = out.state.clamped_offset().y;
    if (shown - pend.st.off).abs() > 0.5 {
        pend.st.v = 0.; // an end of the list: the fling stops there
    }
    pend.st.off = shown;
    pend.st.rect = Some(out.inner_rect);
    ctx.data_mut(|d| d.insert_temp(pend.sid, pend.st));
    Scrolled { top: shown <= 0.5, dy: pend.dy, released: pend.released }
}
