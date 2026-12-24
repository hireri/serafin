//! Dev gallery (`SERAFIN_PHONE_GALLERY=glasslab` / `glassbench`):
//! - `TabBar`: the same procedural backdrop and controls as the rust-glass reference render in
//!   `desktop/client/.labref/rust-glass/examples/showcase/src/bin/lab.rs`, so the port can be compared pixel against
//!   pixel (`desktop/client/.labref/shoot.sh` renders both and prints the diff). `SERAFIN_LAB_LIFT=1` holds the thumb lifted.
//! - `Components`: interactive liquid glass `Toggle`, `Slider`, `Segmented`, `Regular`/`Clear`/`Tinted` buttons, and a
//!   `Thick` glass card over the colorful lab backdrop.
//! - `Bench` (`glassbench` or toggled in the HUD): a 100-element `Material::REGULAR` stress test with shape, layout, and
//!   theme controls plus live FPS, frame time, and capture counts.

use super::{controls, liquid, tabbar};
use crate::gfx::{font, font_w, rad, Weight};
use crate::glass;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Rect, Ui};

const W: f32 = 390.;
const PALETTE: [u32; 5] = [0xE8505B, 0x4FC3FF, 0xF5A31B, 0x7BD88F, 0xB58CFF];
const MODES: [&str; 3] = ["TabBar", "Components", "Bench"];

#[derive(Clone, Copy)]
struct LabState {
    mode: usize,
    shape: usize,
    layout: usize,
    theme: usize,
    last_time: f64,
    ema_dt: f32,
    comp_toggle: bool,
    comp_slider: f32,
    comp_seg: usize,
    comp_btn_taps: u32,
}

impl LabState {
    fn new(mode: usize, dark: bool) -> Self {
        Self {
            mode,
            shape: 0,
            layout: 0,
            theme: usize::from(dark),
            last_time: 0.0,
            ema_dt: 1.0 / 60.0,
            comp_toggle: true,
            comp_slider: 64.0,
            comp_seg: 1,
            comp_btn_taps: 0,
        }
    }
}

fn hex(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}

fn safe_insets(ctx: &Context, full: Rect) -> (f32, f32) {
    if cfg!(target_os = "android") {
        let m = super::layout::metrics(ctx, full);
        (m.top, m.bottom)
    } else {
        let _ = (ctx, full);
        (0., 0.)
    }
}

fn tick_stats(ctx: &Context, state: &mut LabState) -> (f64, String) {
    let now = ctx.input(|i| i.time);
    if state.last_time > 0.0 {
        let dt = (now - state.last_time) as f32;
        if dt > 0.0001 && dt < 0.5 {
            state.ema_dt += (dt - state.ema_dt) * 0.12;
        }
    }
    state.last_time = now;
    let ms = state.ema_dt * 1000.0;
    let fps = if state.ema_dt > 0.0001 { 1.0 / state.ema_dt } else { 0.0 };
    let caps = glass::last_captures();
    let blurs = glass::last_blur_passes();
    (now, format!("FPS {fps:>5.1}   {ms:>5.2} ms   Captures {caps}/f   Blur {blurs}/f"))
}

pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let is_shot = std::env::var_os("SERAFIN_SHOT").is_some();
    if is_shot {
        eprintln!("lab ppp {}", ctx.pixels_per_point());
        draw_tabbar_lab(ui, t, full);
        return;
    }

    let id = Id::NULL.with("glasslab-bench-state");
    let mut state = ctx.data(|d| d.get_temp::<LabState>(id)).unwrap_or_else(|| LabState::new(0, t.dark));

    match state.mode {
        0 => {
            draw_tabbar_lab(ui, t, full);
            let (_, safe_bot) = safe_insets(&ctx, full);
            let w = (full.width() - 32.).min(340.);
            let bar = Rect::from_center_size(pos2(full.center().x, full.max.y - safe_bot - 42.), vec2(w, 40.));
            controls::segmented(ui, t, id.with("lab-mode"), bar, &MODES, &mut state.mode);
        }
        1 => draw_components(ui, full, &mut state),
        _ => draw_bench(ui, full, &mut state, true),
    }

    ctx.data_mut(|d| d.insert_temp(id, state));
}

pub fn bench(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let id = Id::NULL.with("glasslab-bench-state");
    let mut state = ctx.data(|d| d.get_temp::<LabState>(id)).unwrap_or_else(|| LabState::new(2, t.dark));
    draw_bench(ui, full, &mut state, false);
    ctx.data_mut(|d| d.insert_temp(id, state));
}

fn draw_tabbar_lab(ui: &mut Ui, t: &Theme, full: Rect) {
    tabbar::FORCE_HELD.store(std::env::var_os("SERAFIN_LAB_LIFT").is_some(), std::sync::atomic::Ordering::Relaxed);
    let o = full.min;
    let p = ui.painter().clone();
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(o.x + x, o.y + y), vec2(w, h));
    p.rect_filled(at(0., 0., W, 2000.), 0., hex(0x0A0E14));
    for i in 0..13 {
        p.rect_filled(at(i as f32 * 30. + 6., 0., 14., 2000.), 0., hex(PALETTE[i % 5]));
    }
    for j in 0..6 {
        p.rect_filled(at(20., 30. + j as f32 * 36., 350., 3.), 0., Color32::from_white_alpha(217));
    }
    p.rect_filled(Rect::from_center_size(pos2(o.x + 300., o.y + 70.), vec2(60., 60.)), 30., Color32::WHITE);

    let (bar_r, search) = tabbar::layout(pos2(o.x + W * 0.5, o.y + 190.), 3);
    let tabs = [("Home", icon!("home"), icon!("homef")), ("Library", icon!("lib"), icon!("lib")), ("History", icon!("hist"), icon!("histf"))];
    let mut sel = 0;
    tabbar::show(ui, t, bar_r, bar_r.width(), Id::NULL.with("lab-tabs"), &tabs, &mut sel, 0., 0., false, 1.);
    tabbar::search_bubble(ui, t, search, Id::NULL.with("lab-search"), false, 1., 1.);
}

fn draw_colorful_backdrop(ui: &Ui, stage: Rect, t: f32, dark: bool) {
    let p = ui.painter().with_clip_rect(stage);
    let bg = if dark { hex(0x0A0E14) } else { hex(0xEEF2F7) };
    p.rect_filled(stage, 0., bg);

    let stripe_pitch = 34.;
    let offset = (t * 48.0).rem_euclid(stripe_pitch * PALETTE.len() as f32);
    let count = (stage.width() / stripe_pitch) as i32 + 8;
    for i in -5..count {
        let x = stage.min.x + i as f32 * stripe_pitch + offset - stripe_pitch * PALETTE.len() as f32;
        let idx = i.rem_euclid(PALETTE.len() as i32) as usize;
        let col = hex(PALETTE[idx]).gamma_multiply(if dark { 0.85 } else { 0.78 });
        p.rect_filled(Rect::from_min_size(pos2(x, stage.min.y), vec2(16., stage.height())), 0., col);
    }

    let band_pitch = 56.;
    let band_off = (t * 32.0).rem_euclid(band_pitch);
    let band_col = if dark { Color32::from_white_alpha(190) } else { Color32::from_black_alpha(140) };
    let rows = (stage.height() / band_pitch) as i32 + 2;
    for j in -1..rows {
        let y = stage.min.y + j as f32 * band_pitch + band_off;
        p.rect_filled(Rect::from_min_size(pos2(stage.min.x + 12., y), vec2(stage.width() - 24., 3.5)), 0., band_col);
    }

    for k in 0..5 {
        let ph = t * (0.7 + k as f32 * 0.15) + k as f32 * 1.25;
        let cx = stage.center().x + ph.cos() * (stage.width() * 0.36);
        let cy = stage.center().y + (ph * 0.8).sin() * (stage.height() * 0.34);
        let col = hex(PALETTE[(k + 2) % PALETTE.len()]).gamma_multiply(if dark { 0.9 } else { 0.85 });
        p.circle_filled(pos2(cx, cy), 34. + (k as f32 * 6.), col);
    }
}

fn draw_label_badge(p: &egui::Painter, t: &Theme, left: f32, cy: f32, text: &str) {
    let f = font_w(12.5, Weight::Semi);
    let tw = crate::gfx::text_w(p, text, f.clone()) + 20.;
    let r = Rect::from_min_size(pos2(left, cy - 13.), vec2(tw, 26.));
    p.rect_filled(r, rad(13.), t.s0.gamma_multiply(0.84));
    p.rect_stroke(r, rad(13.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, text, f, t.tx);
}

fn draw_components(ui: &mut Ui, full: Rect, state: &mut LabState) {
    let ctx = ui.ctx().clone();
    ctx.request_repaint();

    let (now, stats) = tick_stats(&ctx, state);
    let dark = state.theme == 1;
    let ui_theme = Theme::new(265., 0.13, 0.012, dark);
    let (safe_top, safe_bot) = safe_insets(&ctx, full);
    let hud_h = safe_top + 122.;
    let hud_rect = Rect::from_min_size(full.min, vec2(full.width(), hud_h));
    let stage = Rect::from_min_max(pos2(full.min.x, full.min.y + hud_h), full.max);

    draw_colorful_backdrop(ui, stage, now as f32, dark);

    // Interactive liquid glass components over the colorful backdrop.
    {
        let pad = 20.;
        let x0 = stage.min.x + pad;
        let x1 = stage.max.x - pad;
        let inner_w = (x1 - x0).max(120.);
        let mut y = stage.min.y + (((stage.height() - safe_bot) - 360.) * 0.42).max(20.);

        // 1. Liquid Toggle
        let sw_row = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 48.));
        draw_label_badge(ui.painter(), &ui_theme, x0, sw_row.center().y, if state.comp_toggle { "Toggle · On" } else { "Toggle · Off" });
        let sw_hit = Rect::from_min_size(pos2(x1 - 68., sw_row.min.y), vec2(68., sw_row.height()));
        liquid::switch(ui, &ui_theme, "lab-comp-switch", sw_hit, x1, sw_row.center().y, &mut state.comp_toggle);
        y += 58.;

        // 2. Liquid Slider
        let sl_label = format!("Slider · {:.0}%", state.comp_slider);
        draw_label_badge(ui.painter(), &ui_theme, x0, y + 13., &sl_label);
        let sl_rect = Rect::from_min_size(pos2(x0, y + 30.), vec2(inner_w, 36.));
        liquid::slider(ui, &ui_theme, "lab-comp-slider", sl_rect, &mut state.comp_slider, 0.0, 100.0, 0.0);
        y += 80.;

        // 3. Liquid Segmented
        let seg_opts = ["Day", "Week", "Month"];
        let seg_rect = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 44.));
        liquid::segmented(ui, &ui_theme, "lab-comp-seg", seg_rect, &seg_opts, &mut state.comp_seg);
        y += 62.;

        // 4. Regular / Clear / Tinted Pill Buttons
        let gap = 10.;
        let bw = (inner_w - gap * 2.) / 3.;
        let btn_defs = [
            ("Regular", liquid::MaterialKind::Regular, None, ui_theme.tx),
            ("Clear", liquid::MaterialKind::Clear, None, ui_theme.tx),
            ("Tinted", liquid::MaterialKind::Regular, Some(ui_theme.ax), ui_theme.on_ax),
        ];
        for (i, (label, kind, tint, ink)) in btn_defs.into_iter().enumerate() {
            let br = Rect::from_min_size(pos2(x0 + i as f32 * (bw + gap), y), vec2(bw, 42.));
            if liquid::pill_button(ui, &ui_theme, ("lab-comp-btn", i), br, label, kind, tint, ink, 14.).clicked() {
                state.comp_btn_taps = state.comp_btn_taps.saturating_add(1);
            }
        }
        y += 62.;

        // 5. Thick Glass Card
        let card_r = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 96.));
        let corner = glass::rounded((card_r.width(), card_r.height()), 22.);
        liquid::surface(ui.painter(), &ui_theme, card_r, corner, 22., liquid::MaterialKind::Thick, 1.0, None, None);
        ui.painter().text(pos2(card_r.min.x + 20., card_r.min.y + 32.), Align2::LEFT_CENTER, "Thick Glass Card", font_w(17., Weight::Bold), ui_theme.tx);
        let summary = format!(
            "{} · {:.0}% · {} · {} taps",
            if state.comp_toggle { "On" } else { "Off" },
            state.comp_slider,
            seg_opts[state.comp_seg.min(2)],
            state.comp_btn_taps
        );
        ui.painter().text(pos2(card_r.min.x + 20., card_r.min.y + 60.), Align2::LEFT_CENTER, summary, font(13.), ui_theme.tm);
    }

    // Solid HUD
    {
        let p = ui.painter();
        p.rect_filled(hud_rect, 0., ui_theme.s0);
        p.line_segment([pos2(hud_rect.min.x, hud_rect.max.y), pos2(hud_rect.max.x, hud_rect.max.y)], egui::Stroke::new(1., ui_theme.edge()));

        let pad = 12.;
        let full_w = hud_rect.width() - pad * 2.;
        let mut y = hud_rect.min.y + safe_top + 10.;
        controls::segmented(ui, &ui_theme, "lab-mode", Rect::from_min_size(pos2(hud_rect.min.x + pad, y), vec2(full_w, 34.)), &MODES, &mut state.mode);
        y += 42.;

        p.text(pos2(hud_rect.center().x, y + 8.), Align2::CENTER_CENTER, stats, font_w(12.5, Weight::Semi), ui_theme.tx);
        y += 22.;

        controls::segmented(ui, &ui_theme, "comp-theme", Rect::from_min_size(pos2(hud_rect.min.x + pad, y), vec2(full_w, 36.)), &["Light", "Dark"], &mut state.theme);
    }
}

fn draw_bench(ui: &mut Ui, full: Rect, state: &mut LabState, allow_modes: bool) {
    let ctx = ui.ctx().clone();
    ctx.request_repaint();

    let (now, stats) = tick_stats(&ctx, state);
    let dark = state.theme == 1;
    let ui_theme = Theme::new(265., 0.13, 0.012, dark);
    let (safe_top, safe_bot) = safe_insets(&ctx, full);
    let hud_h = safe_top + if allow_modes { 172. } else { 132. };
    let hud_rect = Rect::from_min_size(full.min, vec2(full.width(), hud_h));
    let stage = Rect::from_min_max(pos2(full.min.x, full.min.y + hud_h), full.max);

    // Animated colorful backdrop inside `stage` so frames continuously repaint and refraction is obvious.
    draw_colorful_backdrop(ui, stage, now as f32, dark);

    // 100 `Material::REGULAR` glass elements (10x10 grid).
    {
        let p = ui.painter().with_clip_rect(stage);
        let overlap = state.layout == 1;
        let (cell_w, cell_h, pitch_x, pitch_y) = if overlap {
            (50., 44., 34., 42.)
        } else {
            (32., 26., 39.5, 48.)
        };
        let grid_w = 9.0 * pitch_x + cell_w;
        let grid_h = 9.0 * pitch_y + cell_h;
        let start_x = stage.center().x - grid_w * 0.5;
        let start_y = stage.min.y + (((stage.height() - safe_bot) - grid_h) * 0.5).max(18.);

        let (corner, radius) = match state.shape {
            0 => (glass::capsule((cell_w, cell_h)), cell_h * 0.5),
            1 => (glass::rounded((cell_w, cell_h), 7.0), 7.0),
            _ => (((0.01, 0.01), 2.0), 0.0),
        };
        let spec = glass::Spec::regular(1.0).corner(corner).dark(if dark { 1.0 } else { 0.0 });
        let tint = ui_theme.s2.gamma_multiply(0.22);
        let edge = ui_theme.edge();

        for row in 0..10 {
            for col in 0..10 {
                let rect = Rect::from_min_size(pos2(start_x + col as f32 * pitch_x, start_y + row as f32 * pitch_y), vec2(cell_w, cell_h));
                glass::glass(&p, rect, radius, tint, edge, spec);
            }
        }
    }

    // HUD with live metrics & controls (drawn with solid egui primitives so it does not add glass captures).
    {
        let p = ui.painter();
        p.rect_filled(hud_rect, 0., ui_theme.s0);
        p.line_segment([pos2(hud_rect.min.x, hud_rect.max.y), pos2(hud_rect.max.x, hud_rect.max.y)], egui::Stroke::new(1., ui_theme.edge()));

        let pad = 12.;
        let full_w = hud_rect.width() - pad * 2.;
        let mut y = hud_rect.min.y + safe_top + 10.;
        if allow_modes {
            controls::segmented(ui, &ui_theme, "lab-mode", Rect::from_min_size(pos2(hud_rect.min.x + pad, y), vec2(full_w, 34.)), &MODES, &mut state.mode);
            y += 42.;
        }

        p.text(pos2(hud_rect.center().x, y + 8.), Align2::CENTER_CENTER, stats, font_w(12.5, Weight::Semi), ui_theme.tx);
        y += 24.;

        let shape_r = Rect::from_min_size(pos2(hud_rect.min.x + pad, y), vec2(full_w, 38.));
        controls::segmented(ui, &ui_theme, "bench-shape", shape_r, &["Pill", "Rounded", "Sharp"], &mut state.shape);
        y += 46.;

        let half_w = (full_w - 8.) * 0.5;
        let lay_r = Rect::from_min_size(pos2(hud_rect.min.x + pad, y), vec2(half_w, 38.));
        let thm_r = Rect::from_min_size(pos2(lay_r.max.x + 8., y), vec2(half_w, 38.));
        controls::segmented(ui, &ui_theme, "bench-layout", lay_r, &["Grid (1x)", "Overlap"], &mut state.layout);
        controls::segmented(ui, &ui_theme, "bench-theme", thm_r, &["Light", "Dark"], &mut state.theme);
    }
}
