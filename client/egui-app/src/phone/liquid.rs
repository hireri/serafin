use super::gesture::{haptic, Haptic};
use super::scroll;
use crate::gfx::{font_w, icon_scaled, rad, reduced_motion, text_w, trunc, Weight};
use crate::glass::{self, Spec};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
use std::fmt::Debug;
use std::hash::Hash;

pub const POINTS: f32 = 0.01;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn effective_tuning(t: Tuning) -> Tuning {
    if reduced_motion() {
        Tuning::new(t.response.min(0.25), 1.0)
    } else {
        t
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    pub response: f32,
    pub damping: f32,
}

impl Tuning {
    pub const fn new(response: f32, damping: f32) -> Self {
        Self { response, damping }
    }

    pub const SNAP: Tuning = Tuning::new(0.18, 1.0);
    pub const SMOOTH: Tuning = Tuning::new(0.38, 0.86);
    pub const PRESS: Tuning = Tuning::new(0.36, 0.62);
    pub const BOUNCY: Tuning = Tuning::new(0.48, 0.68);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub started: bool,
}

impl Spring {
    pub const PRECISION: f32 = 0.002;

    pub fn new(value: f32) -> Self {
        Self { value, velocity: 0.0, started: true }
    }

    pub fn step(&mut self, target: f32, tuning: Tuning, dt: f32) -> bool {
        self.step_within(target, tuning, dt, Self::PRECISION)
    }

    pub fn step_within(&mut self, target: f32, tuning: Tuning, dt: f32, precision: f32) -> bool {
        if !self.started {
            *self = Self::new(target);
            return false;
        }
        let w = std::f32::consts::TAU / tuning.response.max(0.01);
        let z = tuning.damping.clamp(0.05, 1.0);
        let x0 = self.value - target;
        let v0 = self.velocity;
        let (x, v, reach) = if z > 0.999 {
            let c = v0 + w * x0;
            let e = (-w * dt).exp();
            let (x, v) = ((x0 + c * dt) * e, (v0 - w * c * dt) * e);
            (x, v, x.abs() + (v + w * x).abs() / (std::f32::consts::E * w))
        } else {
            let wd = w * (1.0 - z * z).sqrt();
            let e = (-z * w * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let b = (v0 + z * w * x0) / wd;
            let (x, v) = (e * (x0 * c + b * s), e * (v0 * c - (z * w * b + wd * x0) * s));
            (x, v, x.hypot((v + z * w * x) / wd))
        };
        self.value = target + x;
        self.velocity = v;
        if reach < precision {
            self.value = target;
            self.velocity = 0.0;
            return false;
        }
        true
    }

    pub fn set(&mut self, value: f32) {
        *self = Self::new(value);
    }
}

pub fn spring(ctx: &Context, id: Id, target: f32, tuning: Tuning, dt: f32) -> f32 {
    let mut moving = false;
    let tuning = effective_tuning(tuning);
    let v = ctx.data_mut(|m| {
        let s = m.get_temp_mut_or_default::<Spring>(id);
        moving = s.step(target, tuning, dt);
        s.value
    });
    if moving {
        ctx.request_repaint();
    }
    v
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring2d {
    pub x: Spring,
    pub y: Spring,
}

impl Spring2d {
    pub fn new(value: Vec2) -> Self {
        Self { x: Spring::new(value.x), y: Spring::new(value.y) }
    }

    pub fn value(&self) -> Vec2 {
        vec2(self.x.value, self.y.value)
    }

    pub fn step(&mut self, target: Vec2, tuning: Tuning, dt: f32) -> bool {
        self.x.step(target.x, tuning, dt) | self.y.step(target.y, tuning, dt)
    }
}

pub fn rubber_band(distance: f32, limit: f32) -> f32 {
    let lim = limit.max(1e-6);
    let a = distance.abs() * 0.55;
    distance.signum() * (1.0 - 1.0 / (a / lim + 1.0)) * lim
}

pub fn dt(ctx: &Context) -> f32 {
    ctx.input(|i| i.stable_dt).clamp(1. / 240., 1. / 20.)
}

#[derive(Clone, Copy, Default)]
struct PressState {
    press: Spring,
    pull: Spring2d,
    hover: Spring,
    glow: Spring,
    glow_at: Vec2,
    origin: Pos2,
    was_held: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PressEffect {
    pub rect: Rect,
    pub scale: f32,
    pub amount: f32,
    pub hover: f32,
    pub bend: f32,
    pub glow: Option<(Pos2, f32)>,
}

impl PressEffect {
    pub fn update(ui: &Ui, r: &Response, strength: f32) -> PressEffect {
        let ctx = ui.ctx();
        let frame_dt = dt(ctx);
        let rest = r.rect;
        let motion = if reduced_motion() || !glass::liquid_on() { 0.0 } else { strength };
        let (pointer, press_origin, any_down) = ctx.input(|i| {
            (
                r.interact_pointer_pos().or_else(|| i.pointer.latest_pos()),
                i.pointer.press_origin(),
                i.pointer.any_down(),
            )
        });
        let mut s: PressState = ctx.data(|d| d.get_temp(r.id.with("press_fx"))).unwrap_or_default();
        let dragging = scroll::is_dragging(ctx);
        let raw_down = (r.is_pointer_button_down_on() && !dragging) || scroll::touch_hold_tap(ui, rest).0;
        let held = raw_down || (s.was_held && any_down && !dragging);
        let pressed = held && !s.was_held;
        if pressed {
            s.origin = press_origin.or(pointer).unwrap_or(rest.center());
        }
        s.was_held = held;

        let mut pull = Vec2::ZERO;
        if held {
            if let Some(p) = pointer {
                let d = p - s.origin;
                let lim = (rest.height() * 0.42).clamp(8.0, 18.0);
                pull = vec2(rubber_band(d.x, lim), rubber_band(d.y, lim));
            }
        }
        let inside = held && (r.hovered() || pointer.is_some_and(|p| rest.contains(p)));
        let mut shaped = s.press.step(
            if held {
                if inside { 1.0 } else { 0.55 }
            } else {
                0.0
            },
            effective_tuning(if held { Tuning::new(0.24, 0.78) } else { Tuning::new(0.40, 0.80) }),
            frame_dt,
        );
        shaped |= s.pull.step(pull, effective_tuning(Tuning::new(if held { 0.16 } else { 0.42 }, 0.62)), frame_dt);

        if held {
            if let Some(p) = pointer {
                if pressed || s.glow.value < 0.05 {
                    s.glow_at = p - rest.center();
                } else {
                    let half = rest.size() * 0.5;
                    let to = p - rest.center();
                    let clamped = vec2(to.x.clamp(-half.x, half.x), to.y.clamp(-half.y, half.y));
                    s.glow_at = s.glow_at + (clamped - s.glow_at) * 0.25;
                }
            }
        }
        let glowing = s.glow.step(held as u32 as f32, if held { Tuning::new(0.16, 1.0) } else { Tuning::new(0.55, 1.0) }, frame_dt);
        let moving = s.hover.step(r.hovered() as u32 as f32, Tuning::SNAP, frame_dt) | shaped | glowing;
        if moving {
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(r.id.with("press_fx"), s));

        let size = rest.size();
        let grow = (size.y * 0.16).min(7.0) * s.press.value * motion;
        let p = s.pull.value() * motion;
        let stretch = vec2(p.x.abs() * 0.55 - p.y.abs() * 0.22, p.y.abs() * 0.55 - p.x.abs() * 0.22);
        let rect = Rect::from_center_size(rest.center() + p * 0.5, (size + Vec2::splat(grow) + stretch).max(Vec2::splat(4.0)));
        PressEffect {
            rect: if motion > 0.0 && (shaped || held) { rect } else { rest },
            scale: if motion > 0.0 { 1.0 + grow.max(0.0) / size.y.max(1.0) * 0.45 } else { 1.0 },
            amount: s.press.value,
            hover: s.hover.value,
            bend: p.x * 0.018,
            glow: (s.glow.value > 0.003 && motion > 0.0).then(|| {
                let k = rect.size().x / size.x.max(1.0);
                (rect.center() + s.glow_at * k, s.glow.value.clamp(0.0, 1.0))
            }),
        }
    }

    pub fn apply(&self, spec: Spec, darkness: f32) -> Spec {
        let press = self.amount.max(0.0);
        let mut spec = spec
            .bright(0.02 * press)
            .bend(self.bend)
            .refract_mul(1.0 + 0.25 * press)
            .shadow_mul(1.0 + 0.35 * press);
        if let Some((pos, s)) = self.glow {
            spec = spec.glow(pos, s * lerp(0.5, 0.25, darkness));
        }
        spec
    }
}

#[derive(Clone, Copy, Default)]
struct Grab {
    off: f32,
    on: bool,
}

#[allow(clippy::too_many_arguments)]
fn drag_target_held(ctx: &Context, id: Id, r: &Response, held: bool, ox: f32, pos: f32, lo: f32, hi: f32, limit: f32) -> Option<f32> {
    let grab_id = id.with("grab");
    let mut g: Grab = ctx.data(|d| d.get_temp(grab_id)).unwrap_or_default();
    let pointer = r.interact_pointer_pos().or_else(|| if held { ctx.input(|i| i.pointer.latest_pos()) } else { None });
    let mut out = None;
    if held {
        if let Some(p) = pointer {
            if !g.on {
                g = Grab { off: 0.0, on: true };
                if (p.x - ox - pos).abs() < limit * 2.5 {
                    g.off = p.x - ox - pos;
                }
            }
            let x = p.x - ox - g.off;
            let clamped = x.clamp(lo, hi);
            out = Some(clamped + rubber_band(x - clamped, limit));
        }
    } else {
        g.on = false;
    }
    ctx.data_mut(|d| d.insert_temp(grab_id, g));
    out
}

#[allow(clippy::too_many_arguments)]
pub fn drag_target(ctx: &Context, id: Id, r: &Response, ox: f32, pos: f32, lo: f32, hi: f32, limit: f32) -> Option<f32> {
    let held = r.dragged() || r.is_pointer_button_down_on();
    drag_target_held(ctx, id, r, held, ox, pos, lo, hi, limit)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Thumb {
    pub pos: Spring,
    pub lift: Spring,
    chase: Spring,
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbFrame {
    pub size: Vec2,
    pub base: Vec2,
    pub lift: f32,
    pub bend: f32,
    pub at_rest: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbFlex {
    pub chase: Tuning,
    pub amount: f32,
    pub at: f32,
    pub width: f32,
    pub settle: Tuning,
}

impl ThumbFlex {
    pub const THUMB: ThumbFlex = ThumbFlex {
        chase: Tuning::new(0.628, 0.5),
        amount: 0.159,
        at: 2.4,
        width: 1.0,
        settle: Tuning::new(0.36, 0.76),
    };

    pub const BLOB: ThumbFlex = ThumbFlex {
        chase: Tuning::new(0.42, 0.90),
        amount: 0.16,
        at: 2.3,
        width: 1.0,
        settle: Tuning::new(0.20, 0.95),
    };

    pub fn liquid(self, liquidity: f32) -> ThumbFlex {
        let l = liquidity.clamp(0.0, 1.0);
        let (amount, response, damping) = if l <= 0.5 {
            let t = l / 0.5;
            (self.amount * t, lerp(0.25, self.chase.response, t), lerp(1.0, self.chase.damping, t))
        } else {
            let t = (l - 0.5) / 0.5;
            (self.amount * (1.0 + 0.6 * t), self.chase.response * (1.0 + 1.4 * t), self.chase.damping * (1.0 - 0.35 * t))
        };
        ThumbFlex { chase: Tuning::new(response, damping), amount, ..self }
    }
}

impl Thumb {
    pub fn step(&mut self, ctx: &Context, target: f32, follow: Tuning, raised: bool, rest: Vec2, lifted: Vec2) -> ThumbFrame {
        let k = (rest.y / 24.0).clamp(1.0, 3.0);
        let flex = ThumbFlex { at: ThumbFlex::THUMB.at * k, ..ThumbFlex::THUMB }.liquid(0.5);
        self.step_flex(ctx, target, follow, raised, rest, lifted, flex)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_flex(&mut self, ctx: &Context, target: f32, follow: Tuning, raised: bool, rest: Vec2, lifted: Vec2, flex: ThumbFlex) -> ThumbFrame {
        let frame_dt = dt(ctx);
        let follow = effective_tuning(follow);
        let mut moving = self.pos.step_within(target, follow, frame_dt, POINTS);
        let far = (self.pos.value - target).abs() > rest.x.max(rest.y) * 0.18;
        let up = raised || (far && self.lift.value > 0.3);
        let t = if up { Tuning::new(0.27, 0.72) } else { flex.settle };
        moving |= self.lift.step(up as u32 as f32, effective_tuning(t), frame_dt);
        let lift = self.lift.value.max(0.0);
        let base = rest + (lifted - rest) * lift;
        let stretch = base.x.max(base.y) * flex.amount / (flex.at * 1000.0) * (0.2 + 0.8 * lift.min(1.0));
        let rate = std::f32::consts::TAU / flex.chase.response.max(0.01);
        let precision = POINTS / (stretch * rate).max(1e-6);
        moving |= self.chase.step_within(self.pos.velocity, flex.chase, frame_dt, precision);
        if moving {
            ctx.request_repaint();
        }
        let u = self.chase.velocity / 1000.0;
        let s = if reduced_motion() { 0.0 } else { flex.amount * (u / flex.at).tanh() };
        let w = 1.0 + s * (0.2 + 0.8 * lift.min(1.0));
        ThumbFrame {
            size: vec2(base.x * w.powf(flex.width), base.y / w),
            base,
            lift,
            bend: (self.pos.velocity / 1800.0).clamp(-0.35, 0.35),
            at_rest: !moving && !raised,
        }
    }
}

pub fn draw_thumb_lens(painter: &Painter, t: &Theme, rect: Rect, f: &ThumbFrame, knob: Color32, k: f32) {
    let r = rect.width().min(rect.height()) * 0.5;
    if f.lift <= 0.02 || !glass::liquid_on() {
        let shadow = rect.translate(vec2(0.0, 1.5 * k)).expand(1.5 * k);
        let sr = shadow.width().min(shadow.height()) * 0.5;
        painter.rect_filled(shadow, rad(sr), Color32::from_black_alpha(if t.dark { 46 } else { 28 }));
        painter.rect_filled(rect, rad(r), knob);
        return;
    }
    let lift = f.lift.clamp(0.0, 1.0);
    let corner = if (f.size.x - f.base.x).abs() > 0.1 || (f.size.y - f.base.y).abs() > 0.1 {
        let ratio_k = ((rect.width().max(rect.height()) / rect.width().min(rect.height()).max(0.1)) - 1.0).clamp(0.0, 0.3) / 0.3;
        glass::stretched((f.base.x, f.base.y), (rect.width(), rect.height()), lerp(2.0, 2.18, ratio_k))
    } else {
        glass::capsule((rect.width(), rect.height()))
    };
    let tint = knob.gamma_multiply((1.0 - lift * 1.35).max(0.0).powf(1.2));
    let spec = Spec::lens(1.0)
        .corner(corner)
        .dark(t.dark as u8 as f32)
        .bend(f.bend)
        .refract_mul(lift)
        .tint(tint, 0.0);
    glass::glass(painter, rect, r, tint, Color32::TRANSPARENT, spec);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialKind {
    Regular,
    Clear,
    Thick,
}

#[allow(clippy::too_many_arguments)]
pub fn surface(
    painter: &Painter,
    t: &Theme,
    rect: Rect,
    corner: ((f32, f32), f32),
    radius: f32,
    kind: MaterialKind,
    alpha: f32,
    press: Option<&PressEffect>,
    tint: Option<(Color32, f32)>,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 || !rect.is_positive() {
        return;
    }
    if !glass::liquid_on() {
        let fill = if let Some((c, _)) = tint {
            c.gamma_multiply(alpha)
        } else if matches!(kind, MaterialKind::Clear) {
            Color32::from_black_alpha((0x38 as f32 * alpha) as u8)
        } else {
            t.s2.gamma_multiply(alpha)
        };
        painter.rect_filled(rect, rad(radius), fill);
        return;
    }
    let darkness = t.dark as u8 as f32;
    let mut spec = match kind {
        MaterialKind::Regular => Spec::regular(alpha),
        MaterialKind::Clear => Spec::clear(alpha),
        MaterialKind::Thick => Spec::thick(alpha),
    }
    .corner(corner)
    .dark(darkness);
    if let Some(p) = press {
        spec = p.apply(spec, darkness);
    }
    if let Some((c, follow)) = tint {
        spec = spec.tint(c, follow);
    }
    let fallback = match tint {
        Some((c, _)) => c,
        None => match kind {
            MaterialKind::Thick => t.s2.gamma_multiply(0.92),
            MaterialKind::Regular => t.s2.gamma_multiply(0.42),
            MaterialKind::Clear => t.s1.gamma_multiply(0.24),
        },
    };
    glass::glass(painter, rect, radius, fallback, t.edge(), spec);
}

#[allow(clippy::too_many_arguments)]
pub fn pill_button(
    ui: &Ui,
    t: &Theme,
    id: impl Hash + Debug,
    rect: Rect,
    label: &str,
    kind: MaterialKind,
    tint: Option<Color32>,
    ink: Color32,
    font_size: f32,
) -> Response {
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let body = gel.rect;
    let corner = glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    surface(ui.painter(), t, body, corner, radius, kind, 1.0, Some(&gel), tint.map(|c| (c.gamma_multiply(0.86), 0.0)));
    ui.painter().text(body.center(), Align2::CENTER_CENTER, label, font_w(font_size * gel.scale, Weight::Semi), ink);
    r
}

#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &Ui,
    t: &Theme,
    id: impl Hash + Debug,
    rect: Rect,
    icon_uri: &'static str,
    icon_size: f32,
    kind: MaterialKind,
    tint: Option<Color32>,
    ink: Color32,
) -> Response {
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let body = gel.rect;
    let corner = glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    surface(ui.painter(), t, body, corner, radius, kind, 1.0, Some(&gel), tint.map(|c| (c.gamma_multiply(0.86), 0.0)));
    icon_scaled(ui, icon_uri, body.center(), icon_size, gel.scale, ink);
    r
}

pub fn plain_press_button(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, radius: f32, fill: Color32, on_glass: bool) -> (Response, PressEffect) {
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let p = ui.painter();
    let rd = rad(radius);
    if fill.a() > 0 {
        p.rect_filled(gel.rect, rd, fill);
    }
    let highlight = if on_glass {
        let base = if t.dark { Color32::WHITE } else { Color32::BLACK };
        base.gamma_multiply(0.05 * gel.hover + 0.08 * gel.amount.max(0.0))
    } else {
        t.tx.gamma_multiply(0.04 * gel.hover + 0.07 * gel.amount.max(0.0))
    };
    if highlight.a() > 0 {
        p.rect_filled(gel.rect, rd, highlight);
    }
    (r, gel)
}

#[derive(Clone, Copy, Default)]
struct SwitchState {
    was_held: bool,
    origin: Pos2,
    last_x: f32,
}

pub fn switch(ui: &Ui, t: &Theme, id: impl Hash + Debug, hit_rect: Rect, right: f32, cy: f32, on: &mut bool) -> (bool, f32) {
    let ctx = ui.ctx().clone();
    let size = vec2(60.0, 27.0);
    let rest = vec2(36.0, 23.0);
    let lifted = vec2(52.0, 35.0);
    let track = Rect::from_min_size(pos2(right - size.x, cy - size.y * 0.5), size);
    scroll::keep(&ctx, hit_rect);
    let uid = ui.scope_id().with(id);
    let r = ui.interact(hit_rect, uid, Sense::click_and_drag());
    if r.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let pad = 2.0;
    let ox = track.min.x;
    let x0 = pad + rest.x * 0.5;
    let x1 = track.width() - pad - rest.x * 0.5;
    let mid = (x0 + x1) * 0.5;
    let thumb_id = uid.with("thumb");
    let mut d: Thumb = ctx.data(|m| m.get_temp(thumb_id)).unwrap_or_default();
    if !d.pos.started {
        d.pos.set(if *on { x1 } else { x0 });
    }

    let (tht_held, tht_tap) = scroll::touch_hold_tap(ui, hit_rect);
    let (any_down, press_origin, latest_pos) = ctx.input(|i| (i.pointer.any_down(), i.pointer.press_origin(), i.pointer.latest_pos()));
    let pointer = r.interact_pointer_pos().or(latest_pos);
    let mut sw: SwitchState = ctx.data(|m| m.get_temp(uid.with("sw_state"))).unwrap_or_default();
    let was_held = sw.was_held;
    let raw_held = r.dragged() || r.is_pointer_button_down_on() || tht_held;
    let held = raw_held || (was_held && any_down);
    let origin_x = if was_held || held {
        if held && !was_held {
            let o = press_origin.or(pointer).unwrap_or(track.center());
            sw.origin = o;
            sw.last_x = pointer.map_or(o.x, |p| p.x);
        } else if held {
            if let Some(p) = pointer {
                sw.last_x = p.x;
            }
        }
        sw.origin.x
    } else {
        press_origin.or(pointer).unwrap_or(track.center()).x
    };
    let px = pointer.map_or(if was_held || held { sw.last_x } else { origin_x }, |p| p.x);
    let released = (was_held && !any_down) || r.drag_stopped() || r.clicked() || tht_tap;
    sw.was_held = held;
    ctx.data_mut(|m| m.insert_temp(uid.with("sw_state"), sw));

    let dragged = drag_target_held(&ctx, uid, &r, held, ox, d.pos.value, x0, x1, 5.0);

    let before = *on;
    if released {
        let moved = (px - origin_x).abs() > 4.0;
        *on = if moved { d.pos.value > mid } else { !before };
    }
    let changed = before != *on;
    if changed {
        haptic(Haptic::Notch);
        if d.lift.value < 0.3 {
            d.lift.value = 0.31;
        }
    }

    let home = if *on { x1 } else { x0 };
    let moved = held && (px - origin_x).abs() > 3.0;
    let target = dragged.filter(|_| moved).unwrap_or(home);
    let follow = if dragged.is_some() && moved {
        Tuning::new(0.14, 0.9)
    } else {
        Tuning::new(0.32, 0.80)
    };
    let f = d.step(&ctx, target, follow, held, rest, lifted);
    ctx.data_mut(|m| m.insert_temp(thumb_id, d));

    let prog = ((d.pos.value - x0) / (x1 - x0)).clamp(0.0, 1.0);
    let p = ui.painter();
    let tr = rad(size.y * 0.5);
    let off = if t.dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 52)
    } else {
        Color32::from_rgba_unmultiplied(120, 120, 128, 82)
    };
    let on_c = Color32::from_rgb(0x34, 0xC7, 0x59);
    p.rect_filled(track, tr, off);
    if prog > 0.001 {
        p.rect_filled(track, tr, on_c.gamma_multiply(prog));
    }
    let thumb_rect = Rect::from_center_size(pos2(ox + d.pos.value, track.center().y), f.size);
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 1.0);

    (changed, f.lift.clamp(0.0, 1.0))
}

pub fn segmented(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, opts: &[&str], sel: &mut usize) -> bool {
    let ctx = ui.ctx().clone();
    let n = opts.len().max(1);
    *sel = (*sel).min(n - 1);
    let before = *sel;

    scroll::keep(&ctx, rect);
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click_and_drag());
    if r.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let cw = rect.width() / n as f32;
    let ox = rect.min.x;
    let cell = |i: usize| Rect::from_min_size(pos2(ox + cw * i as f32, rect.min.y), vec2(cw, rect.height()));
    let first = cell(0).center().x - ox;
    let last = cell(n - 1).center().x - ox;
    let nearest = |x: f32| (((x - first) / cw.max(1.0)).round().max(0.0) as usize).min(n - 1);

    let thumb_id = uid.with("thumb");
    let mut d: Thumb = ctx.data(|m| m.get_temp(thumb_id)).unwrap_or_default();
    if !d.pos.started {
        d.pos.set(cell(*sel).center().x - ox);
    }
    let (tht_held, tht_tap) = scroll::touch_hold_tap(ui, rect);
    let held = r.dragged() || r.is_pointer_button_down_on() || tht_held;
    let dragged = drag_target(&ctx, uid, &r, ox, d.pos.value, first, last, 8.0);
    let press_origin = ctx.input(|i| i.pointer.press_origin());
    let pointer = r.interact_pointer_pos().or_else(|| ctx.input(|i| i.pointer.latest_pos()));

    if r.drag_stopped() || r.clicked() || tht_tap {
        let px = pointer.map_or(d.pos.value + ox, |p| p.x);
        let moved = press_origin.is_some_and(|o| (px - o.x).abs() > 4.0);
        *sel = if moved { nearest(d.pos.value) } else { nearest(px - ox) };
    }

    let changed = before != *sel;
    if changed {
        haptic(Haptic::Tick);
        if d.lift.value < 0.3 {
            d.lift.value = 0.31;
        }
    }

    let target = dragged.unwrap_or(cell(*sel).center().x - ox);
    let inset = 3.0;
    let rest = vec2((cw - inset * 2.0).max(8.0), (rect.height() - inset * 2.0).max(8.0));
    let lifted = vec2(cw * 1.07 + 4.0, rect.height() * 1.34);
    let follow = if dragged.is_some() { Tuning::new(0.13, 0.9) } else { Tuning::new(0.36, 0.80) };
    let f = d.step(&ctx, target, follow, held, rest, lifted);
    ctx.data_mut(|m| m.insert_temp(thumb_id, d));

    let thumb_rect = Rect::from_center_size(pos2(ox + d.pos.value, rect.center().y), f.size);
    let lift = f.lift.clamp(0.0, 1.0);
    let knob = if t.dark { t.s3.lerp_to_gamma(Color32::WHITE, 0.16) } else { Color32::WHITE };
    let p = ui.painter();
    let track_r = rad(rect.height() * 0.5);
    p.rect_filled(rect, track_r, t.s2);
    p.rect_stroke(rect, track_r, Stroke::new(1.0, t.edge()), egui::StrokeKind::Inside);

    let clipping = p.clip_rect();
    let draw_labels = |painter: &Painter, scale: f32, weight: Weight, color: Color32| {
        let font = font_w(13.5 * scale, weight);
        for (i, label) in opts.iter().enumerate() {
            let c = cell(i);
            let max_w = (c.width() - 10.0).max(0.0);
            if text_w(painter, label, font.clone()) <= max_w {
                painter.text(c.center(), Align2::CENTER_CENTER, *label, font.clone(), color);
            } else {
                trunc(painter, pos2(c.min.x + 5.0, c.center().y), max_w, label, font.clone(), color);
            }
        }
    };

    for side in [
        Rect::from_min_max(rect.min, pos2(thumb_rect.min.x, rect.max.y)),
        Rect::from_min_max(pos2(thumb_rect.max.x, rect.min.y), rect.max),
    ] {
        let cl = side.intersect(clipping);
        if cl.is_positive() {
            let sp = p.with_clip_rect(cl);
            draw_labels(&sp, 1.0, Weight::Medium, t.tm);
        }
    }

    draw_thumb_lens(p, t, thumb_rect, &f, knob, 1.0);

    let inside_clip = thumb_rect.intersect(clipping);
    if inside_clip.is_positive() {
        let sp = p.with_clip_rect(inside_clip);
        draw_labels(&sp, 1.0 + 0.15 * lift, Weight::Semi, t.tx);
    }

    changed
}

pub fn slider(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, v: &mut f32, min: f32, max: f32, step: f32) -> bool {
    let ctx = ui.ctx().clone();
    let touch = rect.expand2(vec2(0.0, ((48.0 - rect.height()) * 0.5).max(0.0)));
    scroll::keep(&ctx, touch);
    let uid = ui.scope_id().with(id);
    let r = ui.interact(touch, uid, Sense::click_and_drag());
    if r.hovered() || r.is_pointer_button_down_on() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }

    let rest = vec2(32.0, 20.0);
    let lifted = vec2(44.0, 28.0);
    let span = (max - min).max(1e-6);
    let ox = rect.min.x;
    let x0 = rest.x * 0.5;
    let x1 = (rect.width() - rest.x * 0.5).max(x0 + 1.0);
    let to_x = |val: f32| x0 + (x1 - x0) * ((val - min) / span).clamp(0.0, 1.0);

    let thumb_id = uid.with("thumb");
    let grab_id = uid.with("grab");
    let mut d: Thumb = ctx.data(|m| m.get_temp(thumb_id)).unwrap_or_default();
    if !d.pos.started {
        d.pos.set(to_x(*v));
    }
    let mut grab: Grab = ctx.data(|m| m.get_temp(grab_id)).unwrap_or_default();
    let held = r.dragged() || r.is_pointer_button_down_on();
    let pointer = r.interact_pointer_pos().or_else(|| if held { ctx.input(|i| i.pointer.latest_pos()) } else { None });

    let mut over = 0.0;
    let before = *v;
    if held {
        if let Some(p) = pointer {
            if !grab.on {
                let at = d.pos.value + ox;
                grab = Grab {
                    off: if (p.x - at).abs() < lifted.x * 0.6 { p.x - at } else { 0.0 },
                    on: true,
                };
            }
            let x = p.x - ox - grab.off;
            over = rubber_band(x - x.clamp(x0, x1), 10.0);
            let raw = min + span * ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            *v = if step > 0.0 {
                (min + ((raw - min) / step).round() * step).clamp(min, max)
            } else {
                raw.clamp(min, max)
            };
        }
    } else {
        grab.on = false;
    }
    ctx.data_mut(|m| m.insert_temp(grab_id, grab));

    let changed = (*v - before).abs() > 1e-6;
    if changed {
        haptic(Haptic::Tick);
    }

    let target = to_x(*v) + over;
    let gap = (d.pos.value - target).abs() / lifted.x;
    let follow = if held && step <= 0.0 {
        Tuning::new(0.085 + 0.16 * smoothstep(0.4, 1.6, gap), 0.92)
    } else {
        Tuning::new(0.30, 0.82)
    };
    let f = d.step(&ctx, target, follow, held, rest, lifted);
    ctx.data_mut(|m| m.insert_temp(thumb_id, d));

    let px = ox + d.pos.value;
    let cy = rect.center().y;
    let track_h = 6.0;
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), track_h));
    let fill = Rect::from_min_max(track.min, pos2(px.clamp(track.min.x + track_h, track.max.x), track.max.y));
    let p = ui.painter();
    let tr = rad(track_h * 0.5);
    p.rect_filled(track, tr, t.s3);
    p.rect_filled(fill, tr, t.ax);
    if step > 0.0 {
        let n = (span / step).round() as i32;
        if (1..=12).contains(&n) {
            for i in 0..=n {
                let x = ox + to_x(min + step * i as f32);
                p.circle_filled(pos2(x, cy), 1.0, Color32::from_black_alpha(41));
            }
        }
    }
    let thumb_rect = Rect::from_center_size(pos2(px, cy), f.size);
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 1.0);

    changed
}

pub fn vslider(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, v: &mut f32, min: f32, max: f32, default_val: f32) -> (bool, bool, Pos2) {
    let ctx = ui.ctx().clone();
    scroll::keep_vertical(&ctx, rect);
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click_and_drag());
    if r.hovered() || r.is_pointer_button_down_on() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }

    let rest = vec2(rect.width().min(18.0), 28.0);
    let lifted = vec2(26.0, 40.0);
    let span = (max - min).max(1e-6);
    let oy = rect.min.y;
    let y_top = rest.y * 0.5;
    let y_bot = (rect.height() - rest.y * 0.5).max(y_top + 1.0);
    let to_y = |val: f32| y_bot - (y_bot - y_top) * ((val - min) / span).clamp(0.0, 1.0);

    let thumb_id = uid.with("thumb");
    let grab_id = uid.with("grab");
    let mut d: Thumb = ctx.data(|m| m.get_temp(thumb_id)).unwrap_or_default();
    if !d.pos.started {
        d.pos.set(to_y(*v));
    }
    let mut grab: Grab = ctx.data(|m| m.get_temp(grab_id)).unwrap_or_default();
    let held = r.dragged() || r.is_pointer_button_down_on();
    let pointer = r.interact_pointer_pos().or_else(|| if held { ctx.input(|i| i.pointer.latest_pos()) } else { None });

    let before = *v;
    let mut over = 0.0;
    if r.double_clicked() {
        *v = default_val.clamp(min, max);
        haptic(Haptic::Notch);
    } else if held {
        if let Some(p) = pointer {
            if !grab.on {
                let at = d.pos.value + oy;
                grab = Grab {
                    off: if (p.y - at).abs() < lifted.y * 0.6 { p.y - at } else { 0.0 },
                    on: true,
                };
            }
            let y = p.y - oy - grab.off;
            over = rubber_band(y - y.clamp(y_top, y_bot), 10.0);
            let frac = ((y_bot - y) / (y_bot - y_top).max(1.0)).clamp(0.0, 1.0);
            *v = (min + span * frac).clamp(min, max);
        }
    } else {
        grab.on = false;
    }
    ctx.data_mut(|m| m.insert_temp(grab_id, grab));

    let changed = (*v - before).abs() > 1e-6;
    if changed {
        haptic(Haptic::Tick);
    }

    let target = to_y(*v) + over;
    let gap = (d.pos.value - target).abs() / lifted.y;
    let follow = if held {
        Tuning::new(0.085 + 0.16 * smoothstep(0.4, 1.6, gap), 0.92)
    } else {
        Tuning::new(0.30, 0.82)
    };
    let mut f = d.step(&ctx, target, follow, held, vec2(rest.y, rest.x), vec2(lifted.y, lifted.x));
    f.size = vec2(f.size.y, f.size.x);
    f.base = vec2(f.base.y, f.base.x);
    ctx.data_mut(|m| m.insert_temp(thumb_id, d));

    let thumb_center = pos2(rect.center().x, oy + d.pos.value);
    let track_w = 4.0;
    let track = Rect::from_center_size(rect.center(), vec2(track_w, rect.height()));
    let def_y = oy + to_y(default_val.clamp(min, max));
    let fill = Rect::from_min_max(
        pos2(track.min.x, def_y.min(thumb_center.y).clamp(track.min.y, track.max.y)),
        pos2(track.max.x, def_y.max(thumb_center.y).clamp(track.min.y, track.max.y)),
    );
    let p = ui.painter();
    let tr = rad(track_w * 0.5);
    p.rect_filled(track, tr, t.s3);
    if fill.height() > 0.5 {
        p.rect_filled(fill, tr, t.ax);
    }
    let thumb_rect = Rect::from_center_size(thumb_center, f.size);
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 1.0);

    (changed, held, thumb_center)
}

pub fn sheet_bg(painter: &Painter, t: &Theme, rect: Rect, top_radius: f32, alpha: f32) {
    crate::glass::new_layer(painter.ctx());
    let corner = glass::rounded((rect.width(), rect.height()), top_radius);
    surface(painter, t, rect, corner, top_radius, MaterialKind::Thick, alpha, None, None);
}

pub fn toast_bg(painter: &Painter, t: &Theme, rect: Rect, alpha: f32) {
    crate::glass::new_layer(painter.ctx());
    let corner = glass::capsule((rect.width(), rect.height()));
    let r = rect.width().min(rect.height()) * 0.5;
    surface(painter, t, rect, corner, r, MaterialKind::Thick, alpha, None, None);
}
