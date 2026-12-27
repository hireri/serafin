//! The equalizer popup under the titlebar: a preset picker, ten faders drawn over the filters' real response, and the effects.

use crate::app::App;
use crate::eq::{Eq, Tone, BANDS, FREQS, PRESETS, RANGE};
use crate::gfx::*;
use crate::modal;
use crate::party::{btn, label};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Context, Id, Key, Modifiers, Rect, Sense, Stroke, Ui};

const W: f32 = 620.;
const PAD: f32 = 20.;
const SIMPLE_W: f32 = 392.;
/// Simple mode's header with its gap, the bass row, and the link to the advanced controls with the bottom margin.
const HEAD_H: f32 = 72.;
const ROW_H: f32 = 44.;
const HINT_H: f32 = 52.;
const FADERS_H: f32 = 210.;
/// Height of the preset strip, with its gap, between the header and the faders.
const STRIP: f32 = 96.;
const TILE_W: f32 = 88.;
const TILE_H: f32 = 78.;
const LABELS: [&str; BANDS] = ["31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

impl App {
    /// Toggles the popup from the titlebar button.
    pub(crate) fn toggle_eq(&mut self, ctx: &Context) {
        if self.eq_open.is_some() {
            self.eq_open = None;
        } else {
            (self.palette, self.ctx_menu, self.lib_menu, self.vol_open, self.party_open, self.me_menu) = (None, None, false, false, None, None);
            self.eq_open = Some(ctx.input(|i| i.time));
        }
    }

    pub(crate) fn eq_set(&mut self, eq: Eq, tone: Tone) {
        if eq != self.opts.eq || tone != self.opts.eq_tone {
            // An edit keeps the mode it was made in: resetting the advanced one must not turn it simple underfoot.
            self.opts.set_eq_simple(self.opts.eq_simple());
            (self.opts.eq, self.opts.eq_tone) = (eq, tone);
            self.pl.engine.set_eq(self.opts.eq_now());
        }
    }

    pub(crate) fn eq_popup(&mut self, ctx: &Context) {
        let liquid = crate::glass::liquid_on();
        let open = self.eq_open.is_some();
        if !liquid && !open {
            return;
        }
        let naming = self.eq_name.is_some();
        let (t, now) = (self.t, ctx.input(|i| i.time));
        let scr = ctx.content_rect();
        let simple = self.opts.eq_simple();
        let w = if simple { SIMPLE_W } else { W };
        let h = if simple { HEAD_H + crate::eq_pad::height(w - 2. * PAD) + ROW_H + HINT_H } else { 56. + STRIP + FADERS_H + 30. + 16. + 3. * 40. + 14. };
        let full_rect = crate::liquid::popover_anchor(scr, self.eq_btn, vec2(w, h));
        if open {
            let close_hit = !naming && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !full_rect.contains(p) && !self.eq_btn.contains(p)));
            if self.palette_live() || self.ctx_menu.is_some() || close_hit || (!naming && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
                self.eq_open = None;
                if !liquid {
                    return;
                }
            }
        }
        let open = self.eq_open.is_some();
        let (panel_rect, radius, presence, content_alpha, content_rect) = if liquid {
            let anchor = if self.eq_btn.is_positive() {
                self.eq_btn
            } else {
                Rect::from_min_size(pos2(full_rect.max.x - 32., full_rect.min.y - 36.), vec2(32., 32.))
            };
            let morph = crate::liquid::popup_morph(ctx, Id::unique("eq-popup"), open, anchor, full_rect, 18.);
            if !morph.live {
                return;
            }
            (morph.rect, morph.radius, morph.presence, morph.content_alpha, full_rect.translate(morph.content_offset))
        } else {
            let t0 = self.eq_open.unwrap();
            let k = if reduced_motion() { 1. } else { ease_out((((now - t0) / 0.14) as f32).min(1.)) };
            if k < 1. {
                ctx.request_repaint();
            }
            let r = full_rect.translate(vec2(0., 6. * (1. - k)));
            (r, 18., k, k, r)
        };
        let mut eq = self.opts.eq;
        let mut tone = self.opts.eq_tone;
        let mut advanced = false;
        let name = self.opts.eq_name();
        let mut save = false;
        let mut forget = None;
        let mut picked = None;
        let user: Vec<String> = self.opts.eq_presets.iter().map(|p| p.0.clone()).collect();
        if open {
            crate::phone::scroll::block(ctx, scr, true);
            crate::modal::popup(ctx, full_rect);
        }
        egui::Area::new(Id::unique("eq-popup"))
            .order(egui::Order::Foreground)
            .interactable(open)
            .fixed_pos(panel_rect.min)
            .show(ctx, |ui| {
                ui.allocate_rect(panel_rect, if open { Sense::click_and_drag() } else { Sense::hover() });
                if liquid {
                    let bg_p = ui.painter().clone().with_clip_rect(scr);
                    crate::liquid::popover_bg(&bg_p, &t, panel_rect, radius, presence);
                    if content_alpha <= 0.01 {
                        return;
                    }
                    ui.set_clip_rect(panel_rect.shrink(1.0).intersect(scr));
                } else {
                    let p = ui.painter().clone().with_clip_rect(scr);
                    shadow(&p, panel_rect, 18., 16, 44, 110);
                    p.rect_filled(panel_rect, rad(18.), t.s2);
                    p.rect_stroke(panel_rect, rad(18.), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
                }
                ui.set_opacity(content_alpha);
                let rect = content_rect;
                let p = if liquid { ui.painter().clone() } else { ui.painter().clone().with_clip_rect(scr) };
                crate::liquid::with_on_glass(liquid, || {
                    let (l, r) = (rect.min.x + PAD, rect.max.x - PAD);
                    let darkness = t.dark as u8 as f32;

                    if simple {
                        let cy = rect.min.y + 40.;
                        p.text(pos2(l, cy - 9.), Align2::LEFT_CENTER, "Equalizer", font_w(20., Weight::Bold), t.tx);
                        p.text(pos2(l, cy + 13.), Align2::LEFT_CENTER, &name, font(13.), t.tm);
                        crate::settings::toggle(ui, &t, "eq-on", r, cy, &mut eq.on);
                        if tone != Tone::default() && quiet_button(ui, &t, &p, "eq-reset", pos2(r - 74., cy), "Reset", 13.) {
                            tone = Tone::default();
                        }
                        ui.set_opacity(content_alpha * if eq.on { 1. } else { 0.5 });
                        let top = rect.min.y + HEAD_H;
                        let pad_r = Rect::from_min_size(pos2(l, top), vec2(r - l, crate::eq_pad::height(r - l)));
                        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(pad_r));
                        crate::eq_pad::show(&mut body, &t, pad_r.width(), &mut tone);
                        let y = pad_r.max.y + ROW_H / 2.;
                        p.text(pos2(l, y), Align2::LEFT_CENTER, "Bass boost", font_w(14., Weight::Medium), t.tx);
                        hslider(ui, &t, ("eq-sl", 1, 0), l + 98., r - 72., y, &mut tone.low, 0., RANGE, 0.);
                        let shown = if tone.low == 0. { "Off".into() } else { format!("+{:.1} dB", tone.low) };
                        p.text(pos2(r, y), Align2::RIGHT_CENTER, shown, font(13.), t.tm);
                        advanced = quiet_button(ui, &t, &p, "eq-advanced", pos2(rect.center().x, pad_r.max.y + ROW_H + 22.), "Advanced controls in Settings \u{203a}", 12.5);
                        return;
                    }

                    // Header: title, reset and the master switch.
                    let cy = rect.min.y + 32.;
                    icon(ui, icon!("eq"), pos2(l + 10., cy), 20., t.tx);
                    p.text(pos2(l + 28., cy - 8.), Align2::LEFT_CENTER, "Equalizer", font_w(16., Weight::Bold), t.tx);
                    p.text(pos2(l + 28., cy + 11.), Align2::LEFT_CENTER, &name, font(12.), t.tm);
                    crate::settings::toggle(ui, &t, "eq-on", r, cy, &mut eq.on);
                    let reset_r = Rect::from_min_size(pos2(r - if liquid { 44. } else { 40. } - 10. - 64., cy - 16.), vec2(64., 32.));
                    let reset_clicked = if liquid {
                        crate::liquid::desktop_pill_button(ui, &t, "eq-reset", reset_r, "Reset", None, t.tx, 13.).clicked()
                    } else {
                        btn(ui, &t, "eq-reset", reset_r, "Reset", false)
                    };
                    if reset_clicked {
                        eq = Eq { on: eq.on, ..Eq::default() };
                    }

                    // Preset strip: each preset is a tile showing the curve it makes. Wheel scrolls it sideways.
                    let strip = Rect::from_min_size(pos2(l, rect.min.y + 56.), vec2(r - l, TILE_H));
                    let user_start = 1;
                    let n = 1 + user.len() + PRESETS.len();
                    let max = (n as f32 * (TILE_W + 8.) - 8. - strip.width()).max(0.);
                    let sid = ui.scope_id().with("eq-strip");
                    let mut off = ui.data(|d| d.get_temp::<f32>(sid)).unwrap_or(0.);
                    if ui.rect_contains_pointer(strip) {
                        let d = ui.input(|i| i.smooth_scroll_delta);
                        off -= d.x + d.y;
                    }
                    off = off.clamp(0., max);
                    ui.data_mut(|d| d.insert_temp(sid, off));
                    let sp = p.with_clip_rect(strip.expand2(vec2(0., 4.)).intersect(panel_rect.shrink(1.0)).intersect(scr));
                    for idx in 0..n {
                        let tile = Rect::from_min_size(pos2(strip.min.x + idx as f32 * (TILE_W + 8.) - off, strip.min.y), vec2(TILE_W, TILE_H));
                        if !tile.intersects(strip) {
                            continue;
                        }
                        let hitbox = tile.intersect(strip);
                        if idx == 0 {
                            let hit = ui.interact(hitbox, ui.scope_id().with("eq-tile-save"), Sense::click());
                            if hit.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let tile_bg = if liquid {
                                if hit.hovered() {
                                    crate::liquid::SurfaceColors::glass_strong_fill(darkness)
                                } else {
                                    crate::liquid::SurfaceColors::glass_fill(darkness)
                                }
                            } else if hit.hovered() {
                                t.s3
                            } else {
                                t.s1
                            };
                            sp.rect_filled(tile, rad(12.), tile_bg);
                            sp.text(tile.center() - vec2(0., 8.), Align2::CENTER_CENTER, "+", font_w(24., Weight::Medium), t.tm);
                            sp.text(pos2(tile.center().x, tile.max.y - 13.), Align2::CENTER_CENTER, "Save preset", font_w(11.5, Weight::Medium), t.tm);
                            save |= hit.clicked();
                            continue;
                        }
                        let (name, bands, key) = if idx < user_start + user.len() {
                            let u = idx - user_start;
                            (user[u].as_str(), self.opts.eq_presets[u].1, 100 + u)
                        } else {
                            let b = idx - user_start - user.len();
                            (PRESETS[b].0, PRESETS[b].1, b)
                        };
                        let chosen = bands == eq.bands;
                        let hit = ui.interact(hitbox, ui.scope_id().with(("eq-tile", key)), Sense::click());
                        if hit.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let tile_bg = if chosen {
                            t.axc
                        } else if liquid {
                            if hit.hovered() {
                                crate::liquid::SurfaceColors::glass_strong_fill(darkness)
                            } else {
                                crate::liquid::SurfaceColors::glass_fill(darkness)
                            }
                        } else if hit.hovered() {
                            t.s3
                        } else {
                            t.s1
                        };
                        sp.rect_filled(tile, rad(12.), tile_bg);
                        if chosen {
                            sp.rect_stroke(tile, rad(12.), Stroke::new(1.5, t.ax), egui::StrokeKind::Inside);
                        }
                        mini_curve(&sp, Rect::from_min_max(tile.min + vec2(10., 8.), pos2(tile.max.x - 10., tile.max.y - 24.)), &bands, if chosen { t.ax } else { t.tm });
                        trunc(&sp, pos2(tile.min.x + 10., tile.max.y - 13.), TILE_W - 20., name, font_w(11.5, Weight::Medium), if chosen { t.tx } else { t.tm });
                        let mut gone = false;
                        if key >= 100 && hit.hovered() {
                            let x = Rect::from_center_size(pos2(tile.max.x - 13., tile.min.y + 13.), vec2(18., 18.));
                            let xr = ui.interact(x.intersect(strip), ui.scope_id().with(("eq-tile-x", key)), Sense::click());
                            sp.circle_filled(x.center(), 8., if xr.hovered() { t.tx } else { t.tf });
                            let c = x.center();
                            let ink = if xr.hovered() { t.s0 } else { t.s2 };
                            sp.line_segment([c + vec2(-2.5, -2.5), c + vec2(2.5, 2.5)], Stroke::new(1.5, ink));
                            sp.line_segment([c + vec2(-2.5, 2.5), c + vec2(2.5, -2.5)], Stroke::new(1.5, ink));
                            if xr.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if xr.clicked() {
                                forget = Some(key - 100);
                                gone = true;
                            }
                        }
                        if hit.clicked() && !gone {
                            picked = Some(key);
                        }
                    }
                    // Where more tiles wait, the strip melts into the panel instead of cutting a tile in half.
                    if !liquid {
                        let fade_w = 40.;
                        if off > 1. {
                            fade(&sp, Rect::from_min_size(strip.min, vec2(fade_w, TILE_H)), t.s2, true);
                        }
                        if off < max - 1. {
                            fade(&sp, Rect::from_min_size(pos2(strip.max.x - fade_w, strip.min.y), vec2(fade_w, TILE_H)), t.s2, false);
                        }
                    }

                    // Faders.
                    let area = Rect::from_min_max(pos2(l + 36., rect.min.y + 56. + STRIP), pos2(r, rect.min.y + 56. + STRIP + FADERS_H));
                    fader_bank(ui, &t, area, &mut eq);

                    // Effects: two knobs on the left, sliders and the loudness switch on the right.
                    let top = rect.min.y + 56. + STRIP + FADERS_H + 30. + 16.;
                    let sep_c = if liquid { crate::liquid::SurfaceColors::glass_separator(darkness) } else { t.s3 };
                    p.rect_filled(Rect::from_min_size(pos2(l, top - 10.), vec2(r - l, 1.)), 0., sep_c);
                    ui.set_opacity(content_alpha * if eq.on { 1. } else { 0.5 });
                    let balance = |v: f32| match (v * 100.).round() as i32 {
                        0 => "Centre".to_string(),
                        n if n < 0 => format!("L {}", -n),
                        n => format!("R {n}"),
                    };
                    knob(ui, &t, "eq-preamp", pos2(l + 65., top + 42.), "Preamp", &mut eq.preamp, -RANGE, RANGE, 12, &|v| format!("{v:+.1} dB"));
                    knob(ui, &t, "eq-balance", pos2(l + 195., top + 42.), "Balance", &mut eq.balance, -1., 1., 10, &balance);
                    p.rect_filled(Rect::from_min_size(pos2(l + 260., top + 4.), vec2(1., 108.)), 0., sep_c);
                    let sx = l + 292.;
                    let rows = |ui: &mut Ui, i: usize, name: &str, v: &mut f32, hi: f32, show: &dyn Fn(f32) -> String| {
                        let y = top + i as f32 * 40. + 20.;
                        p.text(pos2(sx, y), Align2::LEFT_CENTER, name, font_w(13., Weight::Medium), t.tm);
                        hslider(ui, &t, ("eq-sl", 0, i), sx + 90., r - 56., y, v, 0., hi, 0.);
                        p.text(pos2(r, y), Align2::RIGHT_CENTER, show(*v), font(12.), t.tx);
                    };
                    rows(ui, 0, "Bass boost", &mut eq.bass, RANGE, &|v| if v == 0. { "Off".into() } else { format!("+{v:.1} dB") });
                    rows(ui, 1, "Spatial", &mut eq.spatial, 1., &|v| if v == 0. { "Off".into() } else { format!("{:.0}%", v * 100.) });
                    let y = top + 2. * 40. + 20.;
                    p.text(pos2(sx, y), Align2::LEFT_CENTER, "Loudness", font_w(13., Weight::Medium), t.tm);
                    crate::settings::toggle(ui, &t, "eq-loud", r, y, &mut eq.loud);
                });
            });
        if open {
            if let Some(i) = picked {
                if i < 100 {
                    eq.bands = PRESETS[i].1;
                } else if let Some(p) = self.opts.eq_presets.get(i - 100) {
                    eq.bands = p.1;
                }
            }
            if let Some(i) = forget {
                self.opts.eq_presets.remove(i);
            }
            if save {
                self.eq_name = Some(String::new());
            }
            self.eq_set(eq, tone);
            if advanced {
                self.eq_open = None;
                self.show_setting(ctx, crate::settings::Tab::Sound, "Equalizer controls");
            }
        }
        self.eq_save_dialog(ctx);
    }

    fn eq_save_dialog(&mut self, ctx: &Context) {
        let Some(mut name) = self.eq_name.take() else { return };
        let t = self.t;
        let mut done = None;
        let dismissed = modal::show(ctx, &t, "eq-save", 360., |c| {
            c.title(icon!("eq"), "Save preset");
            c.field("eq-name", "Name", &mut name, "My preset");
            let ok = !name.trim().is_empty();
            done = c.actions("Save", modal::Kind::Primary, ok);
            if ok && modal::enter(c.ui.ctx()) {
                done = Some(true);
            }
        });
        match done {
            Some(true) => {
                let name = name.trim().to_string();
                let bands = self.opts.eq.bands;
                let list = &mut self.opts.eq_presets;
                if let Some(p) = list.iter_mut().find(|p| p.0 == name) {
                    p.1 = bands;
                } else if list.len() < 32 {
                    list.push((name, bands));
                } else {
                    crate::toast::info("Preset limit reached");
                }
            }
            Some(false) => {}
            None if dismissed => {}
            None => self.eq_name = Some(name),
        }
    }
}

/// A muted text button centred on `c`.
fn quiet_button(ui: &Ui, t: &Theme, p: &egui::Painter, key: &str, c: egui::Pos2, text: &str, size: f32) -> bool {
    let r = Rect::from_center_size(c, vec2(text_w(p, text, font(size)) + 20., 28.));
    let hit = ui.interact(r, ui.scope_id().with(key), Sense::click());
    if hit.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    p.text(c, Align2::CENTER_CENTER, text, font(size), if hit.hovered() || hit.has_focus() { t.tx } else { t.tm });
    hit.clicked()
}

/// Ten faders over the response curve. Drag or click a column to set it, double-click to zero it.
fn fader_bank(ui: &Ui, t: &Theme, area: Rect, eq: &mut Eq) {
    let p = ui.painter();
    let on = eq.on;
    let (ink, soft) = if on { (t.ax, t.ax.gamma_multiply(0.16)) } else { (t.tf, t.tf.gamma_multiply(0.12)) };
    let (top, bot) = (area.min.y + 10., area.max.y - 10.);
    let y_of = |db: f32| bot - (db + RANGE) / (2. * RANGE) * (bot - top);
    let pitch = area.width() / BANDS as f32;
    let cx = |i: f32| area.min.x + pitch * (i + 0.5);

    let liquid = crate::glass::liquid_on();
    let sep_c = if liquid { crate::liquid::SurfaceColors::glass_separator(t.dark as u8 as f32) } else { t.s3 };
    for db in [RANGE, RANGE / 2., 0., -RANGE / 2., -RANGE] {
        let y = y_of(db);
        let zero = db == 0.;
        p.rect_filled(Rect::from_min_max(pos2(area.min.x, y - 0.5), pos2(area.max.x, y + 0.5)), 0., if zero { sep_c } else { sep_c.gamma_multiply(0.5) });
        if db.abs() == RANGE || zero {
            p.text(pos2(area.min.x - 10., y), Align2::RIGHT_CENTER, format!("{db:+.0}").replace("+0", "0"), font(11.), t.tf);
        }
    }

    let mut over = None;
    let mut held_band = [false; BANDS];
    for i in 0..BANDS {
        let col = Rect::from_min_max(pos2(cx(i as f32) - pitch / 2., area.min.y), pos2(cx(i as f32) + pitch / 2., area.max.y + 24.));
        let hit = ui.interact(col, ui.scope_id().with(("eq-band", i)), Sense::click_and_drag());
        if hit.hovered() || hit.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            over = Some(i);
        }
        let held = hit.dragged() || hit.is_pointer_button_down_on();
        held_band[i] = held;
        if hit.double_clicked() {
            eq.bands[i] = 0.;
        } else if let (true, Some(pt)) = (held, hit.interact_pointer_pos()) {
            let db = ((bot - pt.y) / (bot - top) * 2. * RANGE - RANGE).clamp(-RANGE, RANGE);
            // Half-dB steps, with a pull toward zero so a flat band is easy to hit.
            let db = (db * 2.).round() / 2.;
            eq.bands[i] = if db.abs() < 0.75 { 0. } else { db };
        }
    }

    let oy = area.min.y;
    let mut thumbs: Vec<(crate::liquid::ThumbFrame, f32)> = Vec::with_capacity(if liquid { BANDS } else { 0 });
    if liquid {
        let ctx = ui.ctx().clone();
        let rest = vec2(24., 16.);
        let lifted = vec2(32., 24.);
        for i in 0..BANDS {
            let target = y_of(eq.bands[i]) - oy;
            let thumb_id = ui.scope_id().with(("eq-band-thumb", i));
            let mut d: crate::liquid::Thumb = ctx.data(|m| m.get_temp(thumb_id)).unwrap_or_default();
            if !d.pos.started {
                d.pos.set(target);
            }
            let held = held_band[i];
            let gap = (d.pos.value - target).abs() / lifted.y;
            let follow = if held {
                let k = ((gap - 0.4) / 1.2).clamp(0.0, 1.0);
                let st = k * k * (3.0 - 2.0 * k);
                crate::liquid::Tuning::new(0.085 + 0.16 * st, 0.92)
            } else {
                crate::liquid::Tuning::new(0.30, 0.82)
            };
            let mut f = d.step(&ctx, target, follow, held, vec2(rest.y, rest.x), vec2(lifted.y, lifted.x));
            f.size = vec2(f.size.y, f.size.x);
            f.base = vec2(f.base.y, f.base.x);
            ctx.data_mut(|m| m.insert_temp(thumb_id, d));
            thumbs.push((f, oy + d.pos.value));
        }
    }

    // Tracks, with the fill running from the zero line to the thumb.
    let track_bg = if liquid { crate::liquid::SurfaceColors::glass_strong_fill(t.dark as u8 as f32) } else { t.s3 };
    for i in 0..BANDS {
        let (x, v) = (cx(i as f32), eq.bands[i]);
        let live = over == Some(i);
        p.rect_filled(Rect::from_min_max(pos2(x - 2., top), pos2(x + 2., bot)), rad(2.), track_bg.gamma_multiply(if live { 1. } else { 0.7 }));
        let thumb_y = if liquid { thumbs[i].1 } else { y_of(v) };
        let (y0, y1) = (y_of(0.), thumb_y);
        p.rect_filled(Rect::from_min_max(pos2(x - 2., y0.min(y1)), pos2(x + 2., y0.max(y1))), rad(2.), ink.gamma_multiply(0.55));
    }

    // True response: the filters overlap, so it differs from the thumbs. Octaves sit one column apart.
    let cols: Vec<f32> = (0..=96).map(|n| n as f32 / 96. * (BANDS - 1) as f32).collect();
    let db = eq.response(&cols.iter().map(|c| FREQS[0] * 2f32.powf(*c)).collect::<Vec<_>>());
    let pts: Vec<_> = cols.iter().zip(&db).map(|(c, d)| pos2(cx(*c), y_of(if d.is_finite() { d.clamp(-RANGE, RANGE) } else { 0. }))).collect();
    // One quad per segment: the whole outline is concave, so a single filled polygon would triangulate badly.
    let zero = y_of(0.);
    let cp = p.with_clip_rect(area);
    for w in pts.windows(2) {
        cp.add(egui::Shape::convex_polygon(vec![w[0], w[1], pos2(w[1].x, zero), pos2(w[0].x, zero)], soft, Stroke::NONE));
    }
    cp.add(egui::epaint::PathShape::line(pts, Stroke::new(2., ink)));

    for i in 0..BANDS {
        let (x, v) = (cx(i as f32), eq.bands[i]);
        let live = over == Some(i);
        if liquid {
            let (f, ty) = &thumbs[i];
            let c = pos2(x, *ty);
            let cap = Rect::from_center_size(c, f.size);
            crate::liquid::draw_thumb_lens(p, t, cap, f, ink, 0.85);
            let grip_a = (1.0 - f.lift * 1.4).clamp(0.0, 1.0);
            if grip_a > 0.02 {
                p.line_segment([c - vec2(6., 0.), c + vec2(6., 0.)], Stroke::new(2., (if on { t.on_ax } else { t.s2 }).gamma_multiply(grip_a)));
            }
            p.text(pos2(x, area.max.y + 14.), Align2::CENTER_CENTER, LABELS[i], font_w(11.5, if live { Weight::Bold } else { Weight::Medium }), if live { t.tx } else { t.tm });
            if live {
                let txt = format!("{v:+.1}");
                let tw = text_w(p, &txt, font_w(11., Weight::Semi)) + 12.;
                let tag = Rect::from_center_size(pos2(x, (c.y - 24. - 4. * f.lift).max(area.min.y - 4.)), vec2(tw, 20.));
                p.rect_filled(tag, rad(10.), t.tx);
                p.text(tag.center(), Align2::CENTER_CENTER, txt, font_w(11., Weight::Semi), t.s0);
            }
        } else {
            let c = pos2(x, y_of(v));
            // A fader cap: rounded rectangle with a grip line across it.
            let cap = Rect::from_center_size(c, vec2(24., 16.));
            p.rect_filled(cap, rad(5.), ink);
            p.line_segment([c - vec2(6., 0.), c + vec2(6., 0.)], Stroke::new(2., if on { t.on_ax } else { t.s2 }));
            p.text(pos2(x, area.max.y + 14.), Align2::CENTER_CENTER, LABELS[i], font_w(11.5, if live { Weight::Bold } else { Weight::Medium }), if live { t.tx } else { t.tm });
            if live {
                let txt = format!("{v:+.1}");
                let tw = text_w(p, &txt, font_w(11., Weight::Semi)) + 12.;
                let tag = Rect::from_center_size(pos2(x, (c.y - 24.).max(area.min.y - 4.)), vec2(tw, 20.));
                p.rect_filled(tag, rad(10.), t.tx);
                p.text(tag.center(), Align2::CENTER_CENTER, txt, font_w(11., Weight::Semi), t.s0);
            }
        }
    }
    label(p, t, pos2(area.min.x - 36., area.max.y + 14.), 36., "Hz");
}

/// Gradient from `col` at one side of `r` to transparent at the other: left edge opaque when `left`, right edge otherwise.
pub(crate) fn fade(p: &egui::Painter, r: Rect, col: egui::Color32, left: bool) {
    let (a, b) = (col, egui::Color32::TRANSPARENT);
    let (l, rt) = if left { (a, b) } else { (b, a) };
    let mut m = egui::Mesh::default();
    for (pt, c) in [(r.left_top(), l), (r.right_top(), rt), (r.right_bottom(), rt), (r.left_bottom(), l)] {
        m.colored_vertex(pt, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    crate::finish::paint_bg(p, m, col);
}

/// The curve a preset's bands make, squeezed into `r`. Same filters as the audio path, minus the effects.
pub(crate) fn mini_curve(p: &egui::Painter, r: Rect, bands: &[f32; BANDS], ink: egui::Color32) {
    let eq = Eq { bands: *bands, ..Eq::default() };
    p.line_segment([r.left_center(), r.right_center()], Stroke::new(1., ink.gamma_multiply(0.25)));
    let fs: Vec<f32> = (0..=32).map(|n| n as f32 / 32.).collect();
    let db = eq.response(&fs.iter().map(|f| FREQS[0] * 2f32.powf(f * (BANDS - 1) as f32)).collect::<Vec<_>>());
    // A tighter scale than the faders': presets are mild, and the tile is small.
    let pts: Vec<_> = fs.iter().zip(&db).map(|(f, d)| pos2(r.min.x + f * r.width(), r.center().y - (if d.is_finite() { d.clamp(-8., 8.) } else { 0. }) / 8. * r.height() / 2.)).collect();
    p.add(egui::epaint::PathShape::line(pts, Stroke::new(1.8, ink)));
}

/// Horizontal slider over `l..r`, filled from `zero` to the value. Double-click resets it; true when the value changed.
fn hslider(ui: &Ui, t: &Theme, key: (&str, usize, usize), l: f32, r: f32, cy: f32, v: &mut f32, lo: f32, hi: f32, zero: f32) -> bool {
    if crate::glass::liquid_on() {
        let track = Rect::from_min_max(pos2(l - 8., cy - 12.), pos2(r + 8., cy + 12.));
        let changed = crate::liquid::slider_desktop(ui, t, key, track, v, lo, hi, 0.);
        if changed {
            *v = if (*v - zero).abs() < (hi - lo) * 0.03 { zero } else { (*v * 10.).round() / 10. };
        }
        return changed;
    }
    let track = Rect::from_min_max(pos2(l - 8., cy - 12.), pos2(r + 8., cy + 12.));
    let hit = ui.interact(track, ui.scope_id().with(key), Sense::click_and_drag());
    let was = *v;
    if hit.double_clicked() {
        *v = zero;
    } else if let (true, Some(pt)) = (hit.dragged() || hit.is_pointer_button_down_on(), hit.interact_pointer_pos()) {
        let f = ((pt.x - l) / (r - l)).clamp(0., 1.);
        let raw = lo + f * (hi - lo);
        // Snap to the zero point when close, so "centre" and "off" are easy to hit.
        *v = if (raw - zero).abs() < (hi - lo) * 0.03 { zero } else { (raw * 10.).round() / 10. };
    }
    if hit.hovered() || hit.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let x = |v: f32| l + (r - l) * (v - lo) / (hi - lo);
    p.rect_filled(Rect::from_min_max(pos2(l, cy - 2.), pos2(r, cy + 2.)), rad(2.), t.s3);
    let (a, b) = (x(zero), x(*v));
    p.rect_filled(Rect::from_min_max(pos2(a.min(b), cy - 2.), pos2(a.max(b), cy + 2.)), rad(2.), t.ax);
    p.circle_filled(pos2(b, cy), if hit.dragged() { 8. } else { 7. }, t.ax);
    *v != was
}

/// Rotary control with a 270 degree sweep, zero at the top. Drag around it (the angle of the pointer sets the value),
/// scroll over it, or double-click to centre it. Draws the name and reading beneath; true when the value changed.
fn knob(ui: &Ui, t: &Theme, key: &str, c: egui::Pos2, name: &str, v: &mut f32, lo: f32, hi: f32, ticks: usize, show: &dyn Fn(f32) -> String) -> bool {
    const R: f32 = 34.;
    let sweep = 135f32.to_radians();
    let hit = ui.interact(Rect::from_center_size(c, vec2(2. * R + 8., 2. * R + 8.)), ui.scope_id().with(key), Sense::click_and_drag());
    let was = *v;
    let zero = (lo + hi) / 2.;
    if hit.double_clicked() {
        *v = zero;
    } else if let (true, Some(pt)) = (hit.dragged() || hit.is_pointer_button_down_on(), hit.interact_pointer_pos()) {
        let d = pt - c;
        // Angle clockwise from the top; the dead zone at the bottom sticks to whichever end is nearer.
        let a = d.x.atan2(-d.y).clamp(-sweep, sweep);
        let raw = lo + (a + sweep) / (2. * sweep) * (hi - lo);
        *v = if (raw - zero).abs() < (hi - lo) * 0.03 { zero } else { (raw * 10.).round() / 10. };
    } else if hit.hovered() {
        // The wheel is taken so nothing behind scrolls too. It adds up unrounded (a smooth wheel sends many tiny deltas that
        // would each round back to where they started), and only the value it lands on is snapped.
        let wheel = ui.ctx().input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
        let id = ui.scope_id().with(("eq-knob-acc", key));
        let (acc, last) = ui.data(|d| d.get_temp::<(f32, f32)>(id)).filter(|(_, last)| (*last - *v).abs() < 1e-4).unwrap_or((*v, *v));
        if wheel != 0. {
            // One notch (40 points) is one step, half a tick of the scale, whatever the knob's range.
            let step = (hi - lo) / (2 * ticks) as f32;
            let acc = (acc + wheel / 40. * step).clamp(lo, hi);
            *v = zero + ((acc - zero) / step).round() * step;
            ui.data_mut(|d| d.insert_temp(id, (acc, *v)));
        } else {
            ui.data_mut(|d| d.insert_temp(id, (acc, last)));
        }
    }
    if hit.hovered() || hit.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    let p = ui.painter();
    let live = ui.ctx().calm_bool(ui.scope_id().with(("eq-knob-h", key)), hit.hovered() || hit.dragged(), 0.12);
    let at = |a: f32, r: f32| c + vec2(a.sin(), -a.cos()) * r;
    let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
        let n = (((to - from).abs() / 0.05) as usize).max(2);
        (0..=n).map(|i| at(from + (to - from) * i as f32 / n as f32, R - 4.)).collect()
    };
    let angle = |v: f32| -sweep + (v - lo) / (hi - lo) * 2. * sweep;
    let (a, b) = (angle(zero).min(angle(*v)), angle(zero).max(angle(*v)));

    // Scale: `ticks` intervals across the 270-degree sweep, the centre one longer; those the value has swept past light up.
    for i in 0..=ticks {
        let ta = -sweep + 2. * sweep * i as f32 / ticks as f32;
        let (mid, lit) = (i * 2 == ticks, ta >= a - 0.01 && ta <= b + 0.01 && b - a > 0.01);
        let col = if lit { t.ax } else if mid { t.tm } else { t.tf.gamma_multiply(0.7) };
        p.line_segment([at(ta, R + 2.), at(ta, R + if mid { 7. } else { 5. })], Stroke::new(if mid { 2. } else { 1.5 }, col));
    }

    // Ring, with a soft glow under the value arc while it is being used.
    p.add(egui::epaint::PathShape::line(arc(-sweep, sweep), Stroke::new(4., t.s3)));
    if b - a > 0.01 {
        p.add(egui::epaint::PathShape::line(arc(a, b), Stroke::new(9., t.ax.gamma_multiply(0.22 * live))));
        p.add(egui::epaint::PathShape::line(arc(a, b), Stroke::new(4., t.ax)));
    }

    // Body: a drop shadow, a rim that brightens under the pointer, a face a shade lighter than the panel, and a faint highlight.
    let rb = R - 11.;
    p.circle_filled(c + vec2(0., 2.5), rb + 1.5, egui::Color32::from_black_alpha(80));
    p.circle_filled(c, rb, t.s3.lerp_to_gamma(t.tx, 0.1 + 0.14 * live));
    p.circle_filled(c, rb - 2., t.s1.lerp_to_gamma(egui::Color32::WHITE, 0.05));
    let (ang, off) = (angle(*v), (*v - zero).abs() > 1e-3);
    let ink = if off { t.ax } else { t.tx };
    // Pointer as a pill: one convex polygon so semi-transparent fills never double-blend at the ends.
    pill_segment(p, at(ang, 7.), at(ang, rb - 8.), 1.75, ink);
    p.text(pos2(c.x, c.y + R + 16.), Align2::CENTER_CENTER, show(*v), font_w(12., Weight::Semi), t.tx);
    p.text(pos2(c.x, c.y + R + 33.), Align2::CENTER_CENTER, name, font(11.5), t.tm);
    *v != was
}

/// Rounded-cap segment drawn as one convex polygon, so semi-transparent fills never double-blend at the ends.
pub(crate) fn pill_segment(p: &egui::Painter, a: egui::Pos2, b: egui::Pos2, radius: f32, col: egui::Color32) {
    let dir = (b - a).normalized();
    let perp = vec2(-dir.y, dir.x);
    const N: usize = 6;
    let mut pts = Vec::with_capacity((N + 1) * 2);
    for i in 0..=N {
        let th = std::f32::consts::PI * (i as f32 / N as f32);
        pts.push(b + (perp * th.cos() + dir * th.sin()) * radius);
    }
    for i in 0..=N {
        let th = std::f32::consts::PI * (i as f32 / N as f32);
        pts.push(a + (-perp * th.cos() - dir * th.sin()) * radius);
    }
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}
