//! Phone UI: touch gestures read from the raw pointer, so they never steal the drag from the scroll area they sit in
//! (egui would give a `Sense::drag` row every vertical scroll). Thresholds and resistance are the mockup's.

use super::{layout::EDGE, motion, scroll::Axis};
use crate::theme::Theme;
use eframe::egui::{pos2, vec2, Align2, Context, Pos2, Rect, Ui};

/// Pull distances that commit opening / closing the player, and the finger-to-motion ratio while pulling.
pub const PULL_OPEN: f32 = 64.;
pub const PULL_CLOSE: f32 = 64.;
pub const PULL_RES: f32 = 0.42;

#[derive(Clone, Copy)]
pub enum Haptic {
    Detent,
    Tick,
    Notch,
    Confirm,
    Heavy,
}

/// Vibration tick; does nothing on desktop.
pub fn haptic(_kind: Haptic) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::host::haptic(match _kind {
        Haptic::Detent => 27,
        Haptic::Tick => 4,
        Haptic::Notch => 26,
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

#[derive(Clone, Copy, Default)]
struct Drag {
    down: bool,
    on: bool,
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

pub struct Pull {
    /// Pull progress in points (finger distance x [`PULL_RES`], capped at the threshold's); springs back after release.
    pub lift: f32,
    /// True once, on the frame the threshold is crossed (mid-drag).
    pub fired: bool,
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
    Pull { lift, fired }
}

/// The pull, drawn below the springs in the `motion` gallery.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let y = full.min.y + 360.;
    let r = Rect::from_min_size(pos2(full.min.x + 16., y + 20.), vec2(full.width() - 32., 90.));
    let pl = pull_commit(ui, "pull", r, true);
    let rr = r.translate(vec2(0., -pl.lift));
    ui.painter().rect_filled(rr, 24., if pl.fired { t.ax } else { t.s3 });
    ui.painter().text(rr.center(), Align2::CENTER_CENTER, "Pull up 64 to commit", crate::gfx::font(14.), t.tx);
}
