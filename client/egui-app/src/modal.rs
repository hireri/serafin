//! Dialogs: a card in the middle of the window on desktop; the sheet helpers at the end are the same inside a phone sheet.

use crate::gfx::*;
use crate::party::{btn, label};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Modifiers, Painter, Rect, Ui};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Primary,
    Danger,
}

const PAD: f32 = 20.;
/// Height of the buttons under a card.
const BTN_H: f32 = 42.;

fn popups_id() -> Id {
    Id::NULL.with("open-popups")
}

/// A popup that closes on an outside press calls this with its rect each frame it is open.
pub fn popup(ctx: &Context, r: Rect) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Rect>>(popups_id()).push(r));
}

/// Popups drawn so far this frame.
pub fn popups(ctx: &Context) -> usize {
    ctx.data(|d| d.get_temp::<Vec<Rect>>(popups_id())).map_or(0, |v| v.len())
}

/// Call first thing each frame: while a popup was open last frame, the wheel does nothing except over the popup itself,
/// so the page and player behind it do not scroll.
pub fn hold_scroll(ctx: &Context) {
    let open: Vec<Rect> = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Rect>>(popups_id())));
    if !open.is_empty() && !ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| open.iter().any(|r| r.contains(p)))) {
        ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
    }
}

/// Top-down layout cursor inside the card.
pub struct Card<'a> {
    pub ui: &'a mut Ui,
    pub(crate) t: &'a Theme,
    p: Painter,
    pub(crate) l: f32,
    pub(crate) w: f32,
    pub(crate) y: f32,
    /// Where the title ended, so a paragraph right under it can sit closer than anything else does.
    title_end: f32,
}

pub(crate) fn fill(t: &Theme, kind: Kind) -> (Color32, Color32) {
    match kind {
        Kind::Primary => (t.ax, t.on_ax),
        Kind::Danger if t.dark => (Color32::from_rgb(0xff, 0x8a, 0x80), Color32::from_rgb(0x3a, 0x0a, 0x07)),
        Kind::Danger => (Color32::from_rgb(0xc6, 0x28, 0x28), Color32::WHITE),
    }
}

fn held_id() -> Id {
    Id::NULL.with("modal-held")
}

/// Call before [`show`] while something of the card's reaches outside it: a press out there then leaves the card up.
pub fn hold(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(held_id(), true));
}

/// Shows the card; true when the user dismissed it with Esc or a click outside.
pub fn show(ctx: &Context, t: &Theme, id: &'static str, width: f32, add: impl FnOnce(&mut Card)) -> bool {
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return true;
    }
    let now = ctx.input(|i| i.time);
    let (sid, hid) = (Id::NULL.with(("modal-t", id)), Id::NULL.with(("modal-h", id)));
    // A gap in frames means the dialog was closed and reopened: restart the fade and the measurement.
    let frame = ctx.cumulative_frame_nr();
    let (t0, _) = ctx.data(|d| d.get_temp::<(f64, u64)>(sid)).filter(|s| frame <= s.1 + 2).unwrap_or_else(|| {
        ctx.data_mut(|d| d.insert_temp(hid, 0f32));
        (now, frame)
    });
    ctx.data_mut(|d| d.insert_temp(sid, (t0, frame)));
    let k = if reduced_motion() { 1. } else { ease_out((((now - t0) / 0.14) as f32).min(1.)) };
    if k < 1. {
        ctx.request_repaint();
    }
    let scr = ctx.content_rect();
    let h = ctx.data(|d| d.get_temp::<f32>(hid)).unwrap_or(0.);
    let x0 = scr.center().x - width / 2.;
    let rect = Rect::from_min_size(pos2(x0, (scr.center().y - h / 2.).max(scr.min.y + 8.).round() + 6. * (1. - k)), vec2(width, h));
    let held = ctx.data_mut(|d| d.remove_temp::<bool>(held_id())).is_some();
    if !held && h > 0. && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p))) {
        return true;
    }
    crate::phone::scroll::block(ctx, scr, true);
    popup(ctx, rect);
    let liquid = crate::glass::liquid_on();
    let scale = if liquid && !reduced_motion() { 1.0 + 0.08 * (1.0 - k) } else { 1.0 };
    let draw_rect = if scale != 1.0 { Rect::from_center_size(rect.center(), rect.size() * scale) } else { rect };
    egui::Area::new(Id::NULL.with(("modal-card", id))).order(egui::Order::Foreground).fixed_pos(scr.min).show(ctx, |ui| {
        // The scrim, which also keeps clicks from reaching the page beneath. In the card's own layer: a press on one of its
        // own would bring it to the front, and the next card would open under it.
        ui.allocate_rect(scr, egui::Sense::click_and_drag());
        ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((if liquid { 55. } else { 110. } * k) as u8));
        ui.set_opacity(if h > 0. { k * (1. - 0.5 * crate::phone::scroll::peek(ctx)) } else { 0. });
        ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let p = ui.painter().clone().with_clip_rect(scr);
        if !liquid {
            shadow(&p, rect, 16., 16, 40, 102);
        }
        crate::phone::player::paint_modal_bg(ui, draw_rect, rad(if liquid { 34. } else { 16. }), t);
        let start = mark(ui);
        let nh = {
            let mut c = Card { ui, t, p, l: x0 + PAD, w: width - 2. * PAD, y: rect.min.y + PAD, title_end: f32::NAN };
            if liquid {
                crate::liquid::with_on_glass(true, || add(&mut c));
            } else {
                add(&mut c);
            }
            c.y + PAD - rect.min.y
        };
        if scale != 1.0 {
            squish(ui, start, rect.center(), scale);
        }
        if (nh - h).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(hid, nh));
            ctx.request_repaint();
        }
    });
    false
}

/// QR code of `data` on a white rounded square with a 4-module quiet zone, top-left at `o` and at most `size` wide.
/// Modules are whole pixels so they stay crisp. Returns the side.
pub fn paint_qr(p: &Painter, ppp: f32, data: &str, o: egui::Pos2, size: f32) -> f32 {
    let Ok(code) = qrcode::QrCode::new(data) else { return 0. };
    let n = code.width();
    let total = (n + 8) as f32;
    let m = (size * ppp / total).floor().max(1.) / ppp;
    let side = m * total;
    let snap = |v: f32| (v * ppp).round() / ppp;
    let o = pos2(snap(o.x), snap(o.y));
    p.rect_filled(Rect::from_min_size(o, vec2(side, side)), rad(12.), Color32::WHITE);
    for (i, c) in code.to_colors().into_iter().enumerate() {
        if c == qrcode::Color::Dark {
            let at = o + vec2((i % n + 4) as f32 * m, (i / n + 4) as f32 * m);
            p.rect_filled(Rect::from_min_size(at, vec2(m, m)), 0., Color32::BLACK);
        }
    }
    side
}

pub fn enter(ctx: &Context) -> bool {
    ctx.input(|i| i.key_pressed(Key::Enter))
}

impl Card<'_> {
    pub fn title(&mut self, _icon: &'static str, text: &str) {
        let g = self.p.layout(text.into(), font_w(21., Weight::Bold), self.t.tx, self.w);
        let h = g.size().y;
        self.p.galley(pos2(self.l, self.y), g, self.t.tx);
        self.y += h + 14.;
        self.title_end = self.y;
    }

    /// Wrapped paragraph; `strong` for the main message, otherwise a quieter hint.
    pub fn text(&mut self, text: &str, strong: bool) {
        if self.y == self.title_end {
            self.y -= 8.;
        }
        let (size, col) = if strong { (14., self.t.tm) } else { (13., self.t.tf) };
        let g = self.p.layout(text.into(), font(size), col, self.w);
        let h = g.size().y;
        self.p.galley(pos2(self.l, self.y), g, col);
        self.y += h + 14.;
    }

    /// Single-line field that takes focus as soon as the dialog opens. An empty `caption` takes no space.
    pub fn field(&mut self, id: &'static str, caption: &str, text: &mut String, hint: &str) {
        if !caption.is_empty() {
            label(&self.p, self.t, pos2(self.l, self.y + 6.), self.w, caption);
            self.y += 14.;
        }
        let r = Rect::from_min_size(pos2(self.l, self.y), vec2(self.w, 46.));
        let fid = self.ui.scope_id().with(id);
        let round = self.field_box(r);
        let focused = self.ui.memory(|m| m.has_focus(fid));
        if focused {
            focus_edge(&self.p, r, round, self.t);
        }
        let inner = r.shrink2(vec2(18., 0.));
        let te = self.ui.put(inner, egui::TextEdit::singleline(text).id(fid).frame(egui::Frame::NONE).font(font(15.)).align(Align2::LEFT_CENTER)
            .hint_text(egui::RichText::new(hint).color(self.t.tm)).desired_width(inner.width()));
        crate::phone::ime::bind(self.ui.ctx(), &te, text);
        // Once, as it opens: after that the focus goes where the user puts it.
        let (frame, seen) = (self.ui.ctx().cumulative_frame_nr(), fid.with("seen"));
        let last = self.ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<u64>(seen), frame));
        // Enter lets go of a field, but where it does not close the dialog there is more to type.
        if last == 0 || frame > last + 2 || te.lost_focus() && enter(self.ui.ctx()) {
            te.request_focus();
        }
        self.y += 46. + 14.;
    }

    fn field_box(&self, r: Rect) -> egui::CornerRadius {
        let bg = if crate::liquid::is_on_glass() {
            crate::liquid::SurfaceColors::glass_fill(self.t.dark as u8 as f32)
        } else {
            self.t.tx.gamma_multiply(0.1)
        };
        let round = rad(if crate::glass::liquid_on() { 23. } else { 12. });
        self.p.rect_filled(r, round, bg);
        round
    }

    /// A field that opens a menu instead of taking text: logo, choice and a line about it. Returns its rect and whether it
    /// was pressed.
    pub fn choice(&mut self, key: &str, logo: (&'static str, f32), name: &str, line: &str) -> (Rect, bool) {
        let r = Rect::from_min_size(pos2(self.l, self.y), vec2(self.w, 46.));
        let hit = press(self.ui, key, r);
        self.field_box(r);
        if hit.hovered() {
            hover_fill(self.ui, r, if crate::glass::liquid_on() { 23. } else { 12. }, self.t, self.t.tx.gamma_multiply(0.05));
        }
        // In line with the rows of the menu under it.
        icon(self.ui, logo.0, pos2(r.min.x + 25., r.center().y), logo.1, self.t.tx);
        let w = r.width() - 46. - 36.;
        trunc(&self.p, pos2(r.min.x + 46., r.center().y - 8.), w, name, font_w(14., Weight::Semi), self.t.tx);
        trunc(&self.p, pos2(r.min.x + 46., r.center().y + 9.), w, line, font(12.), self.t.tm);
        let (c, s) = (pos2(r.max.x - 20., r.center().y), egui::Stroke::new(1.8, self.t.tm));
        self.p.line_segment([c + vec2(-4., -2.), c + vec2(0., 2.)], s);
        self.p.line_segment([c + vec2(0., 2.), c + vec2(4., -2.)], s);
        self.y += 46. + 14.;
        (r, hit.clicked())
    }

    fn filled(&mut self, key: &str, r: Rect, text: &str, kind: Kind, enabled: bool) -> bool {
        let hit = press(self.ui, key, r);
        let (bg, fg) = fill(self.t, kind);
        let (body, radius, scale) = if crate::glass::liquid_on() {
            let gel = crate::liquid::PressEffect::update(self.ui, &hit, if enabled { 1.0 } else { 0.0 });
            (gel.rect, gel.rect.height() * 0.5, gel.scale)
        } else {
            (r, 12., 1.)
        };
        let k = if !enabled { 0.45 } else if hit.hovered() { 0.88 } else { 1. };
        self.p.rect_filled(body, rad(radius), bg.gamma_multiply(k));
        self.p.text(body.center(), Align2::CENTER_CENTER, text, font_w(14. * scale, Weight::Semi), fg.gamma_multiply(if enabled { 1. } else { 0.45 }));
        enabled && hit.clicked()
    }

    /// Cancel as plain text on the left, the confirm button filling the rest. Returns `Some(true)` to confirm, `Some(false)` to cancel.
    pub fn actions(&mut self, confirm: &str, kind: Kind, enabled: bool) -> Option<bool> {
        self.y += 6.;
        let mut out = None;
        // Wider than its text on both sides, the text itself on the card's left edge.
        let cw = text_w(&self.p, "Cancel", font_w(14., Weight::Semi)) + 32.;
        let no = Rect::from_min_size(pos2(self.l - 16., self.y), vec2(cw, BTN_H));
        let hit = press(self.ui, "m-cancel", no);
        let scale = if crate::glass::liquid_on() { crate::liquid::PressEffect::update(self.ui, &hit, 1.0).scale } else { 1. };
        let col = if hit.hovered() { self.t.tx } else { self.t.tm };
        self.p.text(no.center(), Align2::CENTER_CENTER, "Cancel", font_w(14. * scale, Weight::Semi), col);
        if hit.clicked() {
            out = Some(false);
        }
        let ok = Rect::from_min_max(pos2(no.max.x + 4., self.y), pos2(self.l + self.w, self.y + BTN_H));
        if self.filled("m-ok", ok, confirm, kind, enabled) {
            out = Some(true);
        }
        self.y += BTN_H;
        out
    }

    /// One full-width primary button, for dialogs with nothing to cancel; true when pressed.
    pub fn done(&mut self, label: &str) -> bool {
        self.y += 6.;
        let r = Rect::from_min_size(pos2(self.l, self.y), vec2(self.w, BTN_H));
        let hit = self.filled("m-done", r, label, Kind::Primary, true);
        self.y += BTN_H;
        hit
    }

    /// A QR code on the left with numbered steps beside it, vertically centred.
    pub fn qr_steps(&mut self, data: &str, size: f32, steps: &[&str]) {
        let ppp = self.ui.ctx().pixels_per_point();
        let side = paint_qr(&self.p, ppp, data, pos2(self.l, self.y), size);
        let (x, w) = (self.l + side + 18., self.w - side - 18.);
        let gs: Vec<_> = steps.iter().map(|s| self.p.layout((*s).into(), font(13.), self.t.tx, w - 30.)).collect();
        let total: f32 = gs.iter().map(|g| g.size().y.max(22.)).sum::<f32>() + 14. * (gs.len() as f32 - 1.);
        let mut y = self.y + (side - total) / 2.;
        for (n, g) in gs.into_iter().enumerate() {
            let h = g.size().y.max(22.);
            let c = pos2(x + 11., y + 11.);
            let badge_bg = if crate::liquid::is_on_glass() { crate::liquid::SurfaceColors::glass_strong_fill(self.t.dark as u8 as f32) } else { self.t.s3 };
            self.p.circle_filled(c, 11., badge_bg);
            self.p.text(c, Align2::CENTER_CENTER, (n + 1).to_string(), font_w(12., Weight::Bold), self.t.tx);
            self.p.galley(pos2(x + 30., y + 11. - g.rows.first().map_or(8., |r| r.height() / 2.)), g, self.t.tx);
            y += h + 14.;
        }
        self.y += side + 14.;
    }

    /// The code in a field-like chip with a Copy button inside it; true when Copy is pressed.
    pub fn code(&mut self, key: &str, code: &str) -> bool {
        let bw = text_w(&self.p, "Copy", font_w(13., Weight::Semi)) + 28.;
        let g = self.p.layout(code.into(), egui::FontId::monospace(12.), self.t.tm, self.w - bw - 32.);
        let h = (g.size().y + 20.).max(44.);
        let r = Rect::from_min_size(pos2(self.l, self.y), vec2(self.w, h));
        let bg = if crate::liquid::is_on_glass() {
            crate::liquid::SurfaceColors::glass_fill(self.t.dark as u8 as f32)
        } else if crate::phone::player::has_backdrop(self.ui.ctx()) {
            self.t.tx.gamma_multiply(0.08)
        } else {
            self.t.s1
        };
        self.p.rect_filled(r, rad(12.), bg);
        self.p.galley(pos2(r.min.x + 12., r.center().y - g.size().y / 2.), g, self.t.tm);
        let b = Rect::from_center_size(pos2(r.max.x - 6. - bw / 2., r.center().y), vec2(bw, 32.));
        self.y += h + 14.;
        btn(self.ui, self.t, key, b, "Copy", false)
    }

    /// Live status (a dot, pulsing while `busy`, and its text) with a primary button under it; true when pressed.
    pub fn status_done(&mut self, dot: Color32, text: &str, busy: bool, label: &str) -> bool {
        let a = if busy {
            self.ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            0.45 + 0.55 * (self.ui.input(|i| i.time) as f32 * 3.).sin().abs()
        } else {
            1.
        };
        let cy = self.y + 8.;
        self.p.circle_filled(pos2(self.l + 5., cy), 4., dot.gamma_multiply(a));
        trunc(&self.p, pos2(self.l + 16., cy), self.w - 16., text, font(13.), self.t.tm);
        self.y += 20.;
        self.done(label)
    }

    /// A large tick with a title and line under it, centred: the moment something worked.
    pub fn success(&mut self, title: &str, sub: &str) {
        let c = pos2(self.l + self.w / 2., self.y + 28.);
        self.p.circle_filled(c, 28., self.t.ax.gamma_multiply(0.18));
        icon(self.ui, icon!("check"), c, 26., self.t.ax);
        self.p.text(pos2(c.x, self.y + 76.), Align2::CENTER_CENTER, title, font_w(16., Weight::Bold), self.t.tx);
        let g = self.p.layout(sub.into(), font(13.), self.t.tm, self.w);
        let gw = g.size().x;
        self.p.galley(pos2(c.x - gw / 2., self.y + 92.), g.clone(), self.t.tm);
        self.y += 92. + g.size().y + 18.;
    }

    /// Scrollable area of fixed height `h`.
    pub fn scroll(&mut self, h: f32, add: impl FnOnce(&mut Ui)) {
        let r = Rect::from_min_size(pos2(self.l, self.y), vec2(self.w, h));
        let mut ui = self.ui.new_child(egui::UiBuilder::new().max_rect(r));
        egui::ScrollArea::vertical().max_height(h).auto_shrink([false, false]).show(&mut ui, add);
        self.y += h + 14.;
    }
}

/// What a phone sheet is about: `live` while it is being asked, the last one while the sheet slides away.
pub fn kept<T: Clone + Send + Sync + 'static>(ctx: &Context, id: &'static str, live: Option<T>) -> Option<T> {
    let key = Id::NULL.with(("modal-kept", id));
    match live {
        Some(v) => {
            ctx.data_mut(|d| d.insert_temp(key, v.clone()));
            Some(v)
        }
        None if crate::phone::sheet::visible(ctx, id) => ctx.data(|d| d.get_temp(key)),
        None => None,
    }
}

/// [`Card::field`] in a phone sheet; `focus` on the frame it opens. True when the keyboard's Enter submits it.
pub fn sheet_field(ui: &mut Ui, t: &Theme, text: &mut String, hint: &str, focus: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), egui::Sense::hover());
    let fid = ui.scope_id().with("sheet-field");
    let round = rad(if crate::glass::liquid_on() { 24. } else { 12. });
    ui.painter().rect_filled(r, round, t.tx.gamma_multiply(0.1));
    if ui.memory(|m| m.has_focus(fid)) {
        focus_edge(ui.painter(), r, round, t);
    }
    let inner = r.shrink2(vec2(18., 0.));
    let te = ui.put(inner, egui::TextEdit::singleline(text).id(fid).frame(egui::Frame::NONE).font(font(16.)).text_color(t.tx).align(Align2::LEFT_CENTER)
        .hint_text(egui::RichText::new(hint).color(t.tm)).desired_width(inner.width()));
    crate::phone::ime::bind(ui.ctx(), &te, text);
    if focus {
        te.request_focus();
    }
    te.lost_focus() && enter(ui.ctx())
}

/// [`Card::actions`] in a phone sheet.
pub fn sheet_actions(ui: &mut Ui, t: &Theme, confirm: &str, kind: Kind, enabled: bool) -> Option<bool> {
    ui.add_space(8.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), egui::Sense::hover());
    let cw = text_w(ui.painter(), "Cancel", font_w(15., Weight::Semi)) + 32.;
    let no = Rect::from_min_size(pos2(r.min.x - 12., r.min.y), vec2(cw, r.height()));
    let ok = Rect::from_min_max(pos2(no.max.x + 4., r.min.y), r.max);
    let (bg, fg) = fill(t, kind);
    let k = if enabled { 1. } else { 0.45 };
    let cancel = crate::phone::sheet::button(ui, "Cancel", Color32::TRANSPARENT, t.tm, no);
    let go = crate::phone::sheet::button(ui, confirm, bg.gamma_multiply(k), fg.gamma_multiply(k), ok);
    if go && enabled {
        Some(true)
    } else {
        cancel.then_some(false)
    }
}
