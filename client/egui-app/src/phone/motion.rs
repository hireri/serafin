//! Phone UI: springs. Same integrator and constants as the mockup (`S.p`, `S.m`, `S.h`): semi-implicit Euler in 4 substeps.

use crate::theme::Theme;
use eframe::egui::{self, Context, Id, Rect, Ui};

/// (stiffness, damping) pairs: player open, player mode, horizontal jelly. `H` is underdamped on purpose.
pub const P: (f32, f32) = (330., 36.);
pub const M: (f32, f32) = (260., 32.);
pub const H: (f32, f32) = (380., 15.);
/// Pages sliding over each other: critically damped, and quicker than the player.
pub const PAGE: (f32, f32) = (700., 53.);
/// Small toggles and switches: snappy, critically-near-damped (~140 ms).
pub const SNAPPY: (f32, f32) = (1500., 74.);

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub to: f32,
    pub k: f32,
    pub c: f32,
}

impl Spring {
    pub fn new(x: f32, k: f32, c: f32) -> Self {
        Spring { x, v: 0., to: x, k, c }
    }

    pub fn step(&mut self, dt: f32) {
        let h = dt.clamp(0., 0.032) / 4.;
        for _ in 0..4 {
            self.v += (self.k * (self.to - self.x) - self.c * self.v) * h;
            self.x += self.v * h;
        }
        if self.settled() {
            self.x = self.to;
            self.v = 0.;
        }
    }

    pub fn settled(&self) -> bool {
        (self.to - self.x).abs() < 4e-4 && self.v.abs() < 4e-3
    }

    /// Sets the velocity (units/s), e.g. the drag velocity at release.
    pub fn kick(&mut self, v: f32) {
        self.v = v;
    }

    /// Follows a finger: jumps to `x` and remembers the velocity it implied, so a release carries it on.
    pub fn hold(&mut self, x: f32, dt: f32) {
        if dt > 0. {
            self.v = (x - self.x) / dt;
        }
        self.x = x;
        self.to = x;
    }
}

fn dt(ctx: &Context) -> f32 {
    ctx.input(|i| i.unstable_dt)
}

/// Spring kept in `ctx` under `id`, moved toward `to` this frame (starts at `to`). Interruptible: a new target keeps position and velocity.
/// Repaints every frame until settled. With reduced motion it jumps.
pub fn tick(ctx: &Context, id: Id, to: f32, (k, c): (f32, f32)) -> f32 {
    update(ctx, id, to, k, c, |s| {
        s.to = to;
        true
    })
}

/// Like [`tick`] while `held` is `Some(x)`: the spring follows the finger at `x`; when it is `None` it springs to `to` with the velocity of the drag.
pub fn drag(ctx: &Context, id: Id, held: Option<f32>, to: f32, (k, c): (f32, f32)) -> f32 {
    let d = dt(ctx);
    update(ctx, id, held.unwrap_or(to), k, c, |s| match held {
        // No step while held: it would carry the spring past the finger by its own velocity, and the next frame would
        // measure from there, which shows as jitter.
        Some(x) => {
            s.hold(x, d);
            false
        }
        None => {
            s.to = to;
            true
        }
    })
}

/// [`drag`] over 0..1 for a gesture that reports how far it has travelled, not where it is: it takes the spring from wherever
/// it is, so catching it midway does not jump.
pub fn drag_by(ctx: &Context, id: Id, travel: Option<f32>, to: f32, sp: (f32, f32)) -> f32 {
    let grab = id.with("grab");
    let held = travel.map(|d| {
        let from = ctx.data(|m| m.get_temp::<f32>(grab).or_else(|| m.get_temp::<Spring>(id).map(|s| s.x))).unwrap_or(to);
        ctx.data_mut(|m| m.insert_temp(grab, from));
        (from + d).clamp(0., 1.)
    });
    if held.is_none() {
        ctx.data_mut(|m| m.remove::<f32>(grab));
    }
    drag(ctx, id, held, to, sp)
}

/// Sets the velocity of the spring `id` (for example a flick); it must already exist.
pub fn kick(ctx: &Context, id: Id, v: f32) {
    if let Some(mut s) = ctx.data(|d| d.get_temp::<Spring>(id)) {
        s.kick(v);
        ctx.data_mut(|d| d.insert_temp(id, s));
        ctx.request_repaint();
    }
}

fn update(ctx: &Context, id: Id, init: f32, k: f32, c: f32, f: impl FnOnce(&mut Spring) -> bool) -> f32 {
    let mut s = ctx.data(|d| d.get_temp::<Spring>(id)).unwrap_or_else(|| Spring::new(init, k, c));
    (s.k, s.c) = (k, c);
    let free = f(&mut s);
    if crate::gfx::reduced_motion() {
        s.x = s.to;
        s.v = 0.;
    } else if free {
        s.step(dt(ctx));
    }
    if !s.settled() {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, s));
    s.x
}

/// Visual check of everything in this module, shown with `SERAFIN_PHONE_GALLERY=motion`. Tap a track to move the dot.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let id = Id::NULL.with("motion-gallery");
    let auto = ctx.input(|i| i.time) as i64 / 2 % 2 == 1;
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
    for (n, (name, sp)) in [("P  critically damped 330/36", P), ("M  260/32", M), ("H  jelly 380/15", H)].into_iter().enumerate() {
        let y = full.min.y + 60. + n as f32 * 80.;
        let x = tick(&ctx, id.with(n), if auto { 1. } else { 0. }, sp);
        let track = Rect::from_min_max(egui::pos2(full.min.x + 40., y), egui::pos2(full.max.x - 40., y + 4.));
        let p = ui.painter();
        p.rect_filled(track, 2., t.s3);
        p.circle_filled(egui::pos2(egui::lerp(track.min.x..=track.max.x, x), y + 2.), 14., t.ax);
        p.text(egui::pos2(track.min.x, y - 28.), egui::Align2::LEFT_CENTER, name, crate::gfx::font(14.), t.tm);
    }
    super::gesture::gallery(ui, t, full);
    super::sheet::gallery(ui, t, full);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_takes_a_moving_spring_from_where_it_is() {
        let (ctx, id) = (Context::default(), Id::unique("caught"));
        ctx.data_mut(|d| d.insert_temp(id, Spring::new(0.4, P.0, P.1)));
        assert_eq!(drag_by(&ctx, id, Some(0.), 0., P), 0.4);
        assert!((drag_by(&ctx, id, Some(0.1), 0., P) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_held_spring_sits_exactly_under_the_finger() {
        let (ctx, id) = (Context::default(), Id::unique("held"));
        for x in [0., 0.2, 0.5, 0.55] {
            assert_eq!(drag(&ctx, id, Some(x), 0., P), x);
        }
    }
}
