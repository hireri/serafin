//! Phone UI: the floating glass tab bar ported from rust-glass's `TabBar`. The selection is a thumb that swells under
//! the finger, lifts into a clear blob while dragged, stretches with acceleration and snaps to the nearest tab.
//! Size and motion follow rust-glass: pitch 77, pill 86x54, lifted blob 112x77, rubber band 10.

use super::liquid::{dt, rubber_band, spring, PillMotion, Tuning};
use crate::gfx::{rad, Weight};
use crate::theme::{mix as cmix, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Pos2, Rect, Sense, Ui};

const PITCH: f32 = 77.;
const PILL: egui::Vec2 = vec2(86., 54.);
const PAD: f32 = 4.;
const DRAG_SLOP: f32 = 8.0;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn adaptive_accent(t: &Theme, bd: super::liquid::Backdrop) -> Color32 {
    let k = (bd.darkness - (t.dark as u8 as f32)).abs().clamp(0.0, 1.0);
    if k < 0.02 {
        return t.ax;
    }
    let (l, a, b) = crate::theme::oklab([t.ax.r(), t.ax.g(), t.ax.b()]);
    let target_l = if t.dark { l.min(0.50) } else { l.max(0.76) };
    crate::theme::oklab_to_srgb(lerp(l, target_l, k), a, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabBarAction {
    None,
    Select(usize),
    Expand,
}

#[derive(Clone, Copy, Debug, Default)]
struct Grab {
    off: f32,
    origin_x: f32,
    on: bool,
    dragging: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_icon(painter: &egui::Painter, icon_uri: &'static str, center: Pos2, size: egui::Vec2, color: Color32) {
    if color.a() == 0 {
        return;
    }
    if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(icon_uri).fit_to_exact_size(size).load_for_size(painter.ctx(), size) {
        painter.image(texture.id, Rect::from_center_size(center, size), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), color);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_p(
    painter: &egui::Painter,
    tabs: &[(&str, &'static str, &'static str)],
    i: usize,
    filled: bool,
    outline_mix: f32,
    x: f32,
    cy: f32,
    color: Color32,
    k: f32,
    scale_h: f32,
    icon_px: f32,
    icon_scale: f32,
    icon_y_t: f32,
    label_a: f32,
) {
    let no_label = tabs[i].0.is_empty();
    let size = vec2(icon_px * scale_h * k * icon_scale, icon_px * scale_h * k * icon_scale);
    let iy = if no_label { cy } else { lerp(cy - 6.5 * scale_h * k, cy, icon_y_t) };
    if filled && outline_mix > 0.01 && tabs[i].2 != tabs[i].1 {
        let t = outline_mix.clamp(0.0, 1.0);
        if t < 0.99 {
            draw_icon(painter, tabs[i].2, pos2(x, iy), size, color.gamma_multiply(1.0 - t));
        }
        draw_icon(painter, tabs[i].1, pos2(x, iy), size, color.gamma_multiply(t));
    } else {
        let icon_uri = if filled { tabs[i].2 } else { tabs[i].1 };
        draw_icon(painter, icon_uri, pos2(x, iy), size, color);
    }
    if !no_label && label_a > 0.01 {
        painter.text(
            pos2(x, cy + 15. * scale_h * k),
            Align2::CENTER_CENTER,
            tabs[i].0,
            crate::gfx::font_w(10. * scale_h * k, Weight::Semi),
            color.gamma_multiply(label_a),
        );
    }
}

/// Set by the glass lab to hold the thumb lifted without a pointer.
pub(crate) static FORCE_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const GAP: f32 = 10.;

/// rust-glass's width for a bar of `n` tabs.
pub(crate) fn bar_width(n: usize) -> f32 {
    PITCH * (n.max(1) - 1) as f32 + PILL.x + PAD * 2.
}

/// A tab bar of `n` tabs and the separate search circle beside it, centered together on `center`.
/// Returns `(bar rect, search circle rect)`.
pub(crate) fn layout(center: Pos2, n: usize) -> (Rect, Rect) {
    let bar_w = bar_width(n);
    let h = PILL.y + PAD * 2.;
    let left = center.x - (bar_w + GAP + h) * 0.5;
    (
        Rect::from_min_size(pos2(left, center.y - h * 0.5), vec2(bar_w, h)),
        Rect::from_min_size(pos2(left + bar_w + GAP, center.y - h * 0.5), vec2(h, h)),
    )
}

/// Shows the tab bar inside `bar`, morphing continuously into a collapsed circle as `collapse` goes `0 → 1`.
/// `expanded_w` is the bar's full uncollapsed width so tab slots stay anchored while morphing. `search_k` blends the
/// active icon to its search-focused outline state. `tabs` is `(label, outline_icon, filled_icon)`. A bar taller than it is
/// wide stands upright: the tabs run down it, and the selection moves and stretches along it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &mut Ui,
    t: &Theme,
    bar: Rect,
    expanded_w: f32,
    id: Id,
    tabs: &[(&str, &'static str, &'static str)],
    selected: &mut usize,
    collapse: f32,
    search_k: f32,
    interactive: bool,
    alpha: f32,
) -> TabBarAction {
    let ctx = ui.ctx().clone();
    let reduce = crate::gfx::reduced_motion();
    let frame_dt = dt(&ctx);
    let n = tabs.len().max(1);
    let collapse_geo = collapse;
    let collapse = collapse.clamp(0.0, 1.0);
    let search_k = search_k.clamp(0., 1.);
    let alpha = alpha.clamp(0., 1.);
    let upright = bar.height() > bar.width() * 1.5;
    // Everything below is worked out along the bar (`along`) and across it, and turned only where it meets the screen.
    let along = |p: Pos2| if upright { p.y } else { p.x };
    let turn = |v: egui::Vec2| if upright { vec2(v.y, v.x) } else { v };
    let len = turn(bar.size()).x;
    let h = turn(bar.size()).y.max(1.0);
    let scale_h = (h / 62.0).clamp(0.75, 1.0);
    let expanded_w = expanded_w.max(len).max(h);
    // The pill is wider than the distance between tabs, so neighbouring selections overlap a little.
    let overlap = PILL.x - PITCH;
    let pitch = ((expanded_w - PAD * 2.0 - overlap) / n as f32).max(1.0);
    let pill_h = (h - PAD * 2.0).max(8.0);
    let pill_size = vec2((pitch + overlap).min(expanded_w - PAD * 2.0).max(pill_h), pill_h);
    let blob_size = vec2(pill_size.x + 112. - PILL.x, (h + 15.0 * scale_h).max(pill_size.y + 15.0));
    let ox = along(bar.min);
    let center = bar.center();
    let at = |i: usize| PAD + (pitch + overlap) * 0.5 + pitch * i as f32;
    let nearest = |x: f32| (((x - at(0)) / pitch).round().max(0.) as usize).min(n - 1);
    let interactive = interactive && alpha > 0.5;
    let collapsed_mode = collapse > 0.5;
    let allow_drag = collapse <= 0.15;

    *selected = (*selected).min(n - 1);
    let before = *selected;

    let mut state: PillMotion = ctx.data_mut(|m| m.get_temp(id.with("pill")).unwrap_or_default());
    if !state.pos.started {
        state.pos.set(at(*selected));
    }

    let mut held = false;
    let mut dragged = None;
    let mut is_dragging = false;
    let mut was_dragging = false;
    let mut action = TabBarAction::None;
    if interactive {
        let r = ui.interact(bar, id, Sense::click_and_drag());
        if r.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        held = r.is_pointer_button_down_on();
        let mut grab: Grab = ctx.data_mut(|m| m.get_temp(id.with("grab")).unwrap_or_default());
        if collapsed_mode {
            if grab.on {
                grab = Grab::default();
            }
            if r.clicked() {
                action = TabBarAction::Expand;
            }
        } else {
            if r.clicked() {
                r.request_focus();
            }
            let pointer = r.interact_pointer_pos();
            if allow_drag {
                if let Some(p) = pointer.filter(|_| held) {
                    if !grab.on {
                        grab = Grab { off: 0., origin_x: along(p), on: true, dragging: false };
                    }
                    if !grab.dragging && (along(p) - grab.origin_x).abs() > DRAG_SLOP {
                        grab.dragging = true;
                        grab.off = if (grab.origin_x - ox - state.pos.value).abs() < pill_size.x * 0.5 {
                            grab.origin_x - ox - state.pos.value
                        } else {
                            0.0
                        };
                    }
                    if grab.dragging {
                        let x = along(p) - ox - grab.off;
                        let (lo, hi) = (at(0), at(n - 1));
                        dragged = Some(x.clamp(lo, hi) + rubber_band(x - x.clamp(lo, hi), 10.));
                    }
                    is_dragging = grab.dragging;
                } else if grab.on {
                    was_dragging = grab.dragging;
                    grab.on = false;
                    grab.dragging = false;
                }
            } else if grab.on {
                grab = Grab::default();
            }
            if r.drag_stopped() || r.clicked() {
                let p = pointer.map_or(state.pos.value, |p| along(p) - ox);
                *selected = if was_dragging { nearest(state.pos.value) } else { nearest(p) };
            }
            // The tab already on: back to its first page, or out of search.
            if r.clicked() && *selected == before {
                action = TabBarAction::Select(before);
            }
            if r.has_focus() {
                let (next, prev) = if upright { (egui::Key::ArrowDown, egui::Key::ArrowUp) } else { (egui::Key::ArrowRight, egui::Key::ArrowLeft) };
                if ctx.input(|i| i.key_pressed(next)) {
                    *selected = (*selected + 1).min(n - 1);
                }
                if ctx.input(|i| i.key_pressed(prev)) {
                    *selected = (*selected).saturating_sub(1);
                }
            }
        }
        ctx.data_mut(|m| m.insert_temp(id.with("grab"), grab));
    }

    let changed = before != *selected;
    if changed {
        action = TabBarAction::Select(*selected);
    }
    let home = at(*selected);
    if collapse > 0.5 && !is_dragging {
        state.pos.set(home);
    } else if changed || (was_dragging && (state.pos.value - home).abs() > 1.0) {
        state.start_tap(home);
    }

    let target = dragged.unwrap_or(home);
    let force_held = FORCE_HELD.load(std::sync::atomic::Ordering::Relaxed) && collapse < 0.05;
    let held_drag = is_dragging || force_held;
    let held = held || force_held;

    let pf = state.step(&ctx, target, dragged.is_some(), held_drag, pill_size, blob_size);
    ctx.data_mut(|m| m.insert_temp(id.with("pill"), state));

    let icon_scales: Vec<f32> = (0..n)
        .map(|i| {
            let target_s = if i == *selected && !reduce && collapse < 0.5 { 1.08 } else { 1.0 };
            spring(&ctx, id.with(("icon-scale", i)), target_s, Tuning::new(0.28, 0.65), frame_dt)
        })
        .collect();

    let press = spring(&ctx, id.with("press"), held as u8 as f32, Tuning::new(0.30, 0.74), frame_dt);
    let (sx, sy) = if reduce { (1., 1.) } else { (1. + 0.040 * press, 1. + 0.030 * press) };
    let body = Rect::from_center_size(center, bar.size() * vec2(sx, sy));
    let to_x = |local_x: f32| {
        let x0 = ox + local_x;
        let mid = along(center);
        let x_swelled = mid + (x0 - mid) * if upright { sy } else { sx };
        lerp(x_swelled, along(body.center()), collapse_geo)
    };
    let place = |x: f32| if upright { pos2(body.center().x, x) } else { pos2(x, body.center().y) };
    // Upright the bar stays whole while searching, so there its selection goes instead.
    let pill_vis = (1.0 - collapse / 0.45).clamp(0.0, 1.0) * if upright { 1. - search_k } else { 1. };
    let label_a = (1.0 - collapse / 0.42).clamp(0.0, 1.0);
    let other_a = (1.0 - collapse / 0.38).clamp(0.0, 1.0);
    let center_y_t = smoothstep(0.0, 0.75, collapse);
    let active_icon_px = lerp(28.0, 24.0, collapse);
    let outline_mix = ((search_k - 0.25) / 0.50).clamp(0.0, 1.0);

    let drop_w = lerp(pf.size.x, pill_h, collapse);
    let drop_size = vec2(if pf.lift_mag > 0.01 { drop_w } else { drop_w.min((turn(body.size()).x - PAD * 2.0).max(pill_h)) }, pf.size.y);
    let drop = Rect::from_center_size(place(to_x(state.pos.value)), turn(drop_size));
    let drop_r = rad(drop_size.y.min(drop_size.x) * 0.5);
    let ((cx, cy), cp) = crate::glass::stretched((pf.base.x, pf.base.y), (drop_size.x, drop_size.y), lerp(2.18, 2.3, pf.lift_mag));
    let drop_corner = (if upright { (cy, cx) } else { (cx, cy) }, cp);
    let material = pf.material * pill_vis;
    let glass_k = pf.glass_k * pill_vis;
    let bend = pf.bend;
    let lift_mag = pf.lift_mag;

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

    let bd = super::liquid::backdrop(&ctx, id, t.dark, true);
    let darkness = bd.darkness;
    let ink_t = bd.ink_theme(t);
    let p = ui.painter().clone();
    let bar_corner = crate::glass::capsule((body.width(), body.height()));
    let bar_spec = bd.apply(
        crate::glass::Spec::regular(alpha)
            .corner(bar_corner)
            .bright(0.03 * press)
            .glow(glow_at, glow * lerp(0.5, 0.2, darkness)),
        crate::glass::id_key(id),
    );
    crate::glass::glass(&p, body, body.size().y.min(body.size().x) * 0.5, t.s2.gamma_multiply(0.22), t.edge(), bar_spec);

    // The selection at rest is a flat shade of the bar, as on iOS 27 (tab_bar.rs): slightly darker on light glass,
    // much darker on dark glass, under the labels.
    if pill_vis > 0.01 {
        let pill = Color32::from_black_alpha((lerp(0.09, 0.50, darkness) * 255.) as u8);
        p.rect_filled(drop, drop_r, pill.gamma_multiply((1.0 - pf.material) * alpha * pill_vis));
        if glass_k > 0.01 {
            let veil = crate::glass::DEFAULT_GLASS_TINT * 0.75;
            let milk = cmix(Color32::from_gray(255), Color32::from_gray(77), darkness);
            p.rect_filled(drop, drop_r, milk.gamma_multiply(0.85 * veil * glass_k * alpha));
        }
    }

    let text_c = ink_t.tx.gamma_multiply(alpha);
    let accent_c = adaptive_accent(t, bd).gamma_multiply(alpha);
    let active_c = cmix(accent_c, text_c, search_k);
    let clipping = p.clip_rect();
    let liquid = crate::glass::liquid_on();
    let split = pill_vis > 0.01 && (glass_k > 0.01 || material > 0.01 || (collapse < 0.05 && (state.pos.value - at(*selected)).abs() > 0.5));
    let use_stencil = split && crate::glass::has_stencil();

    // Labels outside the blob are painted before the lens, labels inside it after, as in tab_bar.rs: labels under the
    // lens would otherwise sit in its backdrop and be refracted into a bright haze.
    if use_stencil {
        crate::glass::mask_begin(&p, drop, drop_corner, false);
        let sp = p.with_clip_rect(body.intersect(clipping));
        for i in 0..n {
            let active = i == *selected;
            let a = if active { 1.0 } else { other_a };
            if a <= 0.01 {
                continue;
            }
            draw_tab_p(
                &sp,
                tabs,
                i,
                false,
                0.0,
                place(to_x(at(i))).x,
                place(to_x(at(i))).y,
                text_c.gamma_multiply(a),
                1.0,
                scale_h,
                if active { active_icon_px } else { 28.0 },
                icon_scales[i],
                if active { center_y_t } else { 0.0 },
                label_a,
            );
        }
        crate::glass::mask_end(&p, body);
    } else if split {
        let sides = if upright { [body.with_max_y(drop.min.y), body.with_min_y(drop.max.y)] } else { [body.with_max_x(drop.min.x), body.with_min_x(drop.max.x)] };
        for side in sides {
            let cl = side.intersect(clipping);
            if !cl.is_positive() {
                continue;
            }
            let sp = p.with_clip_rect(cl);
            for i in 0..n {
                let active = i == *selected;
                let a = if active { 1.0 } else { other_a };
                if a <= 0.01 {
                    continue;
                }
                draw_tab_p(
                    &sp,
                    tabs,
                    i,
                    false,
                    0.0,
                    place(to_x(at(i))).x,
                    place(to_x(at(i))).y,
                    text_c.gamma_multiply(a),
                    1.0,
                    scale_h,
                    if active { active_icon_px } else { 28.0 },
                    icon_scales[i],
                    if active { center_y_t } else { 0.0 },
                    label_a,
                );
            }
        }
    } else {
        let sp = p.with_clip_rect(body.intersect(clipping));
        for i in 0..n {
            let active = i == *selected;
            if !active && other_a <= 0.01 {
                continue;
            }
            let col = if active { active_c } else { text_c.gamma_multiply(other_a) };
            draw_tab_p(
                &sp,
                tabs,
                i,
                active,
                if active { outline_mix } else { 0.0 },
                place(to_x(at(i))).x,
                place(to_x(at(i))).y,
                col,
                1.0,
                scale_h,
                if active { active_icon_px } else { 28.0 },
                icon_scales[i],
                if active { center_y_t } else { 0.0 },
                label_a,
            );
        }
    }

    if glass_k > 0.01 && liquid {
        let m = crate::glass::Spec::blob(glass_k * alpha)
            .corner(drop_corner)
            .dark(darkness)
            .bend(bend)
            .glow(glow_at, glow * lerp(0.45, 0.12, darkness));
        crate::glass::glass(&p, drop, drop.size().y.min(drop.size().x) * 0.5, Color32::TRANSPARENT, Color32::TRANSPARENT, m);
    }

    if split {
        // The labels the blob covers follow its scale, drawn over the lens in accent ink (tab_bar.rs).
        if use_stencil {
            crate::glass::mask_resume(&p, drop, true);
        }
        let k = 1. + 0.18 * lift_mag;
        let sp = p.with_clip_rect(drop.intersect(clipping));
        for i in 0..n {
            let active = i == *selected;
            let a = if active { 1.0 } else { other_a };
            if a <= 0.01 {
                continue;
            }
            let x = to_x(at(i));
            if x + pill_size.x * 0.5 > along(drop.min) && x - pill_size.x * 0.5 < along(drop.max) {
                draw_tab_p(
                    &sp,
                    tabs,
                    i,
                    true,
                    if active { outline_mix } else { 0.0 },
                    place(x).x,
                    place(x).y,
                    active_c.gamma_multiply(a),
                    k,
                    scale_h,
                    if active { active_icon_px } else { 28.0 },
                    icon_scales[i],
                    if active { center_y_t } else { 0.0 },
                    label_a,
                );
            }
        }
        if use_stencil {
            crate::glass::mask_end(&p, drop);
        }
        // Second glass pass (`Material::BLOB_LABELS`) bends the labels inside the bar area (tab_bar.rs).
        if glass_k > 0.01 && liquid {
            let warp = crate::glass::Spec::blob_labels(glass_k * alpha)
                .corner(drop_corner)
                .dark(darkness)
                .bend(bend)
                .mask(body.expand(-3.5), 6.0);
            crate::glass::glass(&p, drop, drop.size().y.min(drop.size().x) * 0.5, Color32::TRANSPARENT, Color32::TRANSPARENT, warp);
        }
    }
    action
}

/// The search bubble: a glass circle at rest, growing into the search bar. `rest` is 1 on the circle and 0 on the bar
/// (the rust-glass press swell and press light belong to the circle). The icon sits at the bubble's left end. Returns
/// `true` when tapped.
pub(crate) fn search_bubble(ui: &mut Ui, t: &Theme, r: Rect, id: Id, interactive: bool, rest: f32, alpha: f32) -> bool {
    search_bubble_themed(ui, t, r, id, interactive, rest, alpha).0
}

pub(crate) fn search_bubble_themed(ui: &mut Ui, t: &Theme, r: Rect, id: Id, interactive: bool, rest: f32, alpha: f32) -> (bool, Theme) {
    let ctx = ui.ctx().clone();
    let frame_dt = dt(&ctx);
    let resp = interactive.then(|| ui.interact(r, id, Sense::click()));
    let held = resp.as_ref().is_some_and(|r| r.is_pointer_button_down_on());
    if let Some(r) = &resp {
        crate::gfx::hold_hint(r, icon!("search"));
    }
    let press = spring(&ctx, id.with("press"), held as u8 as f32, Tuning::new(0.30, 0.74), frame_dt);
    let k = if crate::gfx::reduced_motion() { 0. } else { rest };
    let (sx, sy) = (1. + 0.040 * press * k, 1. + 0.030 * press * k);
    let body = Rect::from_center_size(r.center(), r.size() * vec2(sx, sy));
    // Grown into the bar, it is pressed as the other search bars are; `rest` fades one press into the other.
    let bar = (rest < 0.99).then(|| super::liquid::bar_press(&ctx, super::shell::search_edit_id(), r));
    let body = bar.map_or(body, |b| body.expand2((b.rect.size() - r.size()) * 0.5 * (1. - rest)));
    let bd = super::liquid::backdrop(&ctx, id, t.dark, true);
    let darkness = bd.darkness;
    let ink_t = bd.ink_theme(t);
    let glow = spring(&ctx, id.with("glow"), held as u8 as f32, if held { Tuning::new(0.16, 1.0) } else { Tuning::new(0.5, 1.0) }, frame_dt);
    let mut glow_at: egui::Vec2 = ctx.data(|m| m.get_temp(id.with("glow at"))).unwrap_or_default();
    if held {
        if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
            glow_at = vec2(p.x.clamp(body.min.x, body.max.x), p.y.clamp(body.min.y, body.max.y)) - body.center().to_vec2();
            ctx.data_mut(|m| m.insert_temp(id.with("glow at"), glow_at));
        }
    }
    let p = ui.painter().clone();
    let spec = bd.apply(
        crate::glass::Spec::regular(alpha)
            .corner(crate::glass::capsule((body.width(), body.height())))
            .bright(0.03 * press * k)
            .glow(body.center() + glow_at, glow * k * lerp(0.5, 0.2, darkness)),
        crate::glass::id_key(id),
    );
    let spec = bar.map_or(spec, |b| b.apply(spec, darkness));
    crate::glass::glass(&p, body, body.height() * 0.5, t.s2.gamma_multiply(0.22), t.edge(), spec);
    let ink = ink_t.tx.gamma_multiply(lerp(1.0, 0.72, rest) * alpha);
    let icon_px = 24. * (body.height() / 64.0).clamp(0.84, 1.0) * (1. + 0.03 * press * k);
    let size = vec2(icon_px, icon_px);
    if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(icon!("search")).fit_to_exact_size(size).load_for_size(&ctx, size) {
        p.image(texture.id, Rect::from_center_size(pos2(body.min.x + body.height() * 0.5, body.center().y), size), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), ink);
    }
    (resp.is_some_and(|r| r.clicked()), ink_t)
}