//! Phone UI: controls. Mockup: `.tg` (switch), `.sg` (segmented), `input[type=range]`, `.chip`, `.srcchip`, `.dot`, `.ind`.
//! Immediate-mode like `settings.rs`: every control is placed by rect or edge and returns what changed. Springs are `motion::tick`s keyed by the control's id,
//! so a thumb that is mid-glide when the state flips turns around instead of jumping.

use super::liquid::{self, MaterialKind, PressEffect};
use super::motion;
use crate::gfx::{ease_out, font, font_w, held, icon, press, rad, text_w, trunc, Calm, Weight};
use crate::glass::liquid_on;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Pos2, Rect, Response, Sense, Ui};
use std::fmt::Debug;
use std::hash::Hash;

/// Text colour on the light (`t.tx`) fills: the segmented thumb, the active chip.
fn ink(t: &Theme) -> Color32 {
    t.s0
}

fn key(ui: &Ui, id: &(impl Hash + Debug), what: &str) -> Id {
    ui.scope_id().with((id, what))
}

/// 60x27 liquid switch (or 52x32 Material switch when liquid glass is off) whose right edge is `right`, centred on `cy`.
pub fn switch(ui: &Ui, t: &Theme, id: impl Hash + Debug, right: f32, cy: f32, on: &mut bool) -> bool {
    let r = if liquid_on() {
        Rect::from_min_size(pos2(right - 60., cy - 13.5), vec2(60., 27.))
    } else {
        Rect::from_min_size(pos2(right - 52., cy - 16.), vec2(52., 32.))
    };
    switch_in_rect(ui, t, id, r.expand2(vec2(0., 8.)), right, cy, on).0
}

/// Like [`switch`], but uses `hit_rect` for touch interaction and returns `(changed, held_k)`.
pub fn switch_in_rect(ui: &Ui, t: &Theme, id: impl Hash + Debug, hit_rect: Rect, right: f32, cy: f32, on: &mut bool) -> (bool, f32) {
    if liquid_on() {
        return liquid::switch(ui, t, id, hit_rect, right, cy, on);
    }
    let r = Rect::from_min_size(pos2(right - 52., cy - 16.), vec2(52., 32.));
    let hit = press(ui, &id, hit_rect);
    let hold = held(ui, &hit);
    let raw_k = motion::tick(ui.ctx(), key(ui, &id, "sw"), *on as u8 as f32, motion::SNAPPY);
    let k = raw_k.clamp(0., 1.);
    let p = ui.painter();
    p.rect_filled(r, rad(16.), t.s3.lerp_to_gamma(t.tx, k));
    if 1. - k > 0.01 {
        p.rect_stroke(r, rad(16.), egui::Stroke::new(1.5, t.tm.gamma_multiply(0.45 * (1. - k))), egui::StrokeKind::Inside);
    }
    let d = 16. + 8. * k;
    p.circle_filled(pos2(r.min.x + 16. + 20. * k, cy), d / 2., t.tm.lerp_to_gamma(ink(t), k));
    let clicked = hit.clicked() || super::scroll::touch_hold_tap(ui, hit.rect).1;
    if clicked {
        *on = !*on;
        super::gesture::haptic(super::gesture::Haptic::Notch);
    }
    (clicked, hold)
}

/// Equal-width options in a track of `rect` (48 high in the mockup); a thumb slides to the selection. True when `sel` changed.
pub fn segmented(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, opts: &[&str], sel: &mut usize) -> bool {
    if liquid_on() {
        return liquid::segmented(ui, t, id, rect, opts, sel);
    }
    let n = opts.len().max(1);
    let inner = rect.shrink(3.);
    let w = (inner.width() - 2. * (n - 1) as f32) / n as f32;
    let slot = |i: f32| Rect::from_min_size(pos2(inner.min.x + i * (w + 2.), inner.min.y), vec2(w, inner.height()));
    let x = motion::tick(ui.ctx(), key(ui, &id, "seg"), *sel as f32, motion::PAGE);
    let p = ui.painter();
    p.rect_filled(rect, rad(15.), t.s2);
    p.rect_filled(slot(x), rad(12.), t.tx);
    let mut changed = false;
    for (i, o) in opts.iter().enumerate() {
        let r = slot(i as f32);
        let hit = press(ui, (&id, i), r.expand2(vec2(1., 3.)));
        let h = held(ui, &hit);
        let k = (1. - (x - i as f32).abs()).clamp(0., 1.);
        if h * (1. - k) > 0.001 {
            p.rect_filled(r, rad(12.), t.tx.gamma_multiply(0.06 * h * (1. - k)));
        }
        let f = font_w(14., if k > 0.5 { Weight::Semi } else { Weight::Medium });
        let c = t.tm.lerp_to_gamma(ink(t), k);
        let max_w = (r.width() - 12.).max(0.);
        if text_w(p, o, f.clone()) <= max_w {
            p.text(r.center(), Align2::CENTER_CENTER, o, f, c);
        } else {
            trunc(p, pos2(r.min.x + 6., r.center().y), max_w, o, f, c);
        }
        if (hit.clicked() || super::scroll::touch_hold_tap(ui, hit.rect).1) && *sel != i {
            *sel = i;
            changed = true;
            super::gesture::haptic(super::gesture::Haptic::Tick);
        }
    }
    changed
}

/// Range slider over `rect` (36 high in the mockup): a 6 px track, fill and thumb. True when the value changed.
pub fn slider(ui: &Ui, t: &Theme, id: impl Hash + Debug, rect: Rect, v: &mut f32, min: f32, max: f32, step: f32) -> bool {
    if liquid_on() {
        return liquid::slider(ui, t, id, rect, v, min, max, step);
    }
    let touch = rect.expand2(vec2(0., ((48. - rect.height()) / 2.).max(0.)));
    super::scroll::keep(ui.ctx(), touch);
    let hit = ui.interact(touch, key(ui, &id, "rng"), Sense::click_and_drag());
    let (l, r) = (rect.min.x + 13., rect.max.x - 13.);
    let was = *v;
    if let (true, Some(pos)) = (hit.dragged() || hit.is_pointer_button_down_on(), hit.interact_pointer_pos()) {
        let f = ((pos.x - l) / (r - l)).clamp(0., 1.);
        *v = (min + ((max - min) * f / step).round() * step).clamp(min, max);
    }
    let press_k = ui.ctx().calm_bool_ease(key(ui, &id, "prs"), hit.dragged() || hit.is_pointer_button_down_on(), 0.12, ease_out);
    let x = l + (r - l) * ((*v - min) / (max - min)).clamp(0., 1.);
    let cy = rect.center().y;
    let p = ui.painter();
    p.rect_filled(Rect::from_min_max(pos2(rect.min.x, cy - 3.), pos2(rect.max.x, cy + 3.)), rad(3.), t.s3);
    p.rect_filled(Rect::from_min_max(pos2(rect.min.x, cy - 3.), pos2(x, cy + 3.)), rad(3.), t.tx);
    if press_k > 0.001 {
        p.circle_filled(pos2(x, cy), 21., t.tx.gamma_multiply(0.14 * press_k));
    }
    p.circle_filled(pos2(x, cy), 13. + 2.5 * press_k, t.tx);
    if *v != was {
        super::gesture::haptic(super::gesture::Haptic::Tick);
    }
    *v != was
}

/// `.chip` (filter and shelf chips) or, with `bar`, the compact `.srcbar .chip` that sits on a raised bar. Placed with its top-left at `min`;
/// returns its rect, so the caller advances by `rect.width() + 8`.
pub fn chip(ui: &Ui, t: &Theme, id: impl Hash + Debug, min: Pos2, label: &str, on: bool, bar: bool) -> (Rect, Response) {
    let (size, pad, h) = if bar { (13., 14., 32.) } else { (14., 18., 36.) };
    let w = text_w(ui.painter(), label, font_w(size, Weight::Semi)) + 2. * pad;
    let r = Rect::from_min_size(min, vec2(w, h));
    let hit = press(ui, &id, r);
    if !liquid_on() {
        let p = ui.painter();
        if on {
            p.rect_filled(r, rad(22.), t.tx);
        } else if !bar {
            p.rect_filled(r, rad(22.), t.s2);
        }
        p.text(r.center(), Align2::CENTER_CENTER, label, font_w(size, if on { Weight::Semi } else { Weight::Medium }), if on { ink(t) } else { t.tx });
        return (r, hit);
    }
    let pe = PressEffect::update(ui, &hit, 1.0);
    let body = pe.rect;
    let p = ui.painter();
    let mut text_col = if on { ink(t) } else { t.tx };
    if bar {
        let rd = rad(body.height() * 0.5);
        if on {
            p.rect_filled(body, rd, t.tx);
        } else {
            let hi = t.tx.gamma_multiply(0.05 * pe.hover + 0.08 * pe.amount.max(0.0));
            if hi.a() > 0 {
                p.rect_filled(body, rd, hi);
            }
        }
    } else {
        let corner = crate::glass::capsule((body.width(), body.height()));
        let radius = body.width().min(body.height()) * 0.5;
        let bd = liquid::surface_adaptive(p, t, hit.id, body, corner, radius, MaterialKind::Regular, 1.0, Some(&pe), on.then_some((t.tx, 0.85)), !on);
        if !on {
            text_col = bd.ink_theme(t).tx;
        }
    }
    p.text(body.center(), Align2::CENTER_CENTER, label, font_w(size * pe.scale, if on { Weight::Semi } else { Weight::Medium }), text_col);
    (r, hit)
}

/// `.srcchip`: source logo, name over a small caption, on a raised tile. Selected = light fill. Width is at least 132.
pub fn srcchip(ui: &Ui, t: &Theme, id: impl Hash + Debug, min: Pos2, logo: impl FnOnce(&Ui, Pos2, f32), name: &str, sub: &str, on: bool) -> (Rect, Response) {
    let p = ui.painter();
    let tw = text_w(p, name, font_w(14., Weight::Semi)).max(text_w(p, sub, font(12.)));
    let r = Rect::from_min_size(min, vec2((14. + 22. + 10. + tw + 14.).max(132.), 52.));
    let hit = press(ui, &id, r);
    if !liquid_on() {
        p.rect_filled(r, rad(14.), if on { t.tx } else { t.s2 });
        logo(ui, pos2(r.min.x + 14. + 11., r.center().y), 22.);
        let (x, sub_c) = (r.min.x + 14. + 22. + 10., if on { ink(t).gamma_multiply(0.75) } else { t.tm });
        p.text(pos2(x, r.center().y - 8.), Align2::LEFT_CENTER, name, font_w(14., Weight::Semi), if on { ink(t) } else { t.tx });
        p.text(pos2(x, r.center().y + 9.), Align2::LEFT_CENTER, sub, font(12.), sub_c);
        return (r, hit);
    }
    let pe = PressEffect::update(ui, &hit, 1.0);
    let body = pe.rect;
    let bd = liquid::surface_adaptive(
        p,
        t,
        hit.id,
        body,
        crate::glass::rounded((body.width(), body.height()), 14.0),
        14.0,
        MaterialKind::Regular,
        1.0,
        Some(&pe),
        on.then_some((t.tx, 0.85)),
        !on,
    );
    let ct = if on { *t } else { bd.ink_theme(t) };
    let k = pe.scale;
    let dx = body.center().x - r.center().x;
    logo(ui, pos2(r.min.x + dx + 14. + 11., body.center().y), 22. * k);
    let (x, sub_c) = (r.min.x + dx + 14. + 22. + 10., if on { ink(t).gamma_multiply(0.75) } else { ct.tm });
    let p = ui.painter();
    p.text(pos2(x, body.center().y - 8. * k), Align2::LEFT_CENTER, name, font_w(14. * k, Weight::Semi), if on { ink(t) } else { ct.tx });
    p.text(pos2(x, body.center().y + 9. * k), Align2::LEFT_CENTER, sub, font(12. * k), sub_c);
    (r, hit)
}

/// A source's logo: the brand-colour mark where one exists, else the symbolic one in `tint`.
pub fn source_logo(ui: &Ui, ty: &str, center: Pos2, size: f32, tint: Color32) {
    match crate::settings::source_icons(ty) {
        (_, Some(color)) => icon(ui, color, center, size, Color32::WHITE),
        (mono, None) => icon(ui, mono, center, size, tint),
    }
}

/// The 7 px status dot (`.dot`): connected.
pub fn status_dot(p: &egui::Painter, center: Pos2) {
    p.circle_filled(center, 3.5, Color32::from_rgb(0x8f, 0xcf, 0x9a));
}

/// The dock's active-tab indicator as its own element (`.ind`): glides to `to` (a slot index), follows the finger while `held` is `Some(slot)`,
/// fades with `alpha`, and swells a little under the finger. `track` spans all `n` slots; returns the slot position it is drawn at.
pub fn pill_indicator(ui: &Ui, t: &Theme, id: impl Hash + Debug, track: Rect, n: usize, held: Option<f32>, to: f32, alpha: f32) -> f32 {
    let x = motion::drag(ui.ctx(), key(ui, &id, "ind"), held, to, motion::P);
    if alpha > 0.01 {
        let slot = track.width() / n as f32;
        let s = if held.is_some() { 1.07 } else { 1. };
        let r = Rect::from_center_size(pos2(track.min.x + (x + 0.5) * slot, track.center().y), vec2(slot - 4., track.height()) * s);
        let p = ui.painter();
        p.rect_filled(r.translate(vec2(0., 2.)).expand(1.), rad(r.height() / 2.), Color32::BLACK.gamma_multiply(0.2 * alpha));
        p.rect_filled(r, rad(r.height() / 2.), t.axc.gamma_multiply(alpha));
    }
    x
}

/// Visual check of everything in this module, shown with `SERAFIN_PHONE_GALLERY=controls`.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let id = Id::NULL.with("controls-gallery");
    let mut st = ctx.data(|d| d.get_temp::<([bool; 2], usize, f32, usize, usize, f32)>(id)).unwrap_or(([true, false], 1, 60., 0, 0, 0.));
    let (x0, x1, mut y) = (full.min.x + 16., full.max.x - 16., full.min.y + 60.);
    // Subtle colorful gradient/ambient backdrop strip behind the controls so liquid glass refraction and lens droplets are visible.
    {
        let p = ui.painter().with_clip_rect(full);
        let strip = Rect::from_min_max(pos2(full.min.x, y - 20.), pos2(full.max.x, (y + 620.).min(full.max.y)));
        let a = if t.dark { 0.22 } else { 0.18 };
        let c0 = Color32::from_rgb(0x4a, 0x7c, 0xff).gamma_multiply(a);
        let c1 = Color32::from_rgb(0xb8, 0x5c, 0xff).gamma_multiply(a);
        let c2 = Color32::from_rgb(0xff, 0x6b, 0x8b).gamma_multiply(a);
        let c3 = Color32::from_rgb(0x38, 0xc9, 0xa8).gamma_multiply(a);
        let mut mesh = egui::Mesh::default();
        let (mx, my) = (strip.center().x, strip.center().y);
        mesh.colored_vertex(strip.left_top(), c0);
        mesh.colored_vertex(pos2(mx, strip.min.y), c1);
        mesh.colored_vertex(strip.right_top(), c2);
        mesh.colored_vertex(pos2(strip.min.x, my), c3);
        mesh.colored_vertex(pos2(mx, my), c1.lerp_to_gamma(c3, 0.5));
        mesh.colored_vertex(pos2(strip.max.x, my), c0);
        mesh.colored_vertex(strip.left_bottom(), c2);
        mesh.colored_vertex(pos2(mx, strip.max.y), c3);
        mesh.colored_vertex(strip.right_bottom(), c1);
        for (r0, r1) in [(0, 3), (3, 6)] {
            for col in 0..2 {
                let (i, j) = (r0 + col, r1 + col);
                mesh.add_triangle(i, i + 1, j + 1);
                mesh.add_triangle(i, j + 1, j);
            }
        }
        p.add(egui::Shape::mesh(mesh));
        p.circle_filled(pos2(x0 + 64., y + 146.), 44., c1.gamma_multiply(1.4));
        p.circle_filled(pos2(x1 - 52., y + 292.), 52., c3.gamma_multiply(1.4));
        p.circle_filled(pos2(mx, y + 480.), 48., c2.gamma_multiply(1.4));
    }
    let label = |ui: &Ui, y: f32, s: &str| {
        ui.painter().text(pos2(x0, y), Align2::LEFT_CENTER, s, font_w(12., Weight::Semi), t.tf);
    };
    label(ui, y, "SWITCH");
    for (i, on) in st.0.iter_mut().enumerate() {
        ui.painter().text(pos2(x0, y + 28. + i as f32 * 44.), Align2::LEFT_CENTER, if i == 0 { "Blurred backdrop" } else { "Reduce motion" }, font(16.), t.tx);
        switch(ui, t, ("sw", i), x1, y + 28. + i as f32 * 44., on);
    }
    y += 112.;
    label(ui, y, "SEGMENTED");
    segmented(ui, t, "seg", Rect::from_min_size(pos2(x0, y + 12.), vec2(x1 - x0, 48.)), &["Compact", "Cosy", "Roomy"], &mut st.1);
    y += 84.;
    label(ui, y, "SLIDER");
    ui.painter().text(pos2(x1, y), Align2::RIGHT_CENTER, format!("{:.0}%", st.2), font(15.), t.tm);
    slider(ui, t, "rng", Rect::from_min_size(pos2(x0, y + 8.), vec2(x1 - x0, 36.)), &mut st.2, 0., 100., 10.);
    y += 66.;
    label(ui, y, "CHIPS");
    let mut x = x0;
    for (i, l) in ["All", "Songs", "Albums", "Playlists"].into_iter().enumerate() {
        let (r, h) = chip(ui, t, ("chip", i), pos2(x, y + 12.), l, st.3 == i, false);
        if h.clicked() {
            st.3 = i;
        }
        x = r.max.x + 8.;
    }
    y += 64.;
    let bar = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 48.));
    ui.painter().rect_filled(bar, rad(20.), t.s3);
    let mut x = bar.min.x + 8.;
    for (i, l) in ["All", "YouTube", "Spotify", "SoundCloud"].into_iter().enumerate() {
        let (r, h) = chip(ui, t, ("bar", i), pos2(x, bar.min.y + 8.), l, st.4 == i, true);
        if h.clicked() {
            st.4 = i;
        }
        x = r.max.x + 6.;
    }
    y += 72.;
    label(ui, y, "SOURCE CHIPS");
    let mut x = x0;
    for (i, (ty, name, sub)) in [("youtube", "YouTube Music", "216 plays"), ("spotify", "Spotify", "93 plays"), ("soundcloud", "SoundCloud", "12 plays")].into_iter().enumerate() {
        let (r, h) = srcchip(ui, t, ("src", i), pos2(x, y + 12.), |ui, c, s| source_logo(ui, ty, c, s, t.tx), name, sub, st.5 as usize == i);
        if h.clicked() {
            st.5 = i as f32;
        }
        x = r.max.x + 8.;
    }
    y += 84.;
    label(ui, y, "STATUS DOT / PILL INDICATOR");
    status_dot(ui.painter(), pos2(x0 + 4., y + 24.));
    let track = Rect::from_min_size(pos2(x0 + 24., y + 8.), vec2(x1 - x0 - 24., 52.));
    ui.painter().rect_filled(track.expand2(vec2(4., 6.)), rad(32.), t.s2);
    let slot = track.width() / 3.;
    let held = (|| {
        let r = ui.interact(track, id.with("dock"), Sense::click_and_drag());
        let pos = r.interact_pointer_pos()?;
        let f = ((pos.x - track.min.x) / slot - 0.5).clamp(0., 2.);
        r.dragged().then_some(f).or_else(|| {
            if r.clicked() {
                st.3 = f.round() as usize;
            }
            None
        })
    })();
    pill_indicator(ui, t, "ind", track, 3, held, st.3.min(2) as f32, 1.);
    ctx.data_mut(|d| d.insert_temp(id, st));
}
