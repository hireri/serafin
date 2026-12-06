//! Phone UI: bottom sheets. 1:1 with the mockup's `sheetOpen` / `sheetList` / `confirmSheet`: scrim .55, radius 28, drag the handle to dismiss.

use super::gesture::{haptic, Haptic};
use super::layout::{metrics, PAD, ROW_H, SHEET_R};
use super::motion::{self, Spring};
use crate::gfx::{font, font_w, icon, press, trunc, Weight};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, CornerRadius, Id, Key, Modifiers, Rect, Sense, Shape, Ui, UiBuilder};

const HANDLE_H: f32 = 28.;
const DANGER: Color32 = Color32::from_rgb(0xff, 0x9f, 0xb4);

pub struct Item<'a> {
    pub label: &'a str,
    pub desc: Option<&'a str>,
    pub icon: Option<&'static str>,
    pub danger: bool,
}

impl<'a> Item<'a> {
    pub fn new(label: &'a str) -> Self {
        Item { label, desc: None, icon: None, danger: false }
    }
    pub fn desc(mut self, d: &'a str) -> Self {
        self.desc = Some(d);
        self
    }
    pub fn icon(mut self, i: &'static str) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// Bottom sheet while `*open`; slides in and out with the shared spring. `build` lays out the content (title, rows, buttons) in a ui of the sheet's inner width.
/// Closes (sets `*open = false`) on scrim tap, Esc, or a handle drag past 90 px / 500 px/s.
pub fn sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, build: impl FnOnce(&mut Ui)) {
    let id = Id::NULL.with(("sheet", id));
    let (sp, hid) = (id.with("y"), id.with("h"));
    let scr = super::layout::screen(ctx);
    let h = ctx.data(|d| d.get_temp::<f32>(hid)).unwrap_or(0.);
    let cur = ctx.data(|d| d.get_temp::<Spring>(sp));
    if cur.is_none() {
        if !*open {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(sp, Spring::new(scr.height(), motion::P.0, motion::P.1)));
    } else if !*open && cur.is_some_and(|s| s.settled() && s.x > 0.) {
        ctx.data_mut(|d| d.remove::<Spring>(sp));
        return;
    }
    if *open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
        *open = false;
    }
    // A release the handle never saw (finger lifted off the handle's rect, touch cancelled) must not leave the sheet pinned under a dead finger.
    let held = ctx.data(|d| d.get_temp::<bool>(id.with("held"))).unwrap_or(false) && ctx.input(|i| i.pointer.any_down());
    let pend = ctx.data(|d| d.get_temp::<f32>(id.with("pend"))).unwrap_or(0.);
    ctx.data_mut(|d| d.insert_temp(id.with("pend"), 0.));
    let y = motion::drag(ctx, sp, held.then(|| (cur.map_or(0., |s| s.x) + pend).max(0.)), if *open { 0. } else { h.max(scr.height() * 0.3) + 8. }, motion::P);
    if *open {
        super::scroll::block(ctx, scr, true);
    }
    let progress = if h > 0. { (1. - y / h).clamp(0., 1.) } else { 0. };
    let m = metrics(ctx, scr);
    let max_body = scr.height() * 0.8 - HANDLE_H - 16. - m.bottom;
    // One layer for scrim and sheet: as two areas the one last pressed (the scrim, on every dismissal) was raised over the other,
    // and the next sheet opened dimmed under its own scrim, with every tap on it landing on the scrim.
    egui::Area::new(id.with("layer")).order(egui::Order::Foreground).fixed_pos(scr.min).constrain(false).interactable(*open).show(ctx, |ui| {
        // Sliding out, the sheet takes no touches: the next tap goes to the page.
        let sense = if *open { Sense::click_and_drag() } else { Sense::hover() };
        if ui.allocate_rect(scr, sense).clicked() {
            *open = false;
        }
        ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((140. * progress) as u8));
        let top = scr.max.y - h + y;
        let sheet = Rect::from_min_size(pos2(scr.min.x, top), vec2(scr.width(), h.max(1.)));
        let bg = ui.painter().add(Shape::Noop);
        ui.allocate_rect(sheet, sense);
        let hr = Rect::from_min_size(sheet.min, vec2(sheet.width(), HANDLE_H));
        ui.painter().rect_filled(Rect::from_center_size(hr.center(), vec2(36., 4.)), 2., Color32::from_white_alpha(64));
        let handle = super::scroll::vertical_in(ctx, hr.expand2(vec2(0., 8.)), true);
        let inner = Rect::from_min_size(pos2(sheet.min.x + PAD, top + HANDLE_H), vec2(sheet.width() - 2. * PAD, max_body));
        let mut body = ui.new_child(UiBuilder::new().max_rect(inner));
        let (area, pending) = super::scroll::pre(ctx, id.with("scroll"), egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(max_body).auto_shrink([false, true]), true, held);
        let shown = area.show(&mut body, |ui| build(ui));
        let used = shown.content_size.y;
        let sc = super::scroll::post(ctx, pending, &shown);
        // Pulling down on the handle, or on the content once it is at its top, drags the sheet; letting go past 90 px or a flick closes it.
        let (dy, up) = match handle {
            Some((dy, up)) => (dy, up),
            None => (if held || (sc.top && sc.dy > 0.) { sc.dy } else { 0. }, sc.released),
        };
        if dy != 0. || up.is_some() {
            if let Some(v) = up {
                ctx.data_mut(|d| d.insert_temp(id.with("held"), false));
                if held && (y > 90. || v > 500.) {
                    haptic(Haptic::Confirm);
                    *open = false;
                    motion::kick(ctx, sp, v.max(0.));
                }
            } else {
                ctx.data_mut(|d| {
                    d.insert_temp(id.with("held"), true);
                    d.insert_temp(id.with("pend"), dy);
                });
            }
        }
        let armed = held && y > 90.;
        if armed != ctx.data(|d| d.get_temp::<bool>(id.with("armed"))).unwrap_or(false) {
            ctx.data_mut(|d| d.insert_temp(id.with("armed"), armed));
            if armed {
                haptic(Haptic::Tick);
            }
        }
        let nh = HANDLE_H + used.min(max_body) + 16. + m.bottom;
        ui.painter().set(bg, Shape::rect_filled(sheet, CornerRadius { nw: SHEET_R as u8, ne: SHEET_R as u8, sw: 0, se: 0 }, t.s2));
        if (nh - h).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(hid, nh));
            ctx.request_repaint();
        }
    });
}

/// Whether the sheet `id` is still on screen (open, or sliding out).
pub fn visible(ctx: &Context, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    ctx.data(|d| d.get_temp::<Spring>(Id::NULL.with(("sheet", id)).with("y"))).is_some()
}

/// Sheet heading (20 / bold).
pub fn title(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_space(2.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    ui.painter().text(r.left_center() + vec2(4., 0.), Align2::LEFT_CENTER, text, font_w(20., Weight::Bold), t.tx);
    ui.add_space(6.);
}

/// Wrapped paragraph under the title.
pub fn message(ui: &mut Ui, t: &Theme, text: &str, size: f32) {
    let g = ui.painter().layout(text.into(), font(size), t.tm, ui.available_width() - 8.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 10.), Sense::hover());
    ui.painter().galley(r.min + vec2(4., 0.), g, t.tm);
}

/// One list row: 56 high, optional icon, label over description, check on the right when `checked`.
pub fn row(ui: &mut Ui, t: &Theme, it: &Item, checked: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H.max(if it.desc.is_some() { 60. } else { 0. })), Sense::click());
    let p = ui.painter();
    if resp.is_pointer_button_down_on() {
        p.rect_filled(r, 16., Color32::from_white_alpha(18));
    }
    let col = if it.danger { DANGER } else { t.tx };
    let mut x = r.min.x + 12.;
    if let Some(ic) = it.icon {
        icon(ui, ic, pos2(x + 11., r.center().y), 22., col);
        x += 34.;
    }
    let w = r.max.x - x - 12. - if checked { 34. } else { 0. };
    let dy = if it.desc.is_some() { 10. } else { 0. };
    trunc(p, pos2(x, r.center().y - dy - 6.), w, it.label, font_w(16., Weight::Medium), col);
    if let Some(d) = it.desc {
        trunc(p, pos2(x, r.center().y + 5.), w, d, font(13.), t.tm);
    }
    if checked {
        icon(ui, icon!("check"), pos2(r.max.x - 12. - 11., r.center().y), 22., t.tx);
    }
    resp
}

/// Pill button (52 high) that shrinks to .96 while pressed.
pub fn button(ui: &mut Ui, label: &str, bg: Color32, fg: Color32, r: Rect) -> bool {
    let resp = press(ui, ("sheet-btn", label), r);
    let r = if resp.is_pointer_button_down_on() { Rect::from_center_size(r.center(), r.size() * 0.96) } else { r };
    ui.painter().rect_filled(r, 26., bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, font_w(15., Weight::Semi), fg);
    resp.clicked()
}

/// Title and rows; returns the index of the tapped row (the sheet closes). `cur` gets the check mark.
pub fn list_sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, heading: &str, items: &[Item], cur: Option<usize>) -> Option<usize> {
    let mut hit = None;
    sheet(ctx, t, id, open, |ui| {
        title(ui, t, heading);
        for (n, it) in items.iter().enumerate() {
            if row(ui, t, it, cur == Some(n)).clicked() {
                hit = Some(n);
            }
        }
    });
    if hit.is_some() {
        *open = false;
    }
    hit
}

/// Title, message and Cancel / confirm buttons. `Some(true)` on confirm, `Some(false)` on Cancel; either closes. Dismissing by scrim or drag gives `None`.
pub fn confirm_sheet(ctx: &Context, t: &Theme, id: impl std::hash::Hash + std::fmt::Debug, open: &mut bool, heading: &str, msg: &str, confirm: &str) -> Option<bool> {
    let mut out = None;
    sheet(ctx, t, id, open, |ui| {
        title(ui, t, heading);
        message(ui, t, msg, 15.);
        ui.add_space(8.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
        let (a, b) = (Rect::from_min_max(r.min, pos2(r.center().x - 5., r.max.y)), Rect::from_min_max(pos2(r.center().x + 5., r.min.y), r.max));
        if button(ui, "Cancel", t.s3, t.tx, a) {
            out = Some(false);
        }
        if button(ui, confirm, t.axc, t.tx, b) {
            out = Some(true);
        }
    });
    if out.is_some() {
        *open = false;
    }
    out
}

/// Three sheets to open from the `motion` gallery.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let ctx = ui.ctx().clone();
    let st = Id::NULL.with("sheet-gallery");
    let mut s = ctx.data(|d| d.get_temp::<(bool, bool, u8)>(st)).unwrap_or((std::env::var_os("SERAFIN_GALLERY_SHEET").is_some(), false, 1));
    for (n, name) in ["List sheet", "Confirm sheet"].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(full.min.x + 16. + n as f32 * 150., full.min.y + 300.), vec2(140., 40.));
        if button(ui, name, t.s3, t.tx, r) {
            if n == 0 { s.0 = true } else { s.1 = true }
        }
    }
    let items = [Item::new("Play next").icon(icon!("mnext")), Item::new("Add to queue").desc("Plays after the current queue").icon(icon!("plus")), Item::new("Remove").danger()];
    if let Some(n) = list_sheet(&ctx, t, "g-list", &mut s.0, "Song options", &items, Some(s.2 as usize)) {
        s.2 = n as u8;
    }
    confirm_sheet(&ctx, t, "g-conf", &mut s.1, "Clear audio cache?", "This removes saved audio. Songs stream again the next time you play them.", "Clear cache");
    ctx.data_mut(|d| d.insert_temp(st, s));
}
