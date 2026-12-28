//! Phone UI: full-height Equalizer modal sheet with preset strip, 10-band graphic EQ over the solved frequency response,
//! and circular rotary / slider sound effects.

use super::gesture::{haptic, Haptic};
use crate::app::App;
use crate::eq::{Eq, Tone, BANDS, FREQS, PRESETS, RANGE};
use crate::eq_panel::{fade, mini_curve, pill_segment};
use crate::gfx::{font, font_w, press, rad, text_w, trunc, Calm, Weight};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Rect, Sense, Stroke, Ui, UiBuilder};
use std::cell::RefCell;
use std::time::Duration;

const OPEN: &str = "phone-eq-open";
const TILE_W: f32 = 86.;
const TILE_H: f32 = 74.;
const GAP: f32 = 8.;
const LABELS: [&str; BANDS] = ["31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

#[derive(Default)]
struct St {
    save_open: bool,
    save_name: String,
    save_focus: bool,
    delete_idx: Option<usize>,
    delete_name: String,
    strip_off: f32,
    strip_fling: super::scroll::Spline,
}

#[derive(Clone, Copy, Default)]
struct BandDrag {
    idx: usize,
    start_y: f32,
    start_val: f32,
}

#[derive(Clone, Copy, Default)]
struct KnobState {
    active: bool,
    angle: f32,
    last_raw: Option<f32>,
    last_tap: f64,
}

#[derive(Clone, Copy, Default)]
struct SliderState {
    active: bool,
    start_x: f32,
    start_val: f32,
    last_tap: f64,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

/// Opens the mobile Equalizer modal sheet.
pub fn open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(OPEN), true));
}

/// Renders the Equalizer modal sheet and its save/delete child sheets. Call once per frame from the phone shell.
pub fn show(ctx: &Context, t: &Theme, app: &mut App) {
    let mut st = ST.with(|s| std::mem::take(&mut *s.borrow_mut()));
    let open_id = Id::NULL.with(OPEN);
    let mut open = ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let sub_open = st.save_open || st.delete_idx.is_some();

    let drag_rects_id = Id::NULL.with("phone-eq-drag-rects");
    let drag_rects = ctx.data(|d| d.get_temp::<[Rect; 4]>(drag_rects_id)).unwrap_or([Rect::NOTHING; 4]);
    // Decided at the press: pulled down, the controls slide under the finger's starting point, which must not stop the sheet.
    let freeze_id = Id::NULL.with("phone-eq-freeze");
    if let Some(o) = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed())) {
        ctx.data_mut(|d| d.insert_temp(freeze_id, drag_rects.iter().any(|r| r.contains(o))));
    }
    let freeze = ctx.input(|i| i.pointer.any_down()) && ctx.data(|d| d.get_temp::<bool>(freeze_id)).unwrap_or(false);
    let mut new_drag_rects = [Rect::NOTHING; 4];

    let sheet_open = open;
    let interactive = sheet_open && !sub_open;
    let glass = super::player::has_backdrop(ctx);
    let mut eq = app.opts.eq;
    let (simple, name, mut tone) = (app.opts.eq_simple(), app.opts.eq_name(), app.opts.eq_tone);
    let mut advanced = false;

    super::sheet::full_sheet(ctx, t, "eq-sheet", &mut open, freeze, sub_open, |ui| {
        let was_inert = super::scroll::set_inert(ctx, !interactive);
        super::scroll::mute(ui);

        let w = ui.available_width();

        // 1. Header row: title, reset pill, and master switch.
        let (hdr, _) = ui.allocate_exact_size(vec2(w, if simple { 46. } else { 40. }), Sense::hover());
        ui.painter().text(pos2(hdr.min.x + 2., hdr.center().y - 9.), Align2::LEFT_CENTER, "Equalizer", font_w(20., Weight::Bold), t.tx);
        ui.painter().text(pos2(hdr.min.x + 2., hdr.center().y + 13.), Align2::LEFT_CENTER, &name, font(13.), t.tm);

        super::controls::switch(ui, t, "phone-eq-on", hdr.max.x, hdr.center().y, &mut eq.on);

        let reset_rect = Rect::from_min_size(pos2(hdr.max.x - 52. - 10. - 64., hdr.center().y - 16.), vec2(64., 32.));
        if simple {
            if tone != Tone::default() {
                let hit = press(ui, "phone-eq-reset", reset_rect);
                ui.painter().text(reset_rect.center(), Align2::CENTER_CENTER, "Reset", font_w(13., Weight::Semi), if hit.is_pointer_button_down_on() { t.tx } else { t.tm });
                if hit.clicked() {
                    tone = Tone::default();
                    haptic(Haptic::Confirm);
                }
            }
            ui.add_space(12.);
            ui.scope(|ui| {
                if !eq.on {
                    ui.multiply_opacity(0.5);
                }
                (new_drag_rects[0], new_drag_rects[1]) = draw_simple(ui, t, w, &mut tone, interactive, glass);
                let (hint, _) = ui.allocate_exact_size(vec2(w, 44.), Sense::hover());
                let text = "Advanced controls in Settings \u{203a}";
                let r = Rect::from_center_size(hint.center(), vec2(text_w(ui.painter(), text, font(13.)) + 24., 44.));
                let hit = press(ui, "phone-eq-advanced", r);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font(13.), if hit.is_pointer_button_down_on() { t.tx } else { t.tm });
                advanced = hit.clicked();
            });
            super::scroll::set_inert(ctx, was_inert);
            return;
        }
        let reset_hit = if crate::glass::liquid_on() {
            super::liquid::pill_button(ui, t, "phone-eq-reset", reset_rect, "Reset", super::liquid::MaterialKind::Regular, None, t.tx, 13.)
        } else {
            let hit = press(ui, "phone-eq-reset", reset_rect);
            let reset_bg = if glass {
                t.tx.gamma_multiply(if hit.is_pointer_button_down_on() { 0.18 } else { 0.10 })
            } else if hit.is_pointer_button_down_on() {
                t.s3.lerp_to_gamma(t.tx, 0.1)
            } else {
                t.s3
            };
            ui.painter().rect_filled(reset_rect, rad(16.), reset_bg);
            ui.painter().text(reset_rect.center(), Align2::CENTER_CENTER, "Reset", font_w(13., Weight::Semi), t.tx);
            hit
        };
        if reset_hit.clicked() {
            eq = Eq { on: eq.on, ..Eq::default() };
            haptic(Haptic::Confirm);
        }

        // 2. Presets strip.
        ui.add_space(6.);
        let (lbl_r, _) = ui.allocate_exact_size(vec2(w, 18.), Sense::hover());
        ui.painter().text(pos2(lbl_r.min.x + 4., lbl_r.center().y), Align2::LEFT_CENTER, "PRESETS", font_w(11.5, Weight::Semi), if glass { t.tm } else { t.tf });
        ui.add_space(4.);
        draw_presets(ui, t, app, &mut st, &mut eq, w, glass);

        // 3. 10-band Graphic EQ card.
        ui.add_space(12.);
        new_drag_rects[0] = draw_fader_card(ui, t, w, &mut eq, interactive, glass);

        // 4. Effects card.
        ui.add_space(14.);
        let (fx_lbl, _) = ui.allocate_exact_size(vec2(w, 18.), Sense::hover());
        ui.painter().text(pos2(fx_lbl.min.x + 4., fx_lbl.center().y), Align2::LEFT_CENTER, "EFFECTS", font_w(11.5, Weight::Semi), if glass { t.tm } else { t.tf });
        ui.add_space(4.);
        let (k0, k1, sl_rect) = draw_effects_card(ui, t, w, &mut eq, interactive, glass);
        new_drag_rects[1] = k0;
        new_drag_rects[2] = k1;
        new_drag_rects[3] = sl_rect;

        super::scroll::set_inert(ctx, was_inert);
    });

    ctx.data_mut(|d| d.insert_temp(drag_rects_id, new_drag_rects));
    app.eq_set(eq, tone);
    if advanced {
        open = false;
        haptic(Haptic::Tick);
        app.show_setting(ctx, crate::settings::Tab::Sound, "Advanced equalizer");
    }

    // Child sheets rendered after the EQ sheet so they appear on top.
    draw_save_sheet(ctx, t, app, &mut st);
    draw_delete_sheet(ctx, t, app, &mut st);

    ctx.data_mut(|d| d.insert_temp(open_id, open));
    ST.with(|s| *s.borrow_mut() = st);
}

/// The pad and the bass slider; returns the rects that own their drags.
fn draw_simple(ui: &mut Ui, t: &Theme, w: f32, tone: &mut Tone, interactive: bool, glass: bool) -> (Rect, Rect) {
    let was = *tone;
    let pad = ui.add_enabled_ui(interactive, |ui| crate::eq_pad::show(ui, t, w, tone)).inner;
    let own = pad.rect.intersect(ui.clip_rect());
    if interactive && own.is_positive() {
        super::scroll::keep(ui.ctx(), own);
        super::scroll::keep_vertical(ui.ctx(), own);
    }
    if (was.x != 0. && tone.x == 0.) || (was.y != 0. && tone.y == 0.) {
        haptic(Haptic::Tick);
    }
    let (row, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
    draw_touch_slider(ui, t, "low", row, "Bass boost", &mut tone.low, RANGE, 0.1, 1.0, interactive, glass, &|v| if v == 0. { "Off".into() } else { format!("+{v:.1} dB") });
    (own, row.intersect(ui.clip_rect()))
}

fn paint_card(p: &egui::Painter, t: &Theme, card: Rect, glass: bool) {
    if glass {
        p.rect_filled(card, rad(20.), t.tx.gamma_multiply(0.06));
        p.rect_stroke(card, rad(20.), Stroke::new(1., t.tx.gamma_multiply(0.08)), egui::StrokeKind::Inside);
    } else {
        p.rect_filled(card, rad(20.), t.s1);
    }
}

fn draw_presets(ui: &mut Ui, t: &Theme, app: &App, st: &mut St, eq: &mut Eq, w: f32, glass: bool) {
    let ctx = ui.ctx().clone();
    let (strip, _) = ui.allocate_exact_size(vec2(w, TILE_H), Sense::hover());
    let n = 1 + app.opts.eq_presets.len() + PRESETS.len();
    let content_w = n as f32 * (TILE_W + GAP) - GAP;
    let max_off = (content_w - strip.width()).max(0.);

    let sp = super::scroll::strip_modal(&ctx, Id::unique("phone-eq-strip"), strip);
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    if sp.touched {
        st.strip_fling = Default::default();
    }
    if sp.dragging {
        st.strip_off = super::home::band(super::home::band(st.strip_off, max_off, true) - sp.dx, max_off, false);
    } else {
        if sp.up {
            st.strip_fling = super::scroll::Spline::new(-sp.vx);
        }
        if st.strip_fling.v != 0. {
            st.strip_off += st.strip_fling.step(dt);
            ctx.request_repaint();
        }
        if ui.is_enabled() && ui.rect_contains_pointer(strip) {
            let d = ctx.input(|i| i.smooth_scroll_delta);
            if d.x != 0. || d.y != 0. {
                st.strip_off = (st.strip_off - (d.x + d.y)).clamp(0., max_off);
                st.strip_fling = Default::default();
            }
        }
        let to = st.strip_off.clamp(0., max_off);
        if (st.strip_off - to).abs() > 0.2 {
            st.strip_off += (to - st.strip_off) * (1. - (-14. * dt).exp());
            st.strip_fling = Default::default();
            ctx.request_repaint();
        } else {
            st.strip_off = to;
        }
    }

    let lp_id = Id::NULL.with("phone-eq-preset-lp");
    let mut lp_fired_at: Option<f64> = ctx.data(|d| d.get_temp(lp_id));
    let (now, down, press_t0, origin, cur_pos) = ctx.input(|i| (i.time, i.pointer.any_down(), i.pointer.press_start_time(), i.pointer.press_origin(), i.pointer.latest_pos()));
    if !down && lp_fired_at.is_some() && press_t0 != lp_fired_at {
        lp_fired_at = None;
    }

    let sp_paint = ui.painter().with_clip_rect(strip.intersect(ui.clip_rect()));
    let user_len = app.opts.eq_presets.len();

    for idx in 0..n {
        let tile = Rect::from_min_size(pos2(strip.min.x + idx as f32 * (TILE_W + GAP) - st.strip_off, strip.min.y), vec2(TILE_W, TILE_H));
        if !tile.intersects(strip) {
            continue;
        }
        let hitbox = tile.intersect(strip);
        if idx == 0 {
            let hit = press(ui, "phone-eq-tile-save", hitbox);
            let bg = if glass {
                t.tx.gamma_multiply(if hit.is_pointer_button_down_on() { 0.12 } else { 0.06 })
            } else if hit.is_pointer_button_down_on() {
                t.s3
            } else {
                t.s1
            };
            sp_paint.rect_filled(tile, rad(14.), bg);
            sp_paint.text(tile.center() - vec2(0., 8.), Align2::CENTER_CENTER, "+", font_w(24., Weight::Medium), t.tm);
            sp_paint.text(pos2(tile.center().x, tile.max.y - 13.), Align2::CENTER_CENTER, "Save preset", font_w(11.5, Weight::Medium), t.tm);
            if hit.clicked() && !sp.dragging && !sp.up {
                st.save_open = true;
                st.save_name.clear();
                st.save_focus = true;
            }
            continue;
        }

        let (name, bands, is_user, user_idx) = if idx - 1 < user_len {
            let u = idx - 1;
            (app.opts.eq_presets[u].0.as_str(), app.opts.eq_presets[u].1, true, u)
        } else {
            let b = idx - 1 - user_len;
            (PRESETS[b].0, PRESETS[b].1, false, b)
        };
        let chosen = bands == eq.bands;
        let hit = press(ui, ("phone-eq-tile", is_user, user_idx), hitbox);

        let bg = if glass {
            if chosen {
                t.ax.gamma_multiply(0.24)
            } else if hit.is_pointer_button_down_on() {
                t.tx.gamma_multiply(0.12)
            } else {
                t.tx.gamma_multiply(0.06)
            }
        } else if chosen {
            t.axc
        } else if hit.is_pointer_button_down_on() {
            t.s3
        } else {
            t.s1
        };
        sp_paint.rect_filled(tile, rad(14.), bg);
        if chosen {
            sp_paint.rect_stroke(tile, rad(14.), Stroke::new(1.5, t.ax), egui::StrokeKind::Inside);
        }
        mini_curve(
            &sp_paint,
            Rect::from_min_max(tile.min + vec2(10., 8.), pos2(tile.max.x - 10., tile.max.y - 24.)),
            &bands,
            if chosen { t.ax } else { t.tm },
        );
        trunc(&sp_paint, pos2(tile.min.x + 10., tile.max.y - 13.), TILE_W - 20., name, font_w(11.5, Weight::Medium), if chosen { t.tx } else { t.tm });

        if is_user && ui.is_enabled() && down && !sp.dragging {
            if let (Some(t0), Some(o), Some(pos)) = (press_t0, origin, cur_pos) {
                if ui.clip_rect().contains(o) && hitbox.contains(o) && (pos - o).length() <= 8. && lp_fired_at != Some(t0) {
                    let held_for = now - t0;
                    if held_for >= 0.45 {
                        st.delete_idx = Some(user_idx);
                        st.delete_name = name.to_string();
                        haptic(Haptic::Heavy);
                        lp_fired_at = Some(t0);
                    } else {
                        ctx.request_repaint_after(Duration::from_secs_f64((0.45 - held_for).max(0.01)));
                    }
                }
            }
        }

        let long_for_this_press = press_t0.is_some() && lp_fired_at == press_t0;
        if hit.clicked() && !sp.dragging && !sp.up && !long_for_this_press {
            eq.bands = bands;
            haptic(Haptic::Tick);
        }
    }

    ctx.data_mut(|d| match lp_fired_at {
        Some(t0) => {
            d.insert_temp(lp_id, t0);
        }
        None => {
            d.remove::<f64>(lp_id);
        }
    });

    if !glass {
        let fade_w = 32.;
        if st.strip_off > 1. {
            fade(&sp_paint, Rect::from_min_size(strip.min, vec2(fade_w, TILE_H)), t.s2, true);
        }
        if st.strip_off < max_off - 1. {
            fade(&sp_paint, Rect::from_min_size(pos2(strip.max.x - fade_w, strip.min.y), vec2(fade_w, TILE_H)), t.s2, false);
        }
    }

    if !app.opts.eq_presets.is_empty() {
        ui.add_space(6.);
        let (hr, _) = ui.allocate_exact_size(vec2(w, 16.), Sense::hover());
        ui.painter().text(pos2(hr.min.x + 4., hr.center().y), Align2::LEFT_CENTER, "Long-press a saved preset to delete", font(12.), if glass { t.tm } else { t.tf });
    }
}

fn draw_fader_card(ui: &mut Ui, t: &Theme, w: f32, eq: &mut Eq, interactive: bool, glass: bool) -> Rect {
    let ctx = ui.ctx().clone();
    let (card, _) = ui.allocate_exact_size(vec2(w, 246.), Sense::hover());
    paint_card(ui.painter(), t, card, glass);

    let faders = Rect::from_min_max(pos2(card.min.x + 12. + 26., card.min.y + 14.), pos2(card.max.x - 12., card.min.y + 14. + 196.));
    let (top, bot) = (faders.min.y + 10., faders.max.y - 10.);
    let y_of = |db: f32| bot - (db + RANGE) / (2. * RANGE) * (bot - top);
    let pitch = faders.width() / BANDS as f32;
    let cx = |i: f32| faders.min.x + pitch * (i + 0.5);

    let (ink, soft) = if eq.on { (t.ax, t.ax.gamma_multiply(0.16)) } else { (t.tf, t.tf.gamma_multiply(0.12)) };

    // Gridlines and left axis labels.
    {
        let p = ui.painter();
        let zero_col = if glass { t.tx.gamma_multiply(0.22) } else { t.s3 };
        let minor_col = if glass { t.tx.gamma_multiply(0.09) } else { t.s3.gamma_multiply(0.5) };
        for db in [RANGE, RANGE / 2., 0., -RANGE / 2., -RANGE] {
            let gy = y_of(db);
            let zero = db == 0.;
            p.rect_filled(Rect::from_min_max(pos2(faders.min.x, gy - 0.5), pos2(faders.max.x, gy + 0.5)), 0., if zero { zero_col } else { minor_col });
            if db.abs() == RANGE || zero {
                let lbl = if db > 0. { "+12" } else if db < 0. { "-12" } else { "0" };
                p.text(pos2(faders.min.x - 6., gy), Align2::RIGHT_CENTER, lbl, font(11.), if glass { t.tm } else { t.tf });
            }
        }
    }

    // Touch interaction locked to one band per press, dragging relative to the band's starting value.
    let active_band_id = Id::NULL.with("phone-eq-active-band");
    let last_tap_id = Id::NULL.with("phone-eq-band-tap");
    let mut band_drag: Option<BandDrag> = ctx.data(|d| d.get_temp(active_band_id));

    if interactive && ui.is_enabled() {
        let (pressed, down, origin, latest_pos, now) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.press_origin(), i.pointer.latest_pos(), i.time));
        if !down {
            band_drag = None;
        }
        if pressed {
            if let Some(o) = origin.filter(|o| ui.clip_rect().contains(*o) && faders.contains(*o)) {
                let idx = (((o.x - faders.min.x) / pitch).floor() as isize).clamp(0, (BANDS - 1) as isize) as usize;
                let last_tap: Option<(usize, f64)> = ctx.data(|d| d.get_temp(last_tap_id));
                if last_tap.is_some_and(|(li, lt)| li == idx && now - lt <= 0.32) {
                    eq.bands[idx] = 0.;
                    haptic(Haptic::Notch);
                    ctx.data_mut(|d| {
                        d.remove::<(usize, f64)>(last_tap_id);
                    });
                    band_drag = None;
                } else {
                    ctx.data_mut(|d| {
                        d.insert_temp(last_tap_id, (idx, now));
                    });
                    band_drag = Some(BandDrag { idx, start_y: o.y, start_val: eq.bands[idx] });
                }
            }
        }
        if down {
            if let (Some(drag), Some(pos)) = (band_drag.as_mut(), latest_pos) {
                let unclamped = drag.start_val + (drag.start_y - pos.y) / (bot - top) * 2. * RANGE;
                if unclamped > RANGE {
                    drag.start_y = pos.y;
                    drag.start_val = RANGE;
                } else if unclamped < -RANGE {
                    drag.start_y = pos.y;
                    drag.start_val = -RANGE;
                }
                let raw = unclamped.clamp(-RANGE, RANGE);
                let step = (raw * 2.).round() / 2.;
                let next = if step.abs() < 0.75 { 0. } else { step };
                let prev = eq.bands[drag.idx];
                if next != prev {
                    if (next == 0. && prev != 0.) || (next.abs() == RANGE && prev.abs() != RANGE) {
                        haptic(Haptic::Notch);
                    } else if next.fract() == 0.0 {
                        haptic(Haptic::Detent);
                    }
                    eq.bands[drag.idx] = next;
                }
            }
        }
    } else {
        band_drag = None;
    }

    ctx.data_mut(|d| match band_drag {
        Some(drag) => {
            d.insert_temp(active_band_id, drag);
        }
        None => {
            d.remove::<BandDrag>(active_band_id);
        }
    });
    let active_band = band_drag.map(|d| d.idx);

    // Tracks and zero-to-value fills.
    let p = ui.painter();
    for i in 0..BANDS {
        let (bx, v) = (cx(i as f32), eq.bands[i]);
        let live = active_band == Some(i);
        let trk = if glass {
            t.tx.gamma_multiply(if live { 0.28 } else { 0.20 })
        } else {
            t.s3.gamma_multiply(if live { 1. } else { 0.7 })
        };
        p.rect_filled(Rect::from_min_max(pos2(bx - 2., top), pos2(bx + 2., bot)), rad(2.), trk);
        let (y0, y1) = (y_of(0.), y_of(v));
        p.rect_filled(Rect::from_min_max(pos2(bx - 2., y0.min(y1)), pos2(bx + 2., y0.max(y1))), rad(2.), ink.gamma_multiply(0.55));
    }

    // Combined frequency response curve.
    let cols: Vec<f32> = (0..=96).map(|n| n as f32 / 96. * (BANDS - 1) as f32).collect();
    let hz: Vec<f32> = cols.iter().map(|c| FREQS[0] * 2f32.powf(*c)).collect();
    let db = eq.response(&hz);
    let pts: Vec<_> = cols
        .iter()
        .zip(&db)
        .map(|(c, d)| pos2(cx(*c), y_of(if d.is_finite() { d.clamp(-RANGE, RANGE) } else { 0. })))
        .collect();
    let zero_y = y_of(0.);
    let cp = p.with_clip_rect(faders.intersect(ui.clip_rect()));
    for seg in pts.windows(2) {
        cp.add(egui::Shape::convex_polygon(vec![seg[0], seg[1], pos2(seg[1].x, zero_y), pos2(seg[0].x, zero_y)], soft, Stroke::NONE));
    }
    cp.add(egui::epaint::PathShape::line(pts, Stroke::new(2., ink)));

    // Fader caps (liquid lens droplets when lifted) and frequency labels.
    let cap_w = (pitch - 8.).clamp(16., 22.);
    if crate::glass::liquid_on() {
        let rest = vec2(cap_w, 18.);
        let lifted = vec2((cap_w + 8.).min(28.), 34.);
        let mut frames = [(egui::Pos2::ZERO, super::liquid::ThumbFrame {
            size: rest,
            base: rest,
            lift: 0.,
            bend: 0.,
            at_rest: true,
        }); BANDS];
        for i in 0..BANDS {
            let (bx, v) = (cx(i as f32), eq.bands[i]);
            let live = active_band == Some(i);
            let tid = Id::NULL.with(("phone-eq-band-thumb", i));
            let mut thumb: super::liquid::Thumb = ctx.data(|d| d.get_temp(tid)).unwrap_or_default();
            let rel_y = y_of(v) - faders.min.y;
            if !thumb.pos.started {
                thumb.pos.set(rel_y);
            }
            let follow = if live {
                super::liquid::Tuning::new(0.085, 0.92)
            } else {
                super::liquid::Tuning::new(0.30, 0.82)
            };
            let mut f = thumb.step(&ctx, rel_y, follow, live, vec2(rest.y, rest.x), vec2(lifted.y, lifted.x));
            f.size = vec2(f.size.y, f.size.x);
            f.base = vec2(f.base.y, f.base.x);
            let c = pos2(bx, faders.min.y + thumb.pos.value);
            ctx.data_mut(|d| d.insert_temp(tid, thumb));
            frames[i] = (c, f);
            p.text(pos2(bx, faders.max.y + 13.), Align2::CENTER_CENTER, LABELS[i], font_w(11.5, if live { Weight::Bold } else { Weight::Medium }), if live { t.tx } else { t.tm });
        }

        let draw_cap = |i: usize| {
            let (c, f) = frames[i];
            let cap = Rect::from_center_size(c, f.size);
            super::liquid::draw_thumb_lens(p, t, cap, &f, ink, 1.0);
            let line_a = (1.0 - f.lift * 1.4).clamp(0.0, 1.0);
            if line_a > 0.01 {
                let notch = (if eq.on { t.on_ax } else { t.s1 }).gamma_multiply(line_a);
                p.line_segment([c - vec2(cap_w * 0.28, 0.), c + vec2(cap_w * 0.28, 0.)], Stroke::new(2., notch));
            }
        };
        for i in 0..BANDS {
            if active_band != Some(i) {
                draw_cap(i);
            }
        }
        if let Some(i) = active_band {
            draw_cap(i);
            let (bx, v) = (cx(i as f32), eq.bands[i]);
            let cy_cap = frames[i].0.y;
            let txt = format!("{v:+.1} dB");
            let fnt = font_w(12., Weight::Semi);
            let tw = text_w(p, &txt, fnt.clone()) + 16.;
            let pill_x = bx.clamp(card.min.x + 8. + tw / 2., card.max.x - 8. - tw / 2.);
            let pill_y = (cy_cap - 44.).max(card.min.y + 16.);
            let tag = Rect::from_center_size(pos2(pill_x, pill_y), vec2(tw, 24.));
            let corner = crate::glass::capsule((tag.width(), tag.height()));
            super::liquid::surface(p, t, tag, corner, tag.height() * 0.5, super::liquid::MaterialKind::Thick, 1.0, None, None);
            p.text(tag.center(), Align2::CENTER_CENTER, txt, fnt, t.tx);
        }
    } else {
        for i in 0..BANDS {
            let (bx, v) = (cx(i as f32), eq.bands[i]);
            let live = active_band == Some(i);
            let c = pos2(bx, y_of(v));
            let cap = Rect::from_center_size(c, vec2(cap_w, 18.));
            p.rect_filled(cap, rad(6.), ink);
            p.line_segment([c - vec2(cap_w * 0.28, 0.), c + vec2(cap_w * 0.28, 0.)], Stroke::new(2., if eq.on { t.on_ax } else { t.s1 }));
            p.text(pos2(bx, faders.max.y + 13.), Align2::CENTER_CENTER, LABELS[i], font_w(11.5, if live { Weight::Bold } else { Weight::Medium }), if live { t.tx } else { t.tm });
        }

        // Floating dB pill drawn above the active cap so the finger never obscures it.
        if let Some(i) = active_band {
            let (bx, v) = (cx(i as f32), eq.bands[i]);
            let cy_cap = y_of(v);
            let txt = format!("{v:+.1} dB");
            let fnt = font_w(12., Weight::Semi);
            let tw = text_w(p, &txt, fnt.clone()) + 16.;
            let pill_x = bx.clamp(card.min.x + 8. + tw / 2., card.max.x - 8. - tw / 2.);
            let pill_y = (cy_cap - 44.).max(card.min.y + 16.);
            let tag = Rect::from_center_size(pos2(pill_x, pill_y), vec2(tw, 24.));
            p.rect_filled(tag, rad(12.), t.tx);
            p.text(tag.center(), Align2::CENTER_CENTER, txt, fnt, t.s0);
        }
    }

    faders.intersect(ui.clip_rect())
}

fn draw_effects_card(ui: &mut Ui, t: &Theme, w: f32, eq: &mut Eq, interactive: bool, glass: bool) -> (Rect, Rect, Rect) {
    let (card, _) = ui.allocate_exact_size(vec2(w, 284.), Sense::hover());
    paint_card(ui.painter(), t, card, glass);

    let mut inner = ui.new_child(UiBuilder::new().max_rect(card));
    inner.set_opacity(if eq.on { 1. } else { 0.55 });

    let ky = card.min.y + 52.;
    let k0 = draw_knob(&mut inner, t, "preamp", pos2(card.min.x + w * 0.25, ky), "Preamp", &mut eq.preamp, -RANGE, RANGE, 12, 0.5, interactive, glass, &|v| format!("{v:+.1} dB"));
    let k1 = draw_knob(&mut inner, t, "balance", pos2(card.min.x + w * 0.75, ky), "Balance", &mut eq.balance, -1., 1., 10, 0.1, interactive, glass, &|v| match (v * 100.).round() as i32 {
        0 => "Centre".to_string(),
        n if n < 0 => format!("L {}", -n),
        n => format!("R {n}"),
    });

    let div_y = card.min.y + 138.;
    let div_col = if glass { t.tx.gamma_multiply(0.12) } else { t.s3 };
    inner.painter().rect_filled(Rect::from_min_size(pos2(card.min.x + 16., div_y), vec2(card.width() - 32., 1.)), 0., div_col);

    let r0 = Rect::from_min_size(pos2(card.min.x + 16., div_y + 8.), vec2(card.width() - 32., 42.));
    let r1 = Rect::from_min_size(pos2(card.min.x + 16., div_y + 8. + 42.), vec2(card.width() - 32., 42.));
    let r2 = Rect::from_min_size(pos2(card.min.x + 16., div_y + 8. + 84.), vec2(card.width() - 32., 46.));

    draw_touch_slider(&mut inner, t, "bass", r0, "Bass boost", &mut eq.bass, RANGE, 0.1, 1.0, interactive, glass, &|v| if v == 0. { "Off".into() } else { format!("+{v:.1} dB") });
    draw_touch_slider(&mut inner, t, "spatial", r1, "Spatial", &mut eq.spatial, 1., 0.01, 0.1, interactive, glass, &|v| if v == 0. { "Off".into() } else { format!("{:.0}%", v * 100.) });

    inner.painter().text(pos2(r2.min.x, r2.center().y), Align2::LEFT_CENTER, "Loudness", font_w(14., Weight::Medium), t.tx);
    super::controls::switch(&inner, t, "phone-eq-loud", r2.max.x, r2.center().y, &mut eq.loud);

    let clip = ui.clip_rect();
    (k0.intersect(clip), k1.intersect(clip), Rect::from_min_max(r0.min, r1.max).intersect(clip))
}

fn draw_knob(ui: &mut Ui, t: &Theme, key: &str, c: egui::Pos2, name: &str, v: &mut f32, lo: f32, hi: f32, ticks: usize, step: f32, interactive: bool, glass: bool, show: &dyn Fn(f32) -> String) -> Rect {
    const R: f32 = 36.;
    let ctx = ui.ctx().clone();
    let hit_rect = Rect::from_center_size(c, vec2(2. * R + 16., 2. * R + 16.));
    let zero = (lo + hi) / 2.;
    let sweep = 135f32.to_radians();
    let kid = Id::NULL.with(("phone-eq-knob", key));
    let mut st = ctx.data(|d| d.get_temp::<KnobState>(kid)).unwrap_or_default();

    let hit_marker = |prev: f32, next: f32| {
        let m = |val: f32| (val - lo) / (hi - lo) * ticks as f32;
        let (a, b) = (m(prev), m(next));
        let eps = 1e-3;
        if (b - b.round()).abs() < eps && (a - b.round()).abs() >= eps {
            return true;
        }
        let (lo_m, hi_m) = if a < b { (a, b) } else { (b, a) };
        (lo_m + eps).floor() < (hi_m - eps).floor()
    };
    let knob_haptic = |prev: f32, next: f32| {
        if next == prev {
            return;
        }
        if (next == zero && prev != zero) || (next == lo && prev != lo) || (next == hi && prev != hi) {
            haptic(Haptic::Notch);
        } else if hit_marker(prev, next) {
            haptic(Haptic::Detent);
        }
    };
    let snap_val = |raw_val: f32| {
        if (raw_val - zero).abs() < step * 0.6 {
            zero
        } else {
            let snapped = ((raw_val / step).round() * step).clamp(lo, hi);
            (snapped * 100.).round() / 100.
        }
    };

    if interactive && ui.is_enabled() {
        let (pressed, down, origin, latest_pos, now) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.press_origin(), i.pointer.latest_pos(), i.time));
        if !down {
            st.active = false;
        }
        if pressed {
            if let Some(o) = origin.filter(|o| ui.clip_rect().contains(*o) && hit_rect.contains(*o)) {
                if now - st.last_tap <= 0.32 {
                    *v = zero;
                    haptic(Haptic::Notch);
                    st.last_tap = 0.;
                    st.active = false;
                } else {
                    st.last_tap = now;
                    st.active = true;
                    st.angle = -sweep + (*v - lo) / (hi - lo) * 2. * sweep;
                    let d = o - c;
                    st.last_raw = (d.length_sq() >= 16.).then(|| d.x.atan2(-d.y));
                }
            }
        }
        if down && st.active {
            if let Some(pos) = latest_pos {
                let d = pos - c;
                if d.length_sq() >= 16. {
                    let raw = d.x.atan2(-d.y);
                    if let Some(last) = st.last_raw {
                        let mut da = raw - last;
                        if da > std::f32::consts::PI {
                            da -= std::f32::consts::TAU;
                        } else if da < -std::f32::consts::PI {
                            da += std::f32::consts::TAU;
                        }
                        st.angle = (st.angle + da).clamp(-sweep, sweep);
                        let raw_val = lo + (st.angle + sweep) / (2. * sweep) * (hi - lo);
                        let prev = *v;
                        let next = snap_val(raw_val);
                        knob_haptic(prev, next);
                        *v = next;
                    }
                    st.last_raw = Some(raw);
                } else {
                    st.last_raw = None;
                }
            }
        } else if ui.rect_contains_pointer(hit_rect) {
            let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0. {
                let prev = *v;
                let next = snap_val((*v + wheel.signum() * step).clamp(lo, hi));
                knob_haptic(prev, next);
                *v = next;
            }
        }
    } else {
        st.active = false;
    }

    ctx.data_mut(|d| {
        d.insert_temp(kid, st);
    });

    let live = ctx.calm_bool(ui.scope_id().with(("phone-eq-knob-h", key)), st.active || ui.rect_contains_pointer(hit_rect), 0.12);
    let at = |a: f32, r: f32| c + vec2(a.sin(), -a.cos()) * r;
    let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
        let n = (((to - from).abs() / 0.05) as usize).max(2);
        (0..=n).map(|i| at(from + (to - from) * i as f32 / n as f32, R - 4.)).collect()
    };
    let angle = |val: f32| -sweep + (val - lo) / (hi - lo) * 2. * sweep;
    let (a, b) = (angle(zero).min(angle(*v)), angle(zero).max(angle(*v)));

    let track_col = if glass { t.tx.gamma_multiply(0.18) } else { t.s3 };
    let tick_unlit = if glass { t.tx.gamma_multiply(0.28) } else { t.tf.gamma_multiply(0.7) };
    let rim_col = if glass {
        t.tx.gamma_multiply(0.18 + 0.16 * live)
    } else {
        t.s3.lerp_to_gamma(t.tx, 0.1 + 0.14 * live)
    };
    let face_col = if glass {
        Color32::from_black_alpha(135).lerp_to_gamma(t.tx, 0.05)
    } else {
        t.s1.lerp_to_gamma(Color32::WHITE, 0.05)
    };

    let p = ui.painter();
    for i in 0..=ticks {
        let ta = -sweep + 2. * sweep * i as f32 / ticks as f32;
        let (mid, lit) = (i * 2 == ticks, ta >= a - 0.01 && ta <= b + 0.01 && b - a > 0.01);
        let col = if lit { t.ax } else if mid { t.tm } else { tick_unlit };
        p.line_segment([at(ta, R + 2.), at(ta, R + if mid { 7. } else { 5. })], Stroke::new(if mid { 2. } else { 1.5 }, col));
    }

    p.add(egui::epaint::PathShape::line(arc(-sweep, sweep), Stroke::new(4., track_col)));
    if b - a > 0.01 {
        p.add(egui::epaint::PathShape::line(arc(a, b), Stroke::new(9., t.ax.gamma_multiply(0.22 * live))));
        p.add(egui::epaint::PathShape::line(arc(a, b), Stroke::new(4., t.ax)));
    }

    let rb = R - 11.;
    if !glass {
        p.circle_filled(c, rb + 1.5, Color32::from_black_alpha(55));
    }
    p.circle_filled(c, rb - 0.75, face_col);
    p.circle_stroke(c, rb - 0.75, Stroke::new(1.5, rim_col));
    let (ang, off) = (angle(*v), (*v - zero).abs() > 1e-3);
    let ink = if off { t.ax } else { t.tx };
    pill_segment(p, at(ang, 7.), at(ang, rb - 8.), 1.75, ink);

    p.text(pos2(c.x, c.y + R + 15.), Align2::CENTER_CENTER, show(*v), font_w(12.5, Weight::Semi), t.tx);
    p.text(pos2(c.x, c.y + R + 32.), Align2::CENTER_CENTER, name, font(12.), t.tm);

    hit_rect
}

fn draw_touch_slider(ui: &mut Ui, t: &Theme, key: &str, row: Rect, name: &str, v: &mut f32, hi: f32, step: f32, detent_step: f32, interactive: bool, glass: bool, show: &dyn Fn(f32) -> String) {
    let track_l = row.min.x + 88.;
    let track_r = row.max.x - 64.;
    let cy = row.center().y;
    if crate::glass::liquid_on() {
        let p = ui.painter();
        p.text(pos2(row.min.x, cy), Align2::LEFT_CENTER, name, font_w(14., Weight::Medium), t.tx);
        p.text(pos2(row.max.x, cy), Align2::RIGHT_CENTER, show(*v), font_w(13., Weight::Semi), t.tm);

        let slider_rect = Rect::from_min_max(pos2(track_l, row.min.y), pos2(track_r, row.max.y));
        if interactive && ui.is_enabled() {
            let prev = *v;
            if super::liquid::slider(ui, t, ("phone-eq-slider", key), slider_rect, v, 0.0, hi, step) && *v < hi * 0.03 {
                *v = 0.0;
                if prev != 0.0 {
                    haptic(Haptic::Notch);
                }
            }
        } else {
            let mut dummy = *v;
            ui.scope(|ui| {
                ui.disable();
                super::liquid::slider(ui, t, ("phone-eq-slider", key), slider_rect, &mut dummy, 0.0, hi, step);
            });
        }
        return;
    }

    let ctx = ui.ctx().clone();
    let hit_rect = Rect::from_min_max(pos2(track_l - 12., row.min.y), pos2(track_r + 12., row.max.y));
    if interactive {
        let kr = hit_rect.intersect(ui.clip_rect());
        if kr.is_positive() {
            super::scroll::keep(&ctx, kr);
        }
    }

    let sid = Id::NULL.with(("phone-eq-slider", key));
    let mut st = ctx.data(|d| d.get_temp::<SliderState>(sid)).unwrap_or_default();

    if interactive && ui.is_enabled() {
        let (pressed, down, origin, latest_pos, now) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.press_origin(), i.pointer.latest_pos(), i.time));
        // Locked vertical, the touch is a scroll: let go for the rest of it.
        if !down || super::scroll::axis(&ctx) == Some(super::scroll::Axis::Vertical) {
            st.active = false;
        }
        if pressed {
            if let Some(o) = origin.filter(|o| ui.clip_rect().contains(*o) && hit_rect.contains(*o)) {
                if now - st.last_tap <= 0.32 {
                    *v = 0.;
                    haptic(Haptic::Notch);
                    st.last_tap = 0.;
                    st.active = false;
                } else {
                    st.last_tap = now;
                    st.active = true;
                    st.start_x = o.x;
                    st.start_val = *v;
                }
            }
        }
        if down && st.active {
            if let Some(pos) = latest_pos {
                let unclamped = st.start_val + (pos.x - st.start_x) / (track_r - track_l) * hi;
                if unclamped > hi {
                    st.start_x = pos.x;
                    st.start_val = hi;
                } else if unclamped < 0. {
                    st.start_x = pos.x;
                    st.start_val = 0.;
                }
                let raw = unclamped.clamp(0., hi);
                let next = if raw < hi * 0.03 { 0. } else { ((raw / step).round() * step).clamp(0., hi) };
                let prev = *v;
                if next != prev {
                    if (next == 0. && prev != 0.) || (next == hi && prev != hi) {
                        haptic(Haptic::Notch);
                    } else if ((next / detent_step) + 1e-4).floor() as i32 != ((prev / detent_step) + 1e-4).floor() as i32 {
                        haptic(Haptic::Detent);
                    }
                    *v = next;
                }
            }
        }
    } else {
        st.active = false;
    }

    ctx.data_mut(|d| {
        d.insert_temp(sid, st);
    });

    let p = ui.painter();
    p.text(pos2(row.min.x, cy), Align2::LEFT_CENTER, name, font_w(14., Weight::Medium), t.tx);
    p.text(pos2(row.max.x, cy), Align2::RIGHT_CENTER, show(*v), font_w(13., Weight::Semi), t.tm);

    let track_col = if glass { t.tx.gamma_multiply(0.18) } else { t.s3 };
    let thumb_x = track_l + (track_r - track_l) * (*v / hi).clamp(0., 1.);
    p.rect_filled(Rect::from_min_max(pos2(track_l, cy - 2.5), pos2(track_r, cy + 2.5)), rad(2.5), track_col);
    p.rect_filled(Rect::from_min_max(pos2(track_l, cy - 2.5), pos2(thumb_x, cy + 2.5)), rad(2.5), t.ax);
    p.circle_filled(pos2(thumb_x, cy), if st.active { 10. } else { 9. }, t.ax);
}

fn draw_save_sheet(ctx: &Context, t: &Theme, app: &mut App, st: &mut St) {
    let mut cancel = false;
    let mut save_now = false;

    super::sheet::sheet(ctx, t, "eq-save-sheet", &mut st.save_open, |ui| {
        super::sheet::title(ui, t, "Save preset");
        let w = ui.available_width();
        let (field, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
        let fid = ui.scope_id().with("eq-save-name");
        let focused = ui.memory(|m| m.has_focus(fid));
        if crate::glass::liquid_on() {
            let corner = crate::glass::rounded((field.width(), field.height()), 14.);
            let field_tint = if t.dark { t.tx.gamma_multiply(0.07) } else { t.s3.gamma_multiply(0.65) };
            super::liquid::surface(
                ui.painter(),
                t,
                field,
                corner,
                14.,
                super::liquid::MaterialKind::Regular,
                0.85,
                None,
                Some((field_tint, 0.0)),
            );
            if focused {
                ui.painter().rect_stroke(field, rad(14.), Stroke::new(2., t.ax), egui::StrokeKind::Inside);
            } else {
                ui.painter().rect_stroke(field, rad(14.), Stroke::new(1., t.tx.gamma_multiply(0.10)), egui::StrokeKind::Inside);
            }
        } else {
            let field_bg = if super::player::has_backdrop(ui.ctx()) { t.tx.gamma_multiply(0.08) } else { t.s3 };
            ui.painter().rect_filled(field, rad(14.), field_bg);
            if focused {
                ui.painter().rect_stroke(field, rad(14.), Stroke::new(2., t.ax), egui::StrokeKind::Inside);
            }
        }
        let inner = field.shrink2(vec2(16., 0.));
        let te = ui.put(
            inner,
            egui::TextEdit::singleline(&mut st.save_name)
                .id(fid)
                .frame(egui::Frame::NONE)
                .font(font(16.))
                .text_color(t.tx)
                .align(Align2::LEFT_CENTER)
                .hint_text(egui::RichText::new("My preset").color(t.tm))
                .desired_width(inner.width()),
        );
        super::ime::bind(ctx, &te, &mut st.save_name);
        if std::mem::take(&mut st.save_focus) {
            te.request_focus();
        }

        ui.add_space(12.);
        let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
        let (cancel_r, save_r) = (
            Rect::from_min_max(r.min, pos2(r.center().x - 5., r.max.y)),
            Rect::from_min_max(pos2(r.center().x + 5., r.min.y), r.max),
        );
        if super::sheet::button(ui, "Cancel", t.s3, t.tx, cancel_r) {
            cancel = true;
        }
        let can_save = !st.save_name.trim().is_empty();
        let enter = ui.input(|i| i.key_pressed(Key::Enter)) && (te.has_focus() || te.lost_focus());
        if (super::sheet::button(ui, "Save", if can_save { t.axc } else { t.s3 }, if can_save { t.tx } else { t.tf }, save_r) || enter) && can_save {
            save_now = true;
        }
    });

    if cancel {
        st.save_open = false;
    } else if save_now {
        let name = st.save_name.trim().to_string();
        let bands = app.opts.eq.bands;
        let list = &mut app.opts.eq_presets;
        if let Some(p) = list.iter_mut().find(|p| p.0 == name) {
            p.1 = bands;
            crate::toast::info("Preset saved");
        } else if list.len() < 32 {
            list.push((name, bands));
            crate::toast::info("Preset saved");
        } else {
            crate::toast::info("Preset limit reached");
        }
        st.save_open = false;
    }
}

fn draw_delete_sheet(ctx: &Context, t: &Theme, app: &mut App, st: &mut St) {
    if st.delete_idx.is_none() && !super::sheet::visible(ctx, "eq-del-sheet") {
        st.delete_name.clear();
        return;
    }
    let idx = st.delete_idx;
    let mut del_open = idx.is_some();
    let msg = if st.delete_name.is_empty() {
        String::new()
    } else {
        format!("Remove saved preset “{}”?", st.delete_name)
    };
    if super::sheet::confirm_sheet(ctx, t, "eq-del-sheet", &mut del_open, "Delete preset?", &msg, "Delete", crate::modal::Kind::Danger) == Some(true) {
        if let Some(i) = idx.filter(|i| *i < app.opts.eq_presets.len()) {
            app.opts.eq_presets.remove(i);
            haptic(Haptic::Confirm);
        }
    }
    if !del_open {
        st.delete_idx = None;
    }
}
