//! The simple equalizer's pad, shared by the desktop popup and the phone sheet: a dot grid whose lit dots draw the sound
//! between the middle row and the curve, each side in its own colour, with a small dot for a thumb.

use crate::eq::Tone;
use crate::gfx::{font_w, rad, Weight};
use crate::theme::{oklab_to_srgb, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Key, Modifiers, Rect, Response, Sense, Stroke, Ui};
use std::sync::OnceLock;

const COLS: usize = 25;
const ROWS: usize = 13;
/// The pad's drawing space (its aspect too), and the grid's margin in it.
const VIEW: egui::Vec2 = vec2(380., 236.);
const INSET: f32 = 22.;
/// Height of the label lines above and below the pad.
const ENDS: f32 = 30.;

pub fn height(w: f32) -> f32 {
    w * VIEW.y / VIEW.x + 2. * ENDS
}

/// The mix of the sides a place leans to (-1..1 each way); the middle is plain grey. Chroma and hue per side.
fn hue(x: f32, y: f32, dark: bool) -> Color32 {
    let (mut a, mut b) = (0., 0.);
    for ((c, h), w) in [(if x < 0. { (0.14, 65f32) } else { (0.13, 240.) }, x.abs()), (if y < 0. { (0.13, 160.) } else { (0.16, 355.) }, y.abs())] {
        let (sin, cos) = h.to_radians().sin_cos();
        a += c * w.powf(0.6) * cos;
        b += c * w.powf(0.6) * sin;
    }
    oklab_to_srgb(if dark { 0.8 } else { 0.55 }, a, b)
}

fn dots(dark: bool) -> &'static [Color32] {
    static DOTS: [OnceLock<Vec<Color32>>; 2] = [OnceLock::new(), OnceLock::new()];
    DOTS[dark as usize].get_or_init(|| (0..COLS * ROWS).map(|i| hue((i % COLS) as f32 / (COLS - 1) as f32 * 2. - 1., 1. - (i / COLS) as f32 / ((ROWS - 1) / 2) as f32, dark)).collect())
}

/// Lays out the labels and the pad, `w` wide and [`height`] tall. The response is the pad's, marked changed when the
/// tone moved. Drag anywhere, double-click to reset, arrow keys when focused.
pub fn show(ui: &mut Ui, t: &Theme, w: f32, tone: &mut Tone) -> Response {
    let (all, _) = ui.allocate_exact_size(vec2(w, height(w)), Sense::hover());
    let pad = Rect::from_min_max(pos2(all.min.x, all.min.y + ENDS), pos2(all.max.x, all.max.y - ENDS));
    let mut hit = ui.interact(pad, ui.scope_id().with("eq-pad"), Sense::click_and_drag());
    let k = w / VIEW.x;
    let span = VIEW - vec2(2. * INSET, 2. * INSET);
    let was = *tone;
    let snap = |v: f32| if v.abs() < 0.06 { 0. } else { v.clamp(-1., 1.) };
    if hit.double_clicked() {
        (tone.x, tone.y) = (0., 0.);
    } else if let (true, Some(pt)) = (hit.is_pointer_button_down_on() || hit.dragged(), hit.interact_pointer_pos()) {
        let at = (pt - pad.min) / k - vec2(INSET, INSET);
        (tone.x, tone.y) = (snap(at.x / span.x * 2. - 1.), snap(1. - at.y / span.y * 2.));
    }
    if hit.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(hit.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
        for (key, dx, dy) in [(Key::ArrowUp, 0., 0.1), (Key::ArrowDown, 0., -0.1), (Key::ArrowLeft, -0.1, 0.), (Key::ArrowRight, 0.1, 0.)] {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                (tone.x, tone.y) = (snap(tone.x + dx), snap(tone.y + dy));
            }
        }
    }
    if *tone != was {
        hit.mark_changed();
    }
    if hit.is_pointer_button_down_on() || hit.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if hit.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }

    let p = ui.painter();
    let fill = if crate::glass::liquid_on() {
        crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32)
    } else if crate::phone::player::has_backdrop(ui.ctx()) {
        t.tx.gamma_multiply(0.06)
    } else {
        t.s1
    };
    p.rect_filled(pad, rad(14.), fill);

    // In drawing units, so the dots keep their proportions at every width.
    let thumb = vec2(INSET, INSET) + vec2((tone.x + 1.) / 2. * span.x, (1. - tone.y) / 2. * span.y);
    let mid = ((ROWS - 1) / 2) as f32;
    let step = vec2(span.x / (COLS - 1) as f32, span.y / (ROWS - 1) as f32);
    let colors = dots(t.dark);
    for c in 0..COLS {
        let v = tone.at(c as f32 / (COLS - 1) as f32 * 9.);
        for r in 0..ROWS {
            let at = vec2(INSET + c as f32 * step.x, INSET + r as f32 * step.y);
            // Lit between the middle row and the curve, one row per dB.
            let up = mid - r as f32;
            let lit = if up == 0. { 1. } else { (v * up.signum() - up.abs() + 1.).clamp(0., 1.) };
            // Swelling near the thumb, and none right under it.
            let far = (at - thumb).length();
            let near = (-far * far / 900.).exp();
            let radius = ((far - 7.) / 8.).clamp(0., 1.) * (1.5 + 1.7 * lit + 2.4 * near);
            if radius > 0. {
                p.circle_filled(pad.min + at * k, radius * k, colors[r * COLS + c].gamma_multiply((0.24 + 0.7 * lit + 0.5 * near).min(1.)));
            }
        }
    }
    let knob = pad.min + thumb * k;
    p.circle_filled(knob, 7., t.tx);
    if hit.has_focus() {
        p.circle_stroke(knob, 12., Stroke::new(1.5, t.tx));
    }

    let font = font_w(13., Weight::Semi);
    let (top, bot) = (all.min.y + 12., all.max.y - 14.);
    for (text, x, y, lean, pos, align) in [
        ("Voices up", 0., 1., tone.y, pos2(all.center().x, top), Align2::CENTER_CENTER),
        ("Warmer", -1., 0., -tone.x, pos2(all.min.x, bot), Align2::LEFT_CENTER),
        ("Voices back", 0., -1., -tone.y, pos2(all.center().x, bot), Align2::CENTER_CENTER),
        ("Brighter", 1., 0., tone.x, pos2(all.max.x, bot), Align2::RIGHT_CENTER),
    ] {
        p.text(pos, align, text, font.clone(), hue(x, y, t.dark).gamma_multiply((0.8 + lean).clamp(0.8, 1.)));
    }
    hit
}
