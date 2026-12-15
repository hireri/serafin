//! Phone UI: the floating glass tab bar ported from rust-glass's `TabBar`. The selection is a thumb that swells under
//! the finger, lifts into a clear blob while dragged, stretches with acceleration and snaps to the nearest tab.
//! Geometry and motion follow rust-glass: pitch 77, pill 86x54, lifted blob 112x77, rubber band 10.

use super::liquid::{dt, rubber_band, spring, Thumb, ThumbFlex, ThumbFrame, Tuning};
use crate::gfx::{rad, Weight};
use crate::theme::{mix as cmix, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Pos2, Rect, Sense, Ui};

const PITCH: f32 = 100.;
const PILL: egui::Vec2 = vec2(105., 56.);
const PAD: f32 = 4.;
const BLOB: egui::Vec2 = vec2(132., 80.);

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Debug, Default)]
struct Grab {
    off: f32,
    on: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_p(painter: &egui::Painter, tabs: &[(&'static str, &str)], i: usize, x: f32, cy: f32, color: Color32, k: f32) {
    let size = vec2(23. * k, 23. * k);
    if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(tabs[i].0).fit_to_exact_size(size).load_for_size(painter.ctx(), size) {
        painter.image(texture.id, Rect::from_center_size(pos2(x, cy - 7.5 * k), size), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), color);
    }
    painter.text(pos2(x, cy + 14.5 * k), Align2::CENTER_CENTER, tabs[i].1, crate::gfx::font_w(10.5 * k, Weight::Semi), color);
}

/// Set by the glass lab to hold the thumb lifted without a pointer.
pub(crate) static FORCE_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const GAP: f32 = 10.;

/// A tab bar of `n` tabs and the separate search circle beside it, centered together on `center`.
/// Returns `(bar center, search circle rect)`.
pub(crate) fn layout(center: Pos2, n: usize) -> (Pos2, Rect) {
    let bar_w = PITCH * (n.max(1) - 1) as f32 + PILL.x + PAD * 2.;
    let h = PILL.y + PAD * 2.;
    let left = center.x - (bar_w + GAP + h) * 0.5;
    (pos2(left + bar_w * 0.5, center.y), Rect::from_min_size(pos2(left + bar_w + GAP, center.y - h * 0.5), vec2(h, h)))
}

/// Shows the bar centered on `center`. `tabs` is `(icon uri, label)`. `alpha` fades the whole element as it gives way to
/// the collapsed circle or the search field. Returns `true` when the selection changed.
pub(crate) fn show(ui: &mut Ui, t: &Theme, center: Pos2, id: Id, tabs: &[(&'static str, &str)], selected: &mut usize, interactive: bool, alpha: f32) -> bool {
    let ctx = ui.ctx().clone();
    let reduce = crate::gfx::reduced_motion();
    let frame_dt = dt(&ctx);
    let n = tabs.len().max(1);
    let size = vec2(PITCH * (n - 1) as f32, 0.) + PILL + egui::Vec2::splat(PAD * 2.);
    let bar = Rect::from_center_size(center, size);
    let ox = bar.min.x;
    let at = |i: usize| PAD + PILL.x * 0.5 + PITCH * i as f32;
    let nearest = |x: f32| (((x - at(0)) / PITCH).round().max(0.) as usize).min(n - 1);
    let alpha = alpha.clamp(0., 1.);
    let interactive = interactive && alpha > 0.5;

    *selected = (*selected).min(n - 1);
    let before = *selected;

    let mut d: Thumb = ctx.data_mut(|m| m.get_temp(id.with("thumb")).unwrap_or_default());
    let mut held = false;
    let mut dragged = None;
    if interactive {
        let r = ui.interact(bar, id, Sense::click_and_drag());
        if r.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            r.request_focus();
        }
        held = r.is_pointer_button_down_on();
        let pointer = r.interact_pointer_pos();
        let mut grab: Grab = ctx.data_mut(|m| m.get_temp(id.with("grab")).unwrap_or_default());
        if let Some(p) = pointer.filter(|_| held) {
            if !grab.on {
                grab = Grab { off: 0., on: true };
                if (p.x - ox - d.pos.value).abs() < 25. {
                    grab.off = p.x - ox - d.pos.value;
                }
            }
            let x = p.x - ox - grab.off;
            let (lo, hi) = (at(0), at(n - 1));
            dragged = Some(x.clamp(lo, hi) + rubber_band(x - x.clamp(lo, hi), 10.));
        } else if grab.on {
            grab.on = false;
        }
        ctx.data_mut(|m| m.insert_temp(id.with("grab"), grab));
        if r.drag_stopped() || r.clicked() {
            let p = pointer.map_or(d.pos.value, |p| p.x - ox);
            let moved = ctx.input(|i| i.pointer.press_origin()).is_some_and(|o| (p + ox - o.x).abs() > 4.);
            *selected = if moved { nearest(d.pos.value) } else { nearest(p) };
        }
        if r.has_focus() {
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                *selected = (*selected + 1).min(n - 1);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                *selected = (*selected).saturating_sub(1);
            }
        }
    }

    let changed = before != *selected;
    if changed && d.lift.value < 0.3 {
        d.lift.value = 0.31;
    }
    let target = dragged.unwrap_or(at(*selected));
    let follow = if dragged.is_some() { Tuning::new(0.12, 0.94) } else { Tuning::new(0.30, 0.90) };
    let held = held || FORCE_HELD.load(std::sync::atomic::Ordering::Relaxed);
    let f: ThumbFrame = d.step_flex(&ctx, target, follow, held, PILL, BLOB, ThumbFlex::BLOB.liquid(0.5));
    ctx.data_mut(|m| m.insert_temp(id.with("thumb"), d));
    if !f.at_rest {
        ctx.request_repaint();
    }
    let lift = f.lift.clamp(0., 1.);

    let press = spring(&ctx, id.with("press"), held as u8 as f32, Tuning::new(0.30, 0.74), frame_dt);
    let (sx, sy) = if reduce { (1., 1.) } else { (1. + 0.040 * press, 1. + 0.030 * press) };
    let body = Rect::from_center_size(bar.center(), bar.size() * vec2(sx, sy));
    let to_x = |x: f32| bar.center().x + (x - size.x * 0.5) * sx;
    let drop = Rect::from_center_size(pos2(to_x(d.pos.value), center.y), f.size);
    let drop_r = rad(f.size.y.min(f.size.x) * 0.5);
    let drop_corner = crate::glass::stretched((f.base.x, f.base.y), (f.size.x, f.size.y), lerp(2.18, 2.3, lift));

    // Light under the finger, which stays where it was when let go and fades there (tab_bar.rs).
    let glow = spring(&ctx, id.with("glow"), held as u8 as f32, if held { Tuning::new(0.16, 1.0) } else { Tuning::new(0.5, 1.0) }, frame_dt);
    let mut glow_at: egui::Vec2 = ctx.data(|m| m.get_temp(id.with("glow at"))).unwrap_or_default();
    if held {
        if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
            glow_at = vec2(p.x.clamp(body.min.x, body.max.x), p.y.clamp(body.min.y, body.max.y)) - center.to_vec2();
            ctx.data_mut(|m| m.insert_temp(id.with("glow at"), glow_at));
        }
    }
    let glow_at = center + glow_at;

    // 0 for light glass, 1 for dark glass. rust-glass measures the backdrop's mean luminance; here the app's theme
    // appearance stands in for that measurement.
    let darkness = t.dark as u8 as f32;
    let p = ui.painter().clone();
    let bar_corner = crate::glass::capsule((body.width(), body.height()));
    let bar_spec = crate::glass::Spec::regular(alpha)
        .corner(bar_corner)
        .dark(darkness)
        .bright(0.03 * press)
        .glow(glow_at, glow * lerp(0.5, 0.2, darkness));
    crate::glass::glass(&p, body, body.size().y * 0.5, t.s2.gamma_multiply(0.22), t.edge(), bar_spec);

    // The selection at rest is a flat shade of the bar, as on iOS 27 (tab_bar.rs): slightly darker on light glass,
    // much darker on dark glass, under the labels.
    let pill = Color32::from_black_alpha((lerp(0.09, 0.50, darkness) * 255.) as u8);
    p.rect_filled(drop, drop_r, pill.gamma_multiply((1. - lift * 1.5).max(0.) * alpha));
    let veil = crate::glass::DEFAULT_GLASS_TINT * 0.75;
    let milk = cmix(Color32::from_gray(255), Color32::from_gray(77), darkness);
    p.rect_filled(drop, drop_r, milk.gamma_multiply(0.85 * veil * lift * alpha));

    let text_c = cmix(Color32::from_gray(10), Color32::from_gray(252), darkness).gamma_multiply(alpha);
    let clipping = p.clip_rect();
    let liquid = crate::glass::liquid_on();
    let use_stencil = lift > 0.02 && crate::glass::has_stencil();

    // Labels outside the blob are painted before the lens, labels inside it after, as in tab_bar.rs: labels under the
    // lens would otherwise sit in its backdrop and be refracted into a bright haze.
    if use_stencil {
        crate::glass::mask_begin(&p, drop, drop_corner, false);
        let sp = p.with_clip_rect(body.intersect(clipping));
        for i in 0..n {
            draw_tab_p(&sp, tabs, i, to_x(at(i)), center.y, text_c, 1.0);
        }
        crate::glass::mask_end(&p, body);
    } else if lift > 0.02 {
        for side in [Rect::from_min_max(pos2(bar.min.x, bar.min.y), pos2(drop.min.x, bar.max.y)), Rect::from_min_max(pos2(drop.max.x, bar.min.y), pos2(bar.max.x, bar.max.y))] {
            let cl = side.intersect(clipping);
            if !cl.is_positive() {
                continue;
            }
            let sp = p.with_clip_rect(cl);
            for i in 0..n {
                draw_tab_p(&sp, tabs, i, to_x(at(i)), center.y, text_c, 1.0);
            }
        }
    } else {
        let sp = p.with_clip_rect(body.intersect(clipping));
        for i in 0..n {
            draw_tab_p(&sp, tabs, i, to_x(at(i)), center.y, text_c, 1.0);
        }
    }

    if lift > 0.02 && liquid {
        let m = crate::glass::Spec::blob(lift * alpha)
            .corner(drop_corner)
            .dark(darkness)
            .bend(f.bend)
            .glow(glow_at, glow * lerp(0.45, 0.12, darkness));
        crate::glass::glass(&p, drop, drop.size().y.min(drop.size().x) * 0.5, Color32::TRANSPARENT, Color32::TRANSPARENT, m);
    }

    if lift > 0.02 {
        // The labels the blob covers follow its scale, drawn over the lens in accent ink (tab_bar.rs).
        if use_stencil {
            crate::glass::mask_resume(&p, drop, true);
        }
        let k = 1. + 0.18 * lift;
        let sp = p.with_clip_rect(drop.intersect(clipping));
        for i in 0..n {
            let x = to_x(at(i));
            if x + PILL.x * 0.5 > drop.min.x && x - PILL.x * 0.5 < drop.max.x {
                draw_tab_p(&sp, tabs, i, x, center.y, text_c, k);
            }
        }
        if use_stencil {
            crate::glass::mask_end(&p, drop);
        }
        // Second glass pass (`Material::BLOB_LABELS`) bends the labels inside the bar area (tab_bar.rs).
        if liquid {
            let warp = crate::glass::Spec::blob_labels(lift * alpha)
                .corner(drop_corner)
                .dark(darkness)
                .bend(f.bend)
                .mask(body.expand(-3.5), 6.0);
            crate::glass::glass(&p, drop, drop.size().y.min(drop.size().x) * 0.5, Color32::TRANSPARENT, Color32::TRANSPARENT, warp);
        }
    }
    changed
}

/// The search bubble: a glass circle at rest, growing into the search bar. `rest` is 1 on the circle and 0 on the bar
/// (the rust-glass press swell and press light belong to the circle). The icon sits at the bubble's left end. Returns
/// `true` when tapped.
pub(crate) fn search_bubble(ui: &mut Ui, t: &Theme, r: Rect, id: Id, interactive: bool, rest: f32, alpha: f32) -> bool {
    let ctx = ui.ctx().clone();
    let frame_dt = dt(&ctx);
    let resp = interactive.then(|| ui.interact(r, id, Sense::click()));
    let held = resp.as_ref().is_some_and(|r| r.is_pointer_button_down_on());
    let press = spring(&ctx, id.with("press"), held as u8 as f32, Tuning::new(0.30, 0.74), frame_dt);
    let k = if crate::gfx::reduced_motion() { 0. } else { rest };
    let (sx, sy) = (1. + 0.040 * press * k, 1. + 0.030 * press * k);
    let body = Rect::from_center_size(r.center(), r.size() * vec2(sx, sy));
    let darkness = t.dark as u8 as f32;
    let glow = spring(&ctx, id.with("glow"), held as u8 as f32, if held { Tuning::new(0.16, 1.0) } else { Tuning::new(0.5, 1.0) }, frame_dt);
    let mut glow_at: egui::Vec2 = ctx.data(|m| m.get_temp(id.with("glow at"))).unwrap_or_default();
    if held {
        if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
            glow_at = vec2(p.x.clamp(body.min.x, body.max.x), p.y.clamp(body.min.y, body.max.y)) - body.center().to_vec2();
            ctx.data_mut(|m| m.insert_temp(id.with("glow at"), glow_at));
        }
    }
    let p = ui.painter().clone();
    let spec = crate::glass::Spec::regular(alpha)
        .corner(crate::glass::capsule((body.width(), body.height())))
        .dark(darkness)
        .bright(0.03 * press * k)
        .glow(body.center() + glow_at, glow * k * lerp(0.5, 0.2, darkness));
    crate::glass::glass(&p, body, body.height() * 0.5, t.s2.gamma_multiply(0.22), t.edge(), spec);
    let ink = cmix(Color32::from_gray(10), Color32::from_gray(252), darkness).gamma_multiply(if rest > 0.5 { 0.72 } else { 1. } * alpha);
    let size = vec2(24., 24.);
    if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(icon!("search")).fit_to_exact_size(size).load_for_size(&ctx, size) {
        p.image(texture.id, Rect::from_center_size(pos2(r.min.x + r.height() * 0.5, r.center().y), size), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), ink);
    }
    resp.is_some_and(|r| r.clicked())
}