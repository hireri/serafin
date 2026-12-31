use crate::gfx::{font_w, icon_scaled, rad, reduced_motion, text_w, trunc, Weight};
use crate::glass::{self, Spec};
use crate::phone::gesture::{haptic, Haptic};
use crate::phone::scroll;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
use std::cell::Cell;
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

fn rgba_lerp(a: [f32; 4], b: [f32; 4], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(
        byte(lerp(a[0], b[0], t)),
        byte(lerp(a[1], b[1], t)),
        byte(lerp(a[2], b[2], t)),
        byte(lerp(a[3], b[3], t)),
    )
}

fn effective_tuning(t: Tuning) -> Tuning {
    if reduced_motion() {
        Tuning::new(t.response.min(0.25), 1.0)
    } else {
        t
    }
}

fn exp_approach(value: &mut f32, target: f32, tau: f32, dt: f32) -> bool {
    if (*value - target).abs() < 0.002 {
        *value = target;
        return false;
    }
    let factor = 1.0 - (-dt / tau.max(1e-4)).exp();
    *value += (target - *value) * factor;
    if (*value - target).abs() < 0.002 {
        *value = target;
        return false;
    }
    true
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

    pub fn velocity(&self) -> Vec2 {
        vec2(self.x.velocity, self.y.velocity)
    }

    pub fn step(&mut self, target: Vec2, tuning: Tuning, dt: f32) -> bool {
        self.x.step(target.x, tuning, dt) | self.y.step(target.y, tuning, dt)
    }

    pub fn step_within(&mut self, target: Vec2, tuning: Tuning, dt: f32, precision: f32) -> bool {
        self.x.step_within(target.x, tuning, dt, precision) | self.y.step_within(target.y, tuning, dt, precision)
    }

    pub fn set(&mut self, value: Vec2) {
        *self = Self::new(value);
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SpringRect {
    pub center: Spring2d,
    pub size: Spring2d,
}

impl SpringRect {
    pub fn new(rect: Rect) -> Self {
        Self { center: Spring2d::new(rect.center().to_vec2()), size: Spring2d::new(rect.size()) }
    }

    pub fn rect(&self) -> Rect {
        Rect::from_center_size(self.center.value().to_pos2(), self.size.value().max(Vec2::splat(1.0)))
    }

    pub fn step_within(&mut self, target: Rect, pos_tuning: Tuning, size_tuning: Tuning, dt: f32, precision: f32) -> bool {
        self.center.step_within(target.center().to_vec2(), pos_tuning, dt, precision)
            | self.size.step_within(target.size(), size_tuning, dt, precision)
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

// ---------- Surface on_glass scoping & adaptive backdrop ----------

thread_local! {
    static ON_GLASS: Cell<u32> = const { Cell::new(0) };
}

pub fn is_on_glass() -> bool {
    ON_GLASS.with(|c| c.get() > 0)
}

pub fn with_on_glass<R>(on: bool, f: impl FnOnce() -> R) -> R {
    struct Guard(u32);
    impl Drop for Guard {
        fn drop(&mut self) {
            ON_GLASS.with(|c| c.set(self.0));
        }
    }
    let prev = ON_GLASS.with(|c| {
        let p = c.get();
        c.set(if on { p.saturating_add(1) } else { 0 });
        p
    });
    let _guard = Guard(prev);
    f()
}

pub struct SurfaceColors;

impl SurfaceColors {
    pub fn glass_fill(darkness: f32) -> Color32 {
        rgba_lerp([0.0, 0.0, 0.0, 0.085], [1.0, 1.0, 1.0, 0.13], darkness)
    }

    pub fn glass_strong_fill(darkness: f32) -> Color32 {
        rgba_lerp([0.0, 0.0, 0.0, 0.15], [1.0, 1.0, 1.0, 0.22], darkness)
    }

    pub fn glass_text(darkness: f32) -> Color32 {
        rgba_lerp([0.04, 0.04, 0.04, 1.0], [0.99, 0.99, 0.99, 1.0], darkness)
    }

    pub fn glass_secondary(darkness: f32) -> Color32 {
        rgba_lerp([0.0, 0.0, 0.0, 0.52], [1.0, 1.0, 1.0, 0.62], darkness)
    }

    pub fn glass_separator(darkness: f32) -> Color32 {
        rgba_lerp([0.0, 0.0, 0.0, 0.10], [1.0, 1.0, 1.0, 0.14], darkness)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Backdrop {
    pub darkness: f32,
    pub shadow_boost: f32,
}

impl Backdrop {
    pub fn apply(&self, spec: Spec, key: u64) -> Spec {
        let mul = spec.shadow_mul * (1.0 + self.shadow_boost);
        spec.dark(self.darkness).shadow_mul(mul).stat_key(key)
    }

    pub fn text(&self) -> Color32 {
        SurfaceColors::glass_text(self.darkness)
    }

    pub fn secondary(&self) -> Color32 {
        SurfaceColors::glass_secondary(self.darkness)
    }

    pub fn fill(&self) -> Color32 {
        SurfaceColors::glass_fill(self.darkness)
    }

    pub fn strong_fill(&self) -> Color32 {
        SurfaceColors::glass_strong_fill(self.darkness)
    }

    pub fn ink_theme(&self, base: &Theme) -> Theme {
        let d = self.darkness.clamp(0.0, 1.0);
        let base_d = base.dark as u8 as f32;
        if (d - base_d).abs() < 0.02 {
            return *base;
        }
        let k = (d - base_d).abs().clamp(0.0, 1.0);
        let glass_tf = rgba_lerp([0.0, 0.0, 0.0, 0.30], [1.0, 1.0, 1.0, 0.36], d);
        Theme {
            dark: d > 0.5,
            tx: base.tx.lerp_to_gamma(SurfaceColors::glass_text(d), k),
            tm: base.tm.lerp_to_gamma(SurfaceColors::glass_secondary(d), k),
            tf: base.tf.lerp_to_gamma(glass_tf, k),
            s2: base.s2.lerp_to_gamma(SurfaceColors::glass_fill(d), k),
            s3: base.s3.lerp_to_gamma(SurfaceColors::glass_strong_fill(d), k),
            ..*base
        }
    }

    /// Adapts neutral/monochrome ink (primary/secondary/faint text or icons) to the measured backdrop brightness,
    /// preserving chromatic accent colours (e.g. `t.ax`, status colours) and original alpha.
    pub fn adapt_ink(&self, base: &Theme, ink: Color32) -> Color32 {
        let [r, g, b, a] = ink.to_srgba_unmultiplied();
        if a == 0 {
            return ink;
        }
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        if max_c - min_c > 28 {
            return ink;
        }
        let base_d = base.dark as u8 as f32;
        let d = self.darkness.clamp(0.0, 1.0);
        if (d - base_d).abs() < 0.02 {
            return ink;
        }
        let lum = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
        let strength = if base.dark { lum } else { 1.0 - lum };
        let alpha_s = (a as f32 * strength.clamp(0.45, 1.0)).round().clamp(0.0, 255.0) as u8;
        let light_ink = Color32::from_rgba_unmultiplied(12, 12, 14, alpha_s);
        let dark_ink = Color32::from_rgba_unmultiplied(253, 253, 253, alpha_s);
        let target = light_ink.lerp_to_gamma(dark_ink, d);
        let k = (d - base_d).abs().clamp(0.0, 1.0);
        ink.lerp_to_gamma(target, k)
    }
}

#[derive(Clone, Copy, Debug)]
struct AdaptState {
    mean: f32,
    dev: f32,
    is_dark: bool,
    known: bool,
    /// Until when frames keep coming for the last brightness reading, which is measured now and then and arrives a frame or two late.
    settle: f64,
    born_frame: u64,
    dark: Spring,
    boost: Spring,
}

pub fn backdrop(ctx: &Context, id: Id, dark_theme: bool, adaptive: bool) -> Backdrop {
    let frame = ctx.cumulative_frame_nr();
    let frame_dt = dt(ctx);
    let key = id.with("adapt_backdrop");
    let measured = glass::stat(glass::id_key(id));
    let mut stat_changed = false;

    let mut a = ctx
        .data(|d| d.get_temp::<AdaptState>(key))
        .unwrap_or(AdaptState {
            mean: if dark_theme { 0.1 } else { 0.9 },
            dev: 0.0,
            is_dark: dark_theme,
            known: false,
            settle: 0.,
            born_frame: frame,
            dark: Spring::default(),
            boost: Spring::default(),
        });

    if let Some((mean, dev)) = measured {
        if !a.known {
            a.known = true;
            stat_changed = true;
            a.mean = mean;
            a.dev = dev;
            if adaptive {
                let (to_dark, to_light) = if dark_theme { (0.62, 0.78) } else { (0.30, 0.44) };
                if a.is_dark && a.mean > to_light {
                    a.is_dark = false;
                } else if !a.is_dark && a.mean < to_dark {
                    a.is_dark = true;
                }
                if frame <= a.born_frame + 4 {
                    a.dark = Spring::default();
                }
            }
        } else {
            stat_changed = (a.mean - mean).abs() > 0.012 || (a.dev - dev).abs() > 0.02;
            a.mean = mean;
            a.dev = dev;
        }
    }

    let now = ctx.input(|i| i.time);
    if stat_changed || ctx.input(|i| !i.raw.events.is_empty()) {
        a.settle = now + 0.35;
    }
    if now < a.settle {
        ctx.request_repaint_after(std::time::Duration::from_millis(110));
    }

    if !adaptive {
        a.is_dark = dark_theme;
    } else if a.known {
        let (to_dark, to_light) = if dark_theme { (0.62, 0.78) } else { (0.30, 0.44) };
        if a.is_dark && a.mean > to_light {
            a.is_dark = false;
        } else if !a.is_dark && a.mean < to_dark {
            a.is_dark = true;
        }
    }

    let mut moving = a.dark.step(a.is_dark as u32 as f32, Tuning::new(0.32, 1.0), frame_dt);
    moving |= a.boost.step((a.dev * 4.0).min(1.0), Tuning::new(0.40, 1.0), frame_dt);
    ctx.data_mut(|d| d.insert_temp(key, a));

    if moving || stat_changed {
        ctx.request_repaint();
    }

    Backdrop {
        darkness: a.dark.value.clamp(0.0, 1.0),
        shadow_boost: a.boost.value.clamp(0.0, 1.0),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn surface_adaptive(
    painter: &Painter,
    t: &Theme,
    id: Id,
    rect: Rect,
    corner: ((f32, f32), f32),
    radius: f32,
    kind: MaterialKind,
    alpha: f32,
    press: Option<&PressEffect>,
    tint: Option<(Color32, f32)>,
    adaptive: bool,
) -> Backdrop {
    let b = backdrop(painter.ctx(), id, t.dark, adaptive);
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 || !rect.is_positive() {
        return b;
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
        return b;
    }
    let mut spec = match kind {
        MaterialKind::Regular => Spec::regular(alpha),
        MaterialKind::Clear => Spec::clear(alpha),
        MaterialKind::Thick => Spec::thick(alpha),
    }
    .corner(corner);
    if let Some(p) = press {
        spec = p.apply(spec, b.darkness);
    }
    if let Some((c, follow)) = tint {
        spec = spec.tint(c, follow);
    }
    spec = b.apply(spec, glass::id_key(id));
    let fallback = match tint {
        Some((c, _)) => c,
        None => match kind {
            MaterialKind::Thick => t.s2.gamma_multiply(0.92),
            MaterialKind::Regular => t.s2.gamma_multiply(0.42),
            MaterialKind::Clear => t.s1.gamma_multiply(0.24),
        },
    };
    glass::glass(painter, rect, radius, fallback, t.edge(), spec);
    b
}

// ---------- PressEffect & Thumb motion ----------

/// How native glass answers a finger on a bar: the whole of it grows and lights up under the finger. Without glass a bar is
/// flat and stays still. Reads the pointer
/// itself, so it works for a bar whose touches go to the text field inside it. Draw the glass at `rect` with this as its
/// press, and the contents inside [`scaled`]. Any number of calls in a frame agree.
pub fn bar_press(ctx: &egui::Context, id: egui::Id, rect: Rect) -> PressEffect {
    let (key, pass) = (id.with("bar press"), ctx.cumulative_pass_nr());
    if let Some((_, pe)) = ctx.data(|d| d.get_temp::<(u64, PressEffect)>(key)).filter(|p| p.0 == pass) {
        return pe;
    }
    let (down, origin, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.interact_pos()));
    let held = glass::liquid_on() && down && origin.is_some_and(|o| rect.contains(o)) && !scroll::is_dragging(ctx);
    let dt = dt(ctx);
    let amount = spring(ctx, key.with("amount"), held as u8 as f32, Tuning::new(0.30, 0.74), dt);
    let glow = spring(ctx, key.with("glow"), held as u8 as f32, Tuning::new(if held { 0.16 } else { 0.5 }, 1.0), dt);
    // The light stays where the finger left as it fades.
    let mut at = ctx.data(|d| d.get_temp::<Pos2>(key.with("at"))).unwrap_or(rect.center());
    if let Some(p) = pos.filter(|_| held) {
        at = rect.clamp(p);
        ctx.data_mut(|d| d.insert_temp(key.with("at"), at));
    }
    let scale = if reduced_motion() { 1. } else { 1. + 0.04 * amount };
    let pe = PressEffect { rect: Rect::from_center_size(rect.center(), rect.size() * scale), scale, amount, hover: 0., bend: 0., glow: (glow > 0.01).then_some((at, glow)), drop: None };
    ctx.data_mut(|d| d.insert_temp(key, (pass, pe)));
    pe
}

/// What `add` paints, scaled about `center`: how a bar's contents grow with it.
pub fn scaled<R>(ui: &mut Ui, center: Pos2, scale: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layer = ui.layer_id();
    let start = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    let out = add(ui);
    if scale != 1. {
        let tf = egui::emath::TSTransform::new(center.to_vec2() * (1. - scale), scale);
        let end = ui.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            let end = list.next_idx();
            list.transform_range(start, end, tf);
            end
        });
        glass::transform_want(ui.ctx(), layer, start.0..end.0, tf);
    }
    out
}

/// The glass of a search field, pressed as [`bar_press`] says, with `add` drawing the icon and text on it.
pub fn search_bar<R>(ui: &mut Ui, t: &Theme, id: egui::Id, rect: Rect, add: impl FnOnce(&mut Ui, &Theme) -> R) -> R {
    split_bar(ui, t, id, rect, 0., add).0
}

/// [`search_bar`] with a round close button that parts from its right end like a drop, `split` of the way (0..1), and
/// merges back. `rect` is the two together; the second value is the button's rect.
pub fn split_bar<R>(ui: &mut Ui, t: &Theme, id: egui::Id, rect: Rect, split: f32, add: impl FnOnce(&mut Ui, &Theme) -> R) -> (R, Rect) {
    let h = rect.height();
    let body = rect.with_max_x(rect.max.x - split.max(0.) * (h + 10.));
    let button = Rect::from_center_size(pos2(rect.max.x - h * 0.5, rect.center().y), vec2(h, h));
    let mut pe = bar_press(ui.ctx(), id, body);
    let at = pe.rect;
    let mut glass_rect = at;
    if split > 0.001 {
        let b = bar_press(ui.ctx(), id.with("button"), button);
        let r = h * 0.5 * egui::lerp(0.8..=1.0, split.min(1.)) * b.scale;
        // The pull between the two exists only while they are close, as rust-glass's drops have it.
        let step = |a: f32, z: f32| smoothstep(a, z, split);
        let fuse = 22. * step(0., 0.25) * (1. - step(0.6, 1.));
        glass_rect = at.union(Rect::from_center_size(button.center(), vec2(r * 2., r * 2.)));
        pe.drop = Some((button.center(), r, fuse, at.max.x - glass_rect.min.x));
        pe.glow = b.glow.or(pe.glow);
    }
    if !glass::liquid_on() {
        let round = rad(rect.height() * 0.5);
        ui.painter().rect_filled(rect, round, t.s2);
        if ui.memory(|m| m.has_focus(id)) {
            crate::gfx::focus_edge(ui.painter(), rect, round, t);
        }
        return (add(ui, t), button);
    }
    let ink = surface_adaptive(ui.painter(), t, id.with("glass"), glass_rect, glass::capsule((at.width(), at.height())), at.height() * 0.5, MaterialKind::Regular, 1., Some(&pe), None, true).ink_theme(t);
    (scaled(ui, body.center(), pe.scale, |ui| add(ui, &ink)), button)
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
    /// See [`glass::Spec::drop`].
    pub drop: Option<(Pos2, f32, f32, f32)>,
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
            drop: None,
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
        spec.drop = self.drop;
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

#[derive(Clone, Copy, Debug)]
pub(crate) struct PillMotion {
    pub pos: Spring,
    lift_x: Spring,
    lift_y: Spring,
    material: Spring,
    chase: Spring,
    handover: f32,
    tap_lifted: bool,
    tap_from: f32,
    tap_target: f32,
    tap_lock: f32,
}

impl Default for PillMotion {
    fn default() -> Self {
        Self {
            pos: Spring::default(),
            lift_x: Spring::new(0.0),
            lift_y: Spring::new(0.0),
            material: Spring::new(0.0),
            chase: Spring::new(0.0),
            handover: 1.0,
            tap_lifted: false,
            tap_from: 0.0,
            tap_target: 0.0,
            tap_lock: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PillFrame {
    pub size: Vec2,
    pub base: Vec2,
    pub bend: f32,
    pub glass_k: f32,
    pub material: f32,
    pub lift_mag: f32,
}

impl PillMotion {
    pub fn start_tap(&mut self, target: f32) {
        self.tap_lifted = true;
        self.tap_from = self.pos.value;
        self.tap_target = target;
    }

    pub fn step(&mut self, ctx: &Context, target: f32, dragging: bool, held_drag: bool, rest: Vec2, lifted: Vec2) -> PillFrame {
        let reduce = reduced_motion();
        let frame_dt = dt(ctx);
        let follow = if dragging { Tuning::new(0.12, 0.94) } else { Tuning::new(0.36, 0.84) };

        let pos_moving = self.pos.step_within(target, effective_tuning(follow), frame_dt, POINTS);
        if held_drag {
            self.tap_lifted = false;
        } else if self.tap_lifted {
            let dist = (self.tap_target - self.tap_from).abs();
            let progress = if dist < 1.0 {
                1.0
            } else {
                (1.0 - (self.tap_target - self.pos.value).abs() / dist).clamp(0.0, 1.0)
            };
            if progress >= 0.92 || !pos_moving {
                self.tap_lifted = false;
            }
        }

        let is_lifted = held_drag || self.tap_lifted;
        let lift_target = is_lifted as u8 as f32;
        let lift_x_moving = self.lift_x.step(lift_target, effective_tuning(Tuning::new(0.40, 0.60)), frame_dt);
        let lift_y_moving = self.lift_y.step(lift_target, effective_tuning(Tuning::new(0.40, 0.70)), frame_dt);
        let material_moving = self.material.step(lift_target, effective_tuning(Tuning::new(0.20, 1.0)), frame_dt);
        let handover_moving = exp_approach(&mut self.handover, if is_lifted { 0.0 } else { 1.0 }, if is_lifted { 0.05 } else { 0.09 }, frame_dt);
        let tap_lock_moving = exp_approach(&mut self.tap_lock, if self.tap_lifted { 1.0 } else { 0.0 }, if self.tap_lifted { 0.04 } else { 0.08 }, frame_dt);

        let base_w = (rest.x + (lifted.x - rest.x) * self.lift_x.value).max(rest.x * 0.85);
        let base_h = (rest.y + (lifted.y - rest.y) * self.lift_y.value).max(rest.y * 0.85);
        let lift_mag = (0.5 * (self.lift_x.value + self.lift_y.value)).clamp(0.0, 1.0);

        let chase_tuning = effective_tuning(Tuning::new(0.42, 0.90));
        let stretch_scale = base_w.max(base_h) * 0.14 / (2.3 * 1000.0) * (0.2 + 0.8 * lift_mag);
        let rate = std::f32::consts::TAU / chase_tuning.response.max(0.01);
        let chase_precision = POINTS / (stretch_scale * rate).max(1e-6);
        let chase_moving = self.chase.step_within(self.pos.velocity, chase_tuning, frame_dt, chase_precision);

        let s = if reduce { 0.0 } else { 0.14 * ((self.chase.velocity / 1000.0) / 2.3).tanh() };
        let deform = lerp(s, s.abs(), self.tap_lock);
        let w = 1.0 + deform * (0.2 + 0.8 * lift_mag);
        let size = vec2(base_w * w, base_h / w);
        let bend = (self.pos.velocity / 1800.0).clamp(-0.35, 0.35);

        let material = self.material.value.clamp(0.0, 1.0);
        let presence = (1.0 - self.handover).clamp(0.0, 1.0);
        let glass_k = (material * presence).clamp(0.0, 1.0);

        let moving = pos_moving
            || lift_x_moving
            || lift_y_moving
            || material_moving
            || chase_moving
            || handover_moving
            || tap_lock_moving
            || self.tap_lifted
            || held_drag;
        if moving {
            ctx.request_repaint();
        }

        PillFrame {
            size,
            base: vec2(base_w, base_h),
            bend,
            glass_k,
            material,
            lift_mag,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct PillGrab {
    off: f32,
    origin_x: f32,
    on: bool,
    dragging: bool,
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
    let bd = surface_adaptive(
        ui.painter(),
        t,
        uid,
        body,
        corner,
        radius,
        kind,
        1.0,
        Some(&gel),
        tint.map(|c| (c.gamma_multiply(0.86), 0.0)),
        tint.is_none(),
    );
    let ink = if tint.is_none() { bd.adapt_ink(t, ink) } else { ink };
    icon_scaled(ui, icon_uri, body.center(), icon_size, gel.scale, ink);
    crate::gfx::hold_hint(&r, icon_uri);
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
    last_y: f32,
    on_track: bool,
    cancelled: bool,
}

pub fn switch(ui: &Ui, t: &Theme, id: impl Hash + Debug, hit_rect: Rect, right: f32, cy: f32, on: &mut bool) -> (bool, f32) {
    let ctx = ui.ctx().clone();
    let size = vec2(60.0, 27.0);
    let rest = vec2(36.0, 23.0);
    let lifted = vec2(52.0, 35.0);
    let track = Rect::from_min_size(pos2(right - size.x, cy - size.y * 0.5), size);
    scroll::keep(&ctx, track.expand(6.0));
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
    let mut held = raw_held || (was_held && any_down);
    let scroll_took = scroll::inert(&ctx) || scroll::is_dragging(&ctx) || scroll::axis(&ctx).is_some();
    let origin = if was_held || held {
        if held && !was_held {
            let o = press_origin.or(pointer).unwrap_or(track.center());
            sw.origin = o;
            sw.last_x = pointer.map_or(o.x, |p| p.x);
            sw.last_y = pointer.map_or(o.y, |p| p.y);
            sw.on_track = track.expand(8.0).contains(o);
            if !scroll_took {
                sw.cancelled = false;
            }
        } else if held {
            if let Some(p) = pointer {
                sw.last_x = p.x;
                sw.last_y = p.y;
            }
        }
        sw.origin
    } else {
        press_origin.or(pointer).unwrap_or(track.center())
    };
    let px = pointer.map_or(if was_held || held { sw.last_x } else { origin.x }, |p| p.x);
    let py = pointer.map_or(if was_held || held { sw.last_y } else { origin.y }, |p| p.y);
    let on_track = if was_held || held { sw.on_track } else { track.expand(8.0).contains(origin) };
    if scroll_took && (!on_track || scroll::inert(&ctx) || scroll::axis(&ctx) == Some(scroll::Axis::Vertical)) {
        sw.cancelled = true;
        held = false;
    }
    if !on_track && ((px - origin.x).abs() > 8.0 || (py - origin.y).abs() > 8.0) {
        sw.cancelled = true;
    }
    let released = (was_held && !any_down) || r.drag_stopped() || r.clicked() || tht_tap;
    let cancelled = sw.cancelled;
    sw.was_held = held;
    if !held && !any_down {
        sw.cancelled = false;
    }
    ctx.data_mut(|m| m.insert_temp(uid.with("sw_state"), sw));

    let dragged = drag_target_held(&ctx, uid, &r, held && on_track && !cancelled, ox, d.pos.value, x0, x1, 5.0);

    let before = *on;
    // A sideways drag is the thumb's own, so a locked axis alone cancels nothing; a slant that ends up mostly vertical is a scroll.
    let slanted = scroll::axis(&ctx).is_some() && (py - origin.y).abs() > (px - origin.x).abs();
    if released && !cancelled && !scroll::inert(&ctx) && !slanted {
        let moved = (px - origin.x).abs() > 4.0;
        if on_track && moved {
            // From the finger's travel, not the sprung thumb, which lags a quick slide.
            *on = if before { x1 } else { x0 } + (px - origin.x) > mid;
        } else if !moved {
            *on = !before;
        }
    }
    let changed = before != *on;
    if changed {
        haptic(Haptic::Notch);
        if d.lift.value < 0.3 {
            d.lift.value = 0.31;
        }
    }

    let home = if *on { x1 } else { x0 };
    let moved = held && (px - origin.x).abs() > 3.0;
    let target = dragged.filter(|_| on_track && moved).unwrap_or(home);
    let follow = if dragged.is_some() && on_track && moved {
        Tuning::new(0.14, 0.9)
    } else {
        Tuning::new(0.32, 0.80)
    };
    let raised = held && on_track && !cancelled;
    let f = d.step(&ctx, target, follow, raised, rest, lifted);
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

fn draw_segmented_thumb(p: &Painter, t: &Theme, thumb_rect: Rect, pf: &PillFrame, knob: Color32) {
    let r_thumb = thumb_rect.width().min(thumb_rect.height()) * 0.5;
    let flat_alpha = if glass::liquid_on() { (1.0 - pf.material).clamp(0.0, 1.0) } else { 1.0 };
    if flat_alpha > 0.01 {
        let shadow = thumb_rect.translate(vec2(0.0, 1.5)).expand(1.5);
        let sr = shadow.width().min(shadow.height()) * 0.5;
        p.rect_filled(shadow, rad(sr), Color32::from_black_alpha(if t.dark { 46 } else { 28 }).gamma_multiply(flat_alpha));
        p.rect_filled(thumb_rect, rad(r_thumb), knob.gamma_multiply(flat_alpha));
    }
    if pf.glass_k > 0.01 && glass::liquid_on() {
        let corner = if (pf.size.x - pf.base.x).abs() > 0.1 || (pf.size.y - pf.base.y).abs() > 0.1 {
            let ratio_k = ((thumb_rect.width().max(thumb_rect.height()) / thumb_rect.width().min(thumb_rect.height()).max(0.1)) - 1.0).clamp(0.0, 0.3) / 0.3;
            glass::stretched((pf.base.x, pf.base.y), (thumb_rect.width(), thumb_rect.height()), lerp(2.0, 2.18, ratio_k))
        } else {
            glass::capsule((thumb_rect.width(), thumb_rect.height()))
        };
        let spec = Spec::lens(pf.glass_k)
            .corner(corner)
            .dark(t.dark as u8 as f32)
            .bend(pf.bend)
            .refract_mul(pf.glass_k);
        glass::glass(p, thumb_rect, r_thumb, Color32::TRANSPARENT, Color32::TRANSPARENT, spec);
    }
}

pub fn segmented(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, opts: &[&str], sel: &mut usize) -> bool {
    const DRAG_SLOP: f32 = 8.0;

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

    let pill_id = uid.with("pill");
    let grab_id = uid.with("pill_grab");
    let mut pill: PillMotion = ctx.data(|m| m.get_temp(pill_id)).unwrap_or_default();
    if !pill.pos.started {
        pill.pos.set(cell(*sel).center().x - ox);
    }
    let (tht_held, tht_tap) = scroll::touch_hold_tap(ui, rect);
    // A vertical swipe is the page scrolling: egui still reports it as a drag of this control, so ignore it here.
    let scrolled = scroll::inert(&ctx) || scroll::axis(&ctx) == Some(scroll::Axis::Vertical);
    let held = !scrolled && (r.dragged() || r.is_pointer_button_down_on() || tht_held);
    let pointer = r.interact_pointer_pos().or_else(|| ctx.input(|i| i.pointer.latest_pos()));

    let mut grab: PillGrab = ctx.data(|m| m.get_temp(grab_id)).unwrap_or_default();
    let mut dragged = None;
    let mut is_dragging = false;
    let mut was_dragging = false;
    if let Some(p) = pointer.filter(|_| held) {
        if !grab.on {
            grab = PillGrab { off: 0.0, origin_x: p.x, on: true, dragging: false };
        }
        if !grab.dragging && (p.x - grab.origin_x).abs() > DRAG_SLOP {
            grab.dragging = true;
            grab.off = if (grab.origin_x - ox - pill.pos.value).abs() < cw * 0.5 {
                grab.origin_x - ox - pill.pos.value
            } else {
                0.0
            };
        }
        if grab.dragging {
            let x = p.x - ox - grab.off;
            let clamped = x.clamp(first, last);
            dragged = Some(clamped + rubber_band(x - clamped, 8.0));
        }
        is_dragging = grab.dragging;
    } else if grab.on {
        was_dragging = grab.dragging;
        grab.on = false;
        grab.dragging = false;
    }
    ctx.data_mut(|m| m.insert_temp(grab_id, grab));

    if !scrolled && (r.drag_stopped() || r.clicked() || tht_tap) {
        let px = pointer.map_or(pill.pos.value + ox, |p| p.x);
        *sel = if was_dragging { nearest(pill.pos.value) } else { nearest(px - ox) };
    }

    let changed = before != *sel;
    if changed {
        haptic(Haptic::Tick);
    }
    let home = cell(*sel).center().x - ox;
    if changed || (was_dragging && (pill.pos.value - home).abs() > 1.0) {
        pill.start_tap(home);
    }

    let target = dragged.unwrap_or(home);
    let inset = 3.0;
    let rest = vec2((cw - inset * 2.0).max(8.0), (rect.height() - inset * 2.0).max(8.0));
    let lifted = vec2(cw * 1.07 + 4.0, rect.height() * 1.34);
    let pf = pill.step(&ctx, target, dragged.is_some(), is_dragging, rest, lifted);
    ctx.data_mut(|m| m.insert_temp(pill_id, pill));

    let thumb_rect = Rect::from_center_size(pos2(ox + pill.pos.value, rect.center().y), pf.size);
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

    draw_segmented_thumb(p, t, thumb_rect, &pf, knob);

    let inside_clip = thumb_rect.intersect(clipping);
    if inside_clip.is_positive() {
        let sp = p.with_clip_rect(inside_clip);
        draw_labels(&sp, 1.0 + 0.15 * pf.lift_mag, Weight::Semi, t.tx);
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
    let held = scroll::slider_held(&r);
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

// ---------- PopupMorph & floating backgrounds ----------

#[derive(Clone, Copy, Debug)]
pub struct MorphFrame {
    pub rect: Rect,
    pub radius: f32,
    pub presence: f32,
    pub content_alpha: f32,
    pub content_offset: Vec2,
    pub live: bool,
    /// How far this page of a menu has taken over from the one before it, see [`hand_over`]; 1 where there was none.
    pub page: f32,
}

#[derive(Clone, Copy, Default)]
struct PopupMorphState {
    shape: SpringRect,
    t: Spring,
    live: bool,
    last_anchor: Pos2,
    page: Spring,
    /// The shape came from another popup, whose anchor says nothing about this one's.
    taken: bool,
}

/// The popup `from`, open right now, turns into `to`, which opens in its place: the same glass goes on to the new shape instead
/// of one drop shrinking away beside another growing. Call it in the frame `to` is opened.
pub fn hand_over(ctx: &Context, from: Id, to: Id) {
    let (old, new) = (from.with("popup_morph"), to.with("popup_morph"));
    let Some(s) = ctx.data(|d| d.get_temp::<PopupMorphState>(old)).filter(|s| s.live) else { return };
    ctx.data_mut(|d| {
        d.remove::<PopupMorphState>(old);
        d.insert_temp(new, PopupMorphState { page: Spring::new(0.0), taken: true, ..s });
    });
    ctx.request_repaint();
}

pub fn popup_morph(ctx: &Context, id: Id, open: bool, anchor: Rect, full: Rect, target_radius: f32) -> MorphFrame {
    let full = if full.is_positive() && full.is_finite() {
        full
    } else {
        Rect::from_min_size(Pos2::ZERO, Vec2::splat(32.0))
    };
    let anchor = if anchor.is_positive() && anchor.is_finite() {
        anchor
    } else {
        Rect::from_center_size(full.center(), Vec2::splat(32.0).min(full.size()))
    };
    let key = id.with("popup_morph");
    let mut s: PopupMorphState = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    if !open && !s.live {
        return MorphFrame {
            rect: anchor,
            radius: anchor.height() * 0.5,
            presence: 0.0,
            content_alpha: 0.0,
            content_offset: Vec2::ZERO,
            live: false,
            page: 1.0,
        };
    }
    if open && !s.live {
        s = PopupMorphState {
            shape: SpringRect::new(anchor),
            t: Spring::new(0.0),
            live: true,
            last_anchor: anchor.min,
            page: Spring::new(1.0),
            taken: false,
        };
    }

    if std::mem::take(&mut s.taken) {
        s.last_anchor = anchor.min;
    }
    let carried = anchor.min - s.last_anchor;
    s.last_anchor = anchor.min;
    s.shape.center.x.value += carried.x;
    s.shape.center.y.value += carried.y;

    let frame_dt = dt(ctx);
    let simple = reduced_motion() || !glass::liquid_on();
    if simple {
        s.shape = SpringRect::new(full);
        let moving = s.t.step(open as u32 as f32, Tuning::new(if reduced_motion() { 0.05 } else if open { 0.11 } else { 0.08 }, 1.0), frame_dt);
        if !open && (!moving || s.t.value < 0.01) {
            s.live = false;
            ctx.data_mut(|d| d.insert_temp(key, s));
            ctx.request_repaint();
            return MorphFrame {
                rect: full,
                radius: target_radius.min(full.height() * 0.5),
                presence: 0.0,
                content_alpha: 0.0,
                content_offset: Vec2::ZERO,
                live: false,
                page: 1.0,
            };
        }
        if moving {
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(key, s));
        let tv = s.t.value.clamp(0.0, 1.0);
        // Without glass it slides out of what it hangs from, down from one above it and up from one below, and back.
        let flat = !glass::liquid_on();
        let from = if anchor.center().y <= full.center().y { -1.0 } else { 1.0 };
        let slide = if flat && !reduced_motion() { vec2(0.0, from * 10.0 * (1.0 - tv)) } else { Vec2::ZERO };
        return MorphFrame {
            rect: full.translate(slide),
            radius: target_radius.min(full.height() * 0.5),
            presence: tv,
            // Faded with all that is in it, by [`crate::menu::surface`].
            content_alpha: if flat && crate::fade_gl::can(ctx) { 1.0 } else { tv },
            content_offset: slide,
            live: true,
            page: 1.0,
        };
    }

    let target = if open { full } else { anchor };
    let (pt, st) = if open {
        (Tuning::new(0.36, 0.80), Tuning::new(0.40, 0.72))
    } else {
        (Tuning::new(0.30, 0.95), Tuning::new(0.30, 0.95))
    };
    let mut moving = s.shape.step_within(target, pt, st, frame_dt, POINTS);
    moving |= s.t.step(open as u32 as f32, Tuning::new(if open { 0.30 } else { 0.24 }, 1.0), frame_dt);

    moving |= s.page.step(1.0, Tuning::new(0.26, 1.0), frame_dt);

    if !open && (!moving || s.t.value < 0.01) {
        s.live = false;
        ctx.data_mut(|d| d.insert_temp(key, s));
        ctx.request_repaint();
        return MorphFrame {
            rect: anchor,
            radius: anchor.height() * 0.5,
            presence: 0.0,
            content_alpha: 0.0,
            content_offset: Vec2::ZERO,
            live: false,
            page: 1.0,
        };
    }
    if moving {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(key, s));

    let tv = s.t.value.clamp(0.0, 1.0);
    let rect = s.shape.rect();
    let presence = smoothstep(0.0, 0.4, tv);
    let page = s.page.value.clamp(0.0, 1.0);
    let content_alpha = smoothstep(0.30, 0.85, tv) * smoothstep(0.30, 0.95, page);
    let radius = lerp(anchor.height() * 0.5, target_radius, tv).min(rect.height() * 0.5);
    let content_offset = (rect.center() - full.center()) * 0.6;
    MorphFrame {
        rect,
        radius,
        presence,
        content_alpha,
        content_offset,
        live: true,
        page,
    }
}

/// Positions a floating popover of `size` directly beneath `anchor`, right-aligned to `anchor.max.x`
/// and clamped cleanly inside `scr` with a 12px margin.
pub fn popover_anchor(scr: Rect, anchor: Rect, size: Vec2) -> Rect {
    let margin = 12.0;
    let max_x = (scr.max.x - margin - size.x).max(scr.min.x + margin);
    let x = if anchor.is_positive() && anchor.is_finite() {
        (anchor.max.x - size.x).clamp(scr.min.x + margin, max_x)
    } else {
        max_x
    };
    let max_y = (scr.max.y - margin - size.y).max(scr.min.y + margin);
    let y = if anchor.is_positive() && anchor.is_finite() {
        (anchor.max.y + 8.0).clamp(scr.min.y + margin, max_y)
    } else {
        (scr.min.y + 52.0).clamp(scr.min.y + margin, max_y)
    };
    Rect::from_min_size(pos2(x, y), size)
}

pub fn popover_bg(painter: &Painter, t: &Theme, rect: Rect, radius: f32, presence: f32) {
    crate::glass::new_layer(painter.ctx());
    let corner = glass::rounded((rect.width(), rect.height()), radius);
    surface(painter, t, rect, corner, radius, MaterialKind::Thick, presence, None, None);
}

pub fn tooltip_bg(painter: &Painter, t: &Theme, rect: Rect, radius: f32, alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 || !rect.is_positive() {
        return;
    }
    crate::glass::new_layer(painter.ctx());
    if !glass::liquid_on() {
        painter.rect_filled(rect, rad(radius), t.s2.gamma_multiply(alpha));
        painter.rect_stroke(rect, rad(radius), Stroke::new(1.0, t.edge().gamma_multiply(alpha)), egui::StrokeKind::Inside);
        return;
    }
    let corner = if radius >= rect.height() * 0.45 {
        glass::capsule((rect.width(), rect.height()))
    } else {
        glass::rounded((rect.width(), rect.height()), radius)
    };
    let spec = Spec::thick(alpha)
        .corner(corner)
        .dark(t.dark as u8 as f32)
        .shadow_mul(0.65);
    glass::glass(painter, rect, radius, t.s2.gamma_multiply(0.92), t.edge(), spec);
}

// ---------- Desktop-density liquid controls ----------

#[derive(Clone, Copy, Default)]
struct DesktopSwitchState {
    was_held: bool,
    origin_x: f32,
}

pub fn switch_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, right: f32, cy: f32, on: &mut bool) -> bool {
    let ctx = ui.ctx().clone();
    let size = vec2(44.0, 24.0);
    let rest = vec2(26.0, 20.0);
    let lifted = vec2(38.0, 28.0);
    let track = Rect::from_min_size(pos2(right - size.x, cy - size.y * 0.5), size);
    let uid = ui.scope_id().with(id);
    let r = ui.interact(track.expand(2.0), uid, Sense::click_and_drag());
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

    let (any_down, press_origin, latest_pos) = ctx.input(|i| (i.pointer.any_down(), i.pointer.press_origin(), i.pointer.latest_pos()));
    let pointer = r.interact_pointer_pos().or(latest_pos);
    let mut sw: DesktopSwitchState = ctx.data(|m| m.get_temp(uid.with("sw_desk"))).unwrap_or_default();
    let was_held = sw.was_held;
    let raw_held = r.dragged() || r.is_pointer_button_down_on();
    let held = raw_held || (was_held && any_down);
    if held && !was_held {
        sw.origin_x = press_origin.or(pointer).map_or(track.center().x, |p| p.x);
    }
    let released = (was_held && !any_down) || r.drag_stopped() || r.clicked();
    sw.was_held = held;
    ctx.data_mut(|m| m.insert_temp(uid.with("sw_desk"), sw));

    let px = pointer.map_or(sw.origin_x, |p| p.x);
    let dragged = drag_target_held(&ctx, uid, &r, held, ox, d.pos.value, x0, x1, 4.0);

    let before = *on;
    if released {
        let moved = (px - sw.origin_x).abs() > 4.0;
        *on = if moved { d.pos.value > mid } else { !before };
    }
    let changed = before != *on;
    if changed && d.lift.value < 0.3 {
        d.lift.value = 0.31;
    }

    let home = if *on { x1 } else { x0 };
    let moved = held && (px - sw.origin_x).abs() > 3.0;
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
    let off = if is_on_glass() {
        SurfaceColors::glass_strong_fill(t.dark as u8 as f32)
    } else {
        t.s3
    };
    p.rect_filled(track, tr, off);
    if prog > 0.001 {
        p.rect_filled(track, tr, t.ax.gamma_multiply(prog));
    }
    let thumb_rect = Rect::from_center_size(pos2(ox + d.pos.value, track.center().y), f.size);
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 0.85);

    changed
}

pub fn segmented_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, right: f32, cy: f32, opts: &[&str], sel: usize) -> usize {
    const DRAG_SLOP: f32 = 6.0;
    if opts.is_empty() {
        return 0;
    }
    let ctx = ui.ctx().clone();
    let n = opts.len();
    let mut out = sel.min(n - 1);

    let p = ui.painter();
    let ws: Vec<f32> = opts.iter().map(|o| text_w(p, o, font_w(13.0, Weight::Medium)) + 26.0).collect();
    let inset = 2.0;
    let total: f32 = ws.iter().sum::<f32>() + inset * 2.0;
    let rect = Rect::from_min_size(pos2(right - total, cy - 16.0), vec2(total, 32.0));

    let mut cells = Vec::with_capacity(n);
    let mut cx = rect.min.x + inset;
    for &w in &ws {
        cells.push(Rect::from_min_size(pos2(cx, rect.min.y), vec2(w, rect.height())));
        cx += w;
    }

    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click_and_drag());
    if r.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let ox = rect.min.x;
    let first = cells[0].center().x - ox;
    let last = cells[n - 1].center().x - ox;
    let nearest = |x: f32| {
        (0..n)
            .min_by(|a, b| {
                let da = (cells[*a].center().x - ox - x).abs();
                let db = (cells[*b].center().x - ox - x).abs();
                da.total_cmp(&db)
            })
            .unwrap_or(0)
    };

    let pill_id = uid.with("pill");
    let grab_id = uid.with("pill_grab");
    let mut pill: PillMotion = ctx.data(|m| m.get_temp(pill_id)).unwrap_or_default();
    if !pill.pos.started {
        pill.pos.set(cells[out].center().x - ox);
    }

    let held = r.dragged() || r.is_pointer_button_down_on();
    let pointer = r.interact_pointer_pos().or_else(|| if held { ctx.input(|i| i.pointer.latest_pos()) } else { None });
    let mut grab: PillGrab = ctx.data(|m| m.get_temp(grab_id)).unwrap_or_default();
    let mut dragged = None;
    let mut is_dragging = false;
    let mut was_dragging = false;
    if let Some(pt) = pointer.filter(|_| held) {
        if !grab.on {
            grab = PillGrab { off: 0.0, origin_x: pt.x, on: true, dragging: false };
        }
        let cur_w = ws[nearest(pill.pos.value)];
        if !grab.dragging && (pt.x - grab.origin_x).abs() > DRAG_SLOP {
            grab.dragging = true;
            grab.off = if (grab.origin_x - ox - pill.pos.value).abs() < cur_w * 0.5 {
                grab.origin_x - ox - pill.pos.value
            } else {
                0.0
            };
        }
        if grab.dragging {
            let x = pt.x - ox - grab.off;
            let clamped = x.clamp(first, last);
            dragged = Some(clamped + rubber_band(x - clamped, 6.0));
        }
        is_dragging = grab.dragging;
    } else if grab.on {
        was_dragging = grab.dragging;
        grab.on = false;
        grab.dragging = false;
    }
    ctx.data_mut(|m| m.insert_temp(grab_id, grab));

    let before = out;
    if r.drag_stopped() || r.clicked() {
        let px = pointer.map_or(pill.pos.value + ox, |pt| pt.x);
        out = if was_dragging {
            nearest(pill.pos.value)
        } else {
            cells.iter().position(|c| px >= c.min.x && px < c.max.x).unwrap_or_else(|| nearest(px - ox))
        };
    }

    let home = cells[out].center().x - ox;
    if out != before || (was_dragging && (pill.pos.value - home).abs() > 1.0) {
        pill.start_tap(home);
    }

    let target = dragged.unwrap_or(home);
    let hover_cell = nearest(target);
    let cell_w = spring(&ctx, uid.with("w"), ws[hover_cell], Tuning::SMOOTH, dt(&ctx));
    let rest = vec2((cell_w - 2.0).max(8.0), (rect.height() - inset * 2.0).max(8.0));
    let lifted = vec2(cell_w * 1.06 + 4.0, rect.height() * 1.30);
    let pf = pill.step(&ctx, target, dragged.is_some(), is_dragging, rest, lifted);
    ctx.data_mut(|m| m.insert_temp(pill_id, pill));

    let thumb_rect = Rect::from_center_size(pos2(ox + pill.pos.value, rect.center().y), pf.size);
    let knob = if t.dark { t.s3.lerp_to_gamma(Color32::WHITE, 0.16) } else { Color32::WHITE };
    let p = ui.painter();
    let track_r = rad(rect.height() * 0.5);
    let on_glass = is_on_glass();
    let track_fill = if on_glass { SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
    p.rect_filled(rect, track_r, track_fill);
    if !on_glass {
        p.rect_stroke(rect, track_r, Stroke::new(1.0, t.edge()), egui::StrokeKind::Inside);
    }

    let clipping = p.clip_rect();
    let draw_labels = |painter: &Painter, scale: f32, weight: Weight, color: Color32| {
        let font = font_w(13.0 * scale, weight);
        for (i, label) in opts.iter().enumerate() {
            let c = cells[i];
            let max_w = (c.width() - 8.0).max(0.0);
            if text_w(painter, label, font.clone()) <= max_w {
                painter.text(c.center(), Align2::CENTER_CENTER, *label, font.clone(), color);
            } else {
                trunc(painter, pos2(c.min.x + 4.0, c.center().y), max_w, label, font.clone(), color);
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

    draw_segmented_thumb(p, t, thumb_rect, &pf, knob);

    let inside_clip = thumb_rect.intersect(clipping);
    if inside_clip.is_positive() {
        let sp = p.with_clip_rect(inside_clip);
        draw_labels(&sp, 1.0 + 0.12 * pf.lift_mag, Weight::Semi, t.tx);
    }

    out
}

pub fn slider_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, v: &mut f32, min: f32, max: f32, step: f32) -> bool {
    let ctx = ui.ctx().clone();
    let hit = rect.expand2(vec2(0.0, ((28.0 - rect.height()) * 0.5).max(0.0)));
    let uid = ui.scope_id().with(id);
    let r = ui.interact(hit, uid, Sense::click_and_drag());
    if r.hovered() || r.is_pointer_button_down_on() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }

    let rest = vec2(26.0, 16.0);
    let lifted = vec2(36.0, 22.0);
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
            over = rubber_band(x - x.clamp(x0, x1), 8.0);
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
    let track_h = 5.0;
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), track_h));
    let fill = Rect::from_min_max(track.min, pos2(px.clamp(track.min.x + track_h, track.max.x), track.max.y));
    let p = ui.painter();
    let tr = rad(track_h * 0.5);
    let empty_c = if is_on_glass() { SurfaceColors::glass_strong_fill(t.dark as u8 as f32) } else { t.s3 };
    p.rect_filled(track, tr, empty_c);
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
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 0.85);

    changed
}

pub fn vslider_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, v: &mut f32, min: f32, max: f32, default_val: f32) -> (bool, bool, Pos2) {
    let ctx = ui.ctx().clone();
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click_and_drag());
    if r.hovered() || r.is_pointer_button_down_on() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }

    let rest = vec2(22.0, 14.0);
    let lifted = vec2(28.0, 22.0);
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
            over = rubber_band(y - y.clamp(y_top, y_bot), 8.0);
            let frac = ((y_bot - y) / (y_bot - y_top).max(1.0)).clamp(0.0, 1.0);
            *v = (min + span * frac).clamp(min, max);
        }
    } else {
        grab.on = false;
    }
    ctx.data_mut(|m| m.insert_temp(grab_id, grab));

    let changed = (*v - before).abs() > 1e-6;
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
    let empty_c = if is_on_glass() { SurfaceColors::glass_strong_fill(t.dark as u8 as f32) } else { t.s3 };
    p.rect_filled(track, tr, empty_c);
    if fill.height() > 0.5 {
        p.rect_filled(fill, tr, t.ax);
    }
    let thumb_rect = Rect::from_center_size(thumb_center, f.size);
    draw_thumb_lens(p, t, thumb_rect, &f, Color32::WHITE, 0.8);

    (changed, held, thumb_center)
}

#[allow(clippy::too_many_arguments)]
pub fn desktop_pill_button(
    ui: &Ui,
    t: &Theme,
    id: impl Hash + Debug,
    rect: Rect,
    label: &str,
    tint: Option<Color32>,
    ink: Color32,
    font_size: f32,
) -> Response {
    let on_glass = is_on_glass();
    if on_glass || !glass::liquid_on() {
        let fill = tint.unwrap_or_else(|| if on_glass { SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 });
        let radius = rect.width().min(rect.height()) * 0.5;
        let (r, gel) = plain_press_button(ui, t, id, rect, radius, fill, on_glass);
        ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, label, font_w(font_size * gel.scale, Weight::Semi), ink);
        return r;
    }
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let body = gel.rect;
    let corner = glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    surface_adaptive(
        ui.painter(),
        t,
        uid,
        body,
        corner,
        radius,
        MaterialKind::Regular,
        1.0,
        Some(&gel),
        tint.map(|c| (c.gamma_multiply(0.86), 0.0)),
        true,
    );
    ui.painter().text(body.center(), Align2::CENTER_CENTER, label, font_w(font_size * gel.scale, Weight::Semi), ink);
    r
}

#[allow(clippy::too_many_arguments)]
pub fn desktop_icon_button(
    ui: &Ui,
    t: &Theme,
    id: impl Hash + Debug,
    rect: Rect,
    icon_uri: &'static str,
    icon_size: f32,
    kind: MaterialKind,
    tint: Option<Color32>,
    ink: Color32,
    adaptive: bool,
) -> Response {
    let on_glass = is_on_glass();
    if on_glass || !glass::liquid_on() {
        let fill = tint.unwrap_or_else(|| if on_glass { SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 });
        let radius = rect.width().min(rect.height()) * 0.5;
        let (r, gel) = plain_press_button(ui, t, id, rect, radius, fill, on_glass);
        icon_scaled(ui, icon_uri, gel.rect.center(), icon_size, gel.scale, ink);
        return r;
    }
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let body = gel.rect;
    let corner = glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    let bd = surface_adaptive(
        ui.painter(),
        t,
        uid,
        body,
        corner,
        radius,
        kind,
        1.0,
        Some(&gel),
        tint.map(|c| (c.gamma_multiply(0.86), 0.0)),
        adaptive,
    );
    let ink = if adaptive && tint.is_none() { bd.adapt_ink(t, ink) } else { ink };
    icon_scaled(ui, icon_uri, body.center(), icon_size, gel.scale, ink);
    r
}

pub fn button_group_icons(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, items: &[(&'static str, f32, Color32, bool)]) -> Option<usize> {
    let n = items.len();
    if n == 0 || !rect.is_positive() {
        return None;
    }
    let uid = ui.scope_id().with(id);
    let cell_w = rect.width() / n as f32;
    let mut clicked = None;
    let mut bar = rect;
    let mut max_press: f32 = 0.0;
    let mut max_glow: Option<(Pos2, f32)> = None;
    let mut cells = Vec::with_capacity(n);

    for (i, &(uri, icon_size, color, enabled)) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.min.x + cell_w * i as f32, rect.min.y), vec2(cell_w, rect.height()));
        let res = ui.interact(r, uid.with(i), if enabled { Sense::click() } else { Sense::hover() });
        if enabled && res.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        crate::gfx::hold_hint(&res, items[i].0);
        if enabled && res.clicked() {
            clicked = Some(i);
        }
        let g = PressEffect::update(ui, &res, if enabled && ui.is_enabled() { 1.0 } else { 0.0 });
        max_press = max_press.max(g.amount.max(0.0));
        if g.amount.abs() > 0.001 {
            bar = bar.union(g.rect.shrink2(vec2(0.0, 1.0)));
        }
        if let Some(gl) = g.glow {
            if max_glow.is_none_or(|(_, s)| gl.1 > s) {
                max_glow = Some(gl);
            }
        }
        cells.push((g, r, uri, icon_size, color, enabled));
    }

    let p = ui.painter();
    let on_glass = is_on_glass();
    let bar_r = bar.width().min(bar.height()) * 0.5;
    let adapt_bd = if on_glass {
        p.rect_filled(bar, rad(bar_r), SurfaceColors::glass_fill(t.dark as u8 as f32));
        None
    } else if !glass::liquid_on() {
        p.rect_filled(bar, rad(bar_r), t.s2);
        p.rect_stroke(bar, rad(bar_r), Stroke::new(1.0, t.edge()), egui::StrokeKind::Inside);
        None
    } else {
        let b = backdrop(ui.ctx(), uid, t.dark, true);
        let mut spec = Spec::regular(1.0)
            .corner(glass::capsule((bar.width(), bar.height())))
            .bright(0.02 * max_press);
        if let Some((pos, s)) = max_glow {
            spec = spec.glow(pos, s * lerp(0.5, 0.25, b.darkness));
        }
        spec = b.apply(spec, glass::id_key(uid));
        glass::glass(p, bar, bar_r, t.s2.gamma_multiply(0.42), t.edge(), spec);
        Some(b)
    };

    for (g, r, uri, icon_size, color, enabled) in cells {
        if enabled && g.hover > 0.005 {
            let hr = r.shrink(3.0);
            let hfill = if let Some(b) = adapt_bd {
                SurfaceColors::glass_fill(b.darkness)
            } else if on_glass {
                SurfaceColors::glass_fill(t.dark as u8 as f32)
            } else {
                t.tx.gamma_multiply(0.07)
            };
            p.rect_filled(hr, rad(hr.width().min(hr.height()) * 0.5), hfill.gamma_multiply(0.8 * g.hover));
        }
        let ink = if let Some(b) = adapt_bd { b.adapt_ink(t, color) } else { color };
        let ink = if enabled { ink } else { ink.gamma_multiply(0.35) };
        icon_scaled(ui, uri, g.rect.center(), icon_size, g.scale, ink);
    }

    clicked
}

pub fn stepper_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, label: &str, can_dec: bool, can_inc: bool) -> i32 {
    let uid = ui.scope_id().with(id);
    let btn_w = rect.height().clamp(26.0, rect.width() * 0.35);
    let left_r = Rect::from_min_size(rect.min, vec2(btn_w, rect.height()));
    let right_r = Rect::from_min_size(pos2(rect.max.x - btn_w, rect.min.y), vec2(btn_w, rect.height()));

    let a = ui.interact(left_r, uid.with(0), if can_dec { Sense::click() } else { Sense::hover() });
    let b = ui.interact(right_r, uid.with(1), if can_inc { Sense::click() } else { Sense::hover() });
    if (can_dec && a.hovered()) || (can_inc && b.hovered()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let ga = PressEffect::update(ui, &a, if can_dec && ui.is_enabled() { 1.0 } else { 0.0 });
    let gb = PressEffect::update(ui, &b, if can_inc && ui.is_enabled() { 1.0 } else { 0.0 });

    let mut bar = rect;
    for g in [&ga, &gb] {
        if g.amount.abs() > 0.001 {
            bar = bar.union(g.rect);
        }
    }

    let p = ui.painter();
    let on_glass = is_on_glass();
    let bar_r = bar.width().min(bar.height()) * 0.5;
    let text_col = if on_glass {
        p.rect_filled(bar, rad(bar_r), SurfaceColors::glass_fill(t.dark as u8 as f32));
        t.tx
    } else if !glass::liquid_on() {
        p.rect_filled(bar, rad(bar_r), t.s1);
        p.rect_stroke(bar, rad(bar_r), Stroke::new(1.0, t.edge()), egui::StrokeKind::Inside);
        t.tx
    } else {
        let bd = backdrop(ui.ctx(), uid, t.dark, true);
        let mut spec = Spec::regular(1.0)
            .corner(glass::capsule((bar.width(), bar.height())))
            .bright(0.02 * ga.amount.max(gb.amount).max(0.0));
        if let Some((pos, s)) = ga.glow.into_iter().chain(gb.glow).max_by(|x, y| x.1.total_cmp(&y.1)) {
            spec = spec.glow(pos, s * lerp(0.5, 0.25, bd.darkness));
        }
        spec = bd.apply(spec, glass::id_key(uid));
        glass::glass(p, bar, bar_r, t.s2.gamma_multiply(0.42), t.edge(), spec);
        bd.text()
    };

    for (g, r, enabled) in [(&ga, left_r, can_dec), (&gb, right_r, can_inc)] {
        if enabled && g.hover > 0.005 {
            let hr = r.shrink(3.0);
            let hfill = if on_glass {
                SurfaceColors::glass_fill(t.dark as u8 as f32)
            } else {
                t.tx.gamma_multiply(0.07)
            };
            p.rect_filled(hr, rad(hr.width().min(hr.height()) * 0.5), hfill.gamma_multiply(0.8 * g.hover));
        }
    }

    let dec_c = if can_dec { text_col } else { text_col.gamma_multiply(0.35) };
    let inc_c = if can_inc { text_col } else { text_col.gamma_multiply(0.35) };
    let lc = ga.rect.center();
    let rc = gb.rect.center();
    p.line_segment([lc - vec2(4.5 * ga.scale, 0.0), lc + vec2(4.5 * ga.scale, 0.0)], Stroke::new(1.7, dec_c));
    p.line_segment([rc - vec2(4.5 * gb.scale, 0.0), rc + vec2(4.5 * gb.scale, 0.0)], Stroke::new(1.7, inc_c));
    p.line_segment([rc - vec2(0.0, 4.5 * gb.scale), rc + vec2(0.0, 4.5 * gb.scale)], Stroke::new(1.7, inc_c));
    p.text(rect.center(), Align2::CENTER_CENTER, label, font_w(13.0, Weight::Medium), text_col);

    if can_dec && a.clicked() {
        -1
    } else if can_inc && b.clicked() {
        1
    } else {
        0
    }
}

pub fn picker_pill_desktop(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, text: &str) -> Response {
    let on_glass = is_on_glass();
    let (r, gel, text_col, chev_col) = if on_glass || !glass::liquid_on() {
        let fill = if on_glass { SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
        let radius = rect.width().min(rect.height()) * 0.5;
        let (r, gel) = plain_press_button(ui, t, id, rect, radius, fill, on_glass);
        (r, gel, t.tx, t.tm)
    } else {
        let uid = ui.scope_id().with(id);
        let r = ui.interact(rect, uid, Sense::click());
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
        let body = gel.rect;
        let corner = glass::capsule((body.width(), body.height()));
        let radius = body.width().min(body.height()) * 0.5;
        let b = surface_adaptive(ui.painter(), t, uid, body, corner, radius, MaterialKind::Regular, 1.0, Some(&gel), None, true);
        (r, gel, b.text(), b.secondary())
    };

    let body = gel.rect;
    let p = ui.painter();
    trunc(p, pos2(body.min.x + 14.0, body.center().y), (body.width() - 42.0).max(0.0), text, font_w(13.0 * gel.scale, Weight::Medium), text_col);
    let c = pos2(body.max.x - 16.0, body.center().y);
    let s = Stroke::new(1.8, chev_col);
    p.line_segment([c + vec2(-4.0, -2.0) * gel.scale, c + vec2(0.0, 2.0) * gel.scale], s);
    p.line_segment([c + vec2(0.0, 2.0) * gel.scale, c + vec2(4.0, -2.0) * gel.scale], s);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_popup_slides_away_from_its_button() {
        if glass::liquid_on() || reduced_motion() {
            return;
        }
        let full = Rect::from_min_size(pos2(100., 200.), vec2(200., 100.));
        for (y, down) in [(170., true), (310., false)] {
            let button = Rect::from_min_size(pos2(100., y), vec2(30., 20.));
            let m = popup_morph(&Context::default(), Id::unique(("popup", down)), true, button, full, 14.);
            assert!(m.live && m.rect.min.y != full.min.y);
            assert_eq!(m.rect.min.y < full.min.y, down);
        }
    }
}
