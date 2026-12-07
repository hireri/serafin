//! Phone UI: touch gestures read from the raw pointer, so they never steal the drag from the scroll area they sit in
//! (egui would give a `Sense::drag` row every vertical scroll). Thresholds and resistance are the mockup's.

use super::{layout::EDGE, motion, scroll::Axis};
use crate::gfx::{font_w, icon, Weight};
use crate::theme::Theme;
use eframe::egui::{pos2, vec2, Align2, Color32, Context, Pos2, Rect, Ui};

/// Swipe distance that arms an action.
pub const SWIPE_TH: f32 = 84.;
/// Pull distances that commit opening / closing the player, and the finger-to-motion ratio while pulling.
pub const PULL_OPEN: f32 = 64.;
pub const PULL_CLOSE: f32 = 64.;
pub const PULL_RES: f32 = 0.42;

#[derive(Clone, Copy)]
pub enum Haptic {
    Tick,
    Confirm,
    Heavy,
}

/// Vibration tick; does nothing on desktop.
pub fn haptic(_kind: Haptic) {
    #[cfg(target_os = "android")]
    crate::android::haptic(match _kind {
        Haptic::Tick => 4,
        Haptic::Confirm => 16,
        Haptic::Heavy => 0,
    });
}

/// Visual offset of a rubber-banded horizontal drag of `dx` past which `limit` resistance kicks in; capped at 70.
pub fn rubber(dx: f32, limit: f32) -> f32 {
    let a = dx.abs();
    let v = if a < limit { a * 0.55 } else { limit * 0.55 + (a - limit) * 0.2 };
    dx.signum() * v.min(70.)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir {
    Left,
    Right,
}

#[derive(Clone, Copy, Default)]
struct Drag {
    down: bool,
    on: bool,
    armed: bool,
    done: bool,
    o: Pos2,
}

/// Where a press started inside `rect` (and the visible part of the ui, away from the system edge gesture); the drag state is kept under `id`.
fn start(ui: &Ui, rect: Rect, st: &mut Drag) {
    let ctx = ui.ctx();
    let o = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed()));
    if let Some(o) = o {
        let scr = super::layout::screen(ctx);
        *st = Drag { down: ui.is_enabled() && rect.contains(o) && !super::scroll::covered(ctx, o) && !super::scroll::blocked(ctx) && ui.clip_rect().contains(o) && o.x > scr.min.x + EDGE && o.x < scr.max.x - EDGE, o, ..Default::default() };
    }
}

fn pos(ctx: &Context) -> Option<Pos2> {
    ctx.input(|i| i.pointer.latest_pos().filter(|_| i.pointer.any_down()))
}

pub struct Swipe {
    /// Row offset in points (positive: dragged right). Springs back after release.
    pub dx: f32,
    /// Direction currently past the threshold.
    pub armed: Option<Dir>,
    /// Set on the frame the finger is released while armed.
    pub fired: Option<Dir>,
    pub dragging: bool,
}

/// Horizontal swipe on a list row occupying `rect`: paint the row at `rect.translate(vec2(sw.dx, 0.))` and the underlay with [`swipe_actions`].
/// `right` / `left` say which directions exist. Beyond [`SWIPE_TH`] the drag resists (x0.25), a tick fires when it arms, the action commits on release.
pub fn swipe_row(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, rect: Rect, left: bool, right: bool) -> Swipe {
    let ctx = ui.ctx();
    let id = ui.scope_id().with(("swipe", key));
    let mut st = ctx.data(|d| d.get_temp::<Drag>(id)).unwrap_or_default();
    start(ui, rect, &mut st);
    if right {
        super::scroll::keep(ctx, rect.intersect(ui.clip_rect()));
    }
    st.down &= !super::scroll::backing(ctx);
    let (mut shown, mut dir, mut fired) = (None, None, None);
    if st.down {
        match pos(ctx) {
            Some(p) => {
                let dx = p.x - st.o.x;
                if !st.on {
                    match super::scroll::axis(ctx) {
                        Some(Axis::Vertical) => st.down = false,
                        Some(Axis::Horizontal) => st.on = true,
                        None => {}
                    }
                }
                if st.on {
                    let dx = if (dx > 0. && !right) || (dx < 0. && !left) { 0. } else { dx };
                    let a = dx.abs();
                    shown = Some(dx.signum() * if a < SWIPE_TH { a } else { SWIPE_TH + (a - SWIPE_TH) * 0.25 });
                    dir = (a > 0.).then(|| if dx > 0. { Dir::Right } else { Dir::Left });
                    let arm = a >= SWIPE_TH;
                    if arm != st.armed {
                        st.armed = arm;
                        if arm {
                            haptic(Haptic::Tick);
                        }
                    }
                }
            }
            None => {
                // Released, or cancelled (pointer gone).
                if st.on && st.armed && ctx.input(|i| i.pointer.any_released()) {
                    let was = ctx.data(|d| d.get_temp::<f32>(id.with("dir"))).unwrap_or(0.);
                    fired = Some(if was > 0. { Dir::Right } else { Dir::Left });
                    haptic(Haptic::Confirm);
                }
                st = Drag::default();
            }
        }
    }
    if let Some(d) = dir {
        ctx.data_mut(|m| m.insert_temp(id.with("dir"), if d == Dir::Right { 1f32 } else { -1. }));
    }
    ctx.data_mut(|m| m.insert_temp(id, st));
    let dx = motion::drag(ctx, id.with("x"), shown, 0., motion::P);
    Swipe { dx, armed: if st.armed { dir } else { None }, fired, dragging: st.on }
}

/// Underlay of a swiped row: the accent "Play next" lane on the left, the "Add to queue" lane on the right. Call before painting the row.
pub fn swipe_actions(ui: &Ui, t: &Theme, rect: Rect, sw: &Swipe, labels: [&str; 2], icons: [&'static str; 2]) {
    if sw.dx.abs() < 1. {
        return;
    }
    let right = sw.dx > 0.;
    let (lane, bg, label, ic) = if right {
        (Rect::from_min_size(pos2(rect.min.x, rect.min.y + 4.), vec2(sw.dx, rect.height() - 4.)), t.axc, labels[0], icons[0])
    } else {
        (Rect::from_min_size(pos2(rect.max.x + sw.dx, rect.min.y + 4.), vec2(-sw.dx, rect.height() - 4.)), t.s3, labels[1], icons[1])
    };
    let lane = Rect::from_min_max(lane.min, pos2(lane.max.x, rect.max.y - 4.));
    let p = ui.painter().with_clip_rect(lane);
    let armed = if sw.armed.is_some() { 1.25 } else { 1. };
    let lift = |c: Color32| Color32::from_rgb((c.r() as f32 * armed).min(255.) as u8, (c.g() as f32 * armed).min(255.) as u8, (c.b() as f32 * armed).min(255.) as u8);
    p.rect_filled(lane, 14., lift(bg));
    let f = font_w(14., Weight::Semi);
    let (ix, anchor, tx) = if right { (lane.min.x + 20. + 11., Align2::LEFT_CENTER, lane.min.x + 20. + 30.) } else { (lane.max.x - 20. - 11., Align2::RIGHT_CENTER, lane.max.x - 20. - 30.) };
    let vis = (lane.width() / 60.).min(1.);
    icon(ui, ic, pos2(ix, lane.center().y), 22. * if sw.armed.is_some() { 1.15 } else { 1. }, t.tx.gamma_multiply(vis));
    p.text(pos2(tx, lane.center().y), anchor, label, f, t.tx.gamma_multiply(vis));
}

pub struct Pull {
    /// Pull progress in points (finger distance x [`PULL_RES`], capped at the threshold's); springs back after release.
    pub lift: f32,
    /// True once, on the frame the threshold is crossed (mid-drag).
    pub fired: bool,
    pub dragging: bool,
}

/// Vertical pull started inside `rect`: up to open (threshold [`PULL_OPEN`]), down to close ([`PULL_CLOSE`]). Commits as soon as the threshold is crossed.
pub fn pull_commit(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, rect: Rect, open: bool) -> Pull {
    let ctx = ui.ctx();
    let id = ui.scope_id().with(("pull", key));
    let th = if open { PULL_OPEN } else { PULL_CLOSE };
    let mut st = ctx.data(|d| d.get_temp::<Drag>(id)).unwrap_or_default();
    start(ui, rect, &mut st);
    let (mut held, mut fired) = (None, false);
    if st.down {
        match pos(ctx) {
            Some(p) => {
                let dy = p.y - st.o.y;
                if !st.on {
                    match super::scroll::axis(ctx) {
                        Some(Axis::Horizontal) => st.down = false,
                        Some(Axis::Vertical) => st.on = true,
                        None => {}
                    }
                }
                if st.on && !st.done {
                    let d = if open { -dy } else { dy };
                    held = Some(d.clamp(0., th) * PULL_RES);
                    if d >= th {
                        st.done = true;
                        fired = true;
                        haptic(Haptic::Confirm);
                    }
                }
            }
            None => st = Drag::default(),
        }
    }
    ctx.data_mut(|m| m.insert_temp(id, st));
    let lift = motion::drag(ctx, id.with("y"), held, 0., motion::P);
    Pull { lift, fired, dragging: st.on && !st.done }
}

/// Swipe rows and the pull, drawn below the springs in the `motion` gallery.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let mut y = full.min.y + 360.;
    for (n, name) in ["Swipe right: Play next, left: Add to queue", "Second row"].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(full.min.x + 16., y), vec2(full.width() - 32., 64.));
        let sw = swipe_row(ui, n, r, true, true);
        swipe_actions(ui, t, r, &sw, ["Play next", "Add to queue"], [icon!("mnext"), icon!("plus")]);
        let rr = r.translate(vec2(sw.dx, 0.));
        ui.painter().rect_filled(rr, 14., t.s2);
        ui.painter().text(rr.left_center() + vec2(14., 0.), Align2::LEFT_CENTER, name, crate::gfx::font(14.), t.tx);
        y += 80.;
    }
    let r = Rect::from_min_size(pos2(full.min.x + 16., y + 20.), vec2(full.width() - 32., 90.));
    let pl = pull_commit(ui, "pull", r, true);
    let rr = r.translate(vec2(0., -pl.lift));
    ui.painter().rect_filled(rr, 24., if pl.fired { t.ax } else { t.s3 });
    ui.painter().text(rr.center(), Align2::CENTER_CENTER, "Pull up 64 to commit", crate::gfx::font(14.), t.tx);
}
