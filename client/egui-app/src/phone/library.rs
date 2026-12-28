//! Phone Library: Local Music and Downloads cards, a search field with the sort button, filter chips and the list of
//! playlists, albums and artists. Same model as the desktop sidebar (`App::sync_library` / `lib_order`).

use super::home::{BOTTOM, CHIP_H, PAD, TOP};
use super::liquid;
use super::sheet;
use crate::app::{App, Route};
use crate::gfx::*;
use crate::library::{LibSort, OFFLINE};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, ScrollArea, Sense, Ui};

const FILTERS: [&str; 4] = ["All", "Playlists", "Albums", "Artists"];
const SORTS: [(LibSort, &str); 3] = [(LibSort::Recents, "Recents"), (LibSort::Alpha, "Alphabetical"), (LibSort::Creator, "Creator")];

impl App {
    /// A 64px card with a coloured square holding `ic`, the title and a count under it.
    fn lib_card(&mut self, ui: &mut Ui, cell: Rect, key: &str, tint: Color32, ic: &'static str, title: &str, sub: &str) -> bool {
        let t = self.t;
        let hit = ui.interact(cell, ui.scope_id().with(("lib-card", key)), Sense::click());
        ui.painter().rect_filled(cell, rad(12.), if hit.is_pointer_button_down_on() { t.s3 } else { t.s2 });
        let sq = Rect::from_min_size(cell.min, vec2(64., 64.));
        ui.painter().rect_filled(sq, egui::CornerRadius { nw: 12, sw: 12, ne: 0, se: 0 }, tint);
        icon(ui, ic, sq.center(), 28., Color32::WHITE);
        let tw = cell.width() - 64. - 10. - 8.;
        trunc(ui.painter(), pos2(sq.max.x + 10., cell.center().y - 9.), tw, title, font_w(13., Weight::Semi), t.tx);
        trunc(ui.painter(), pos2(sq.max.x + 10., cell.center().y + 9.), tw, sub, font(12.), t.tm);
        hit.clicked()
    }

    /// The Library tab. `rect` is the whole screen area below the status bar.
    pub(crate) fn phone_library(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        self.sync_library(ui.ctx());
        let order = self.lib_order();
        let lib_mixed = crate::sources::mixed(order.iter().filter(|&&i| self.lib_items[i].id != OFFLINE).map(|&i| self.lib_items[i].source.as_deref().unwrap_or("yt")));
        let mut open: Option<(Route, &'static str, String)> = None;
        let mut sort_sheet = self.lib_menu;
        let area = super::home::dev_scroll(ScrollArea::vertical().id_salt("phone-library").auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, "phone-library", area, false, false);
        let po = area.show_viewport(&mut super::layout::page_region(ui, rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let w = rect.width();
            // Title with + and shuffle
            let (_, r) = ui.allocate_space(vec2(w, TOP + 14.));
            let cy = r.min.y + TOP / 2.;
            trunc(ui.painter(), pos2(rect.min.x + PAD, cy), w - 2. * PAD - 96. - 52., "Your library", font_w(30., Weight::Bold), t.tx);
            let mut bx = rect.max.x - 12. - 44. - 8. - 20.;
            let busy = self.lib_shuffle.is_some();
            let (shuf, sgel) = liquid::plain_press_button(ui, &t, "lib-shuffle", Rect::from_center_size(pos2(bx, cy), vec2(40., 40.)), 20., t.s2, false);
            icon_scaled(ui, icon!("shuf"), sgel.rect.center(), 20., sgel.scale, if busy { t.tf } else { t.tx });
            crate::gfx::hold_hint(&shuf, icon!("shuf"));
            if shuf.clicked() {
                self.shuffle_library(ui.ctx());
            }
            bx -= 48.;
            if !self.sources.with_cap("playlist_write").is_empty() {
                let (add, agel) = liquid::plain_press_button(ui, &t, "lib-new", Rect::from_center_size(pos2(bx, cy), vec2(40., 40.)), 20., t.s2, false);
                icon_scaled(ui, icon!("plus"), agel.rect.center(), 20., agel.scale, t.tx);
                crate::gfx::hold_hint(&add, icon!("plus"));
            if add.clicked() {
                    self.new_playlist(pos2(bx, cy + 22.), vec![]);
                }
            }
            // Local Music and Downloads
            let cw = (w - 2. * PAD - 8.) / 2.;
            let (_, r) = ui.allocate_space(vec2(w, 64.));
            let local = crate::local::list().len();
            let dirs = self.opts.local_dirs.len();
            let (songs, running, _) = crate::downloads::stats();
            let cells = [Rect::from_min_size(pos2(rect.min.x + PAD, r.min.y), vec2(cw, 64.)), Rect::from_min_size(pos2(rect.min.x + PAD + cw + 8., r.min.y), vec2(cw, 64.))];
            let sub = if dirs == 0 { "Add a folder".to_string() } else { format!("{dirs} folder{} · {local} song{}", if dirs == 1 { "" } else { "s" }, if local == 1 { "" } else { "s" }) };
            if self.lib_card(ui, cells[0], "local", Color32::from_rgb(0x6b, 0x3a, 0x35), icon!("dir"), "Local Music", &sub) {
                self.go(Route::Local);
            }
            let dsub = if running > 0 { format!("{songs} songs · {running} downloading") } else { format!("{songs} song{}", if songs == 1 { "" } else { "s" }) };
            if self.lib_card(ui, cells[1], "downloads", Color32::from_rgb(0x35, 0x50, 0x5e), icon!("linkbrk"), "Downloads", &dsub) {
                self.go(Route::Downloads);
            }
            // Search and sort
            ui.add_space(14.);
            let (_, r) = ui.allocate_space(vec2(w, 46.));
            let field = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD - 46. - 8., r.max.y));
            let sid = egui::Id::NULL.with("phone-lib-search");
            let bed = super::liquid::swell(ui.ctx(), sid, field);
            ui.painter().rect_filled(bed, rad(23.), t.s2);
            if ui.memory(|m| m.has_focus(sid)) {
                ui.painter().rect_stroke(bed, rad(23.), egui::Stroke::new(1.75, t.ax), egui::StrokeKind::Inside);
            }
            icon(ui, icon!("search"), pos2(field.min.x + 26., field.center().y), 20., t.tm);
            let edit = Rect::from_min_max(pos2(field.min.x + 46., field.min.y), pos2(field.max.x - 14., field.max.y));
            let te = ui.put(edit, egui::TextEdit::singleline(&mut self.lib_search).id(sid).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER).font(font(16.)).hint_text(egui::RichText::new("Search your library").color(t.tm)).desired_width(edit.width()));
            super::ime::bind(ui.ctx(), &te, &mut self.lib_search);
            let sq = Rect::from_min_size(pos2(rect.max.x - PAD - 46., r.min.y), vec2(46., 46.));
            let (hit, pe) = liquid::plain_press_button(ui, &t, "lib-sort", sq, 23., t.s2, false);
            icon_scaled(ui, icon!("que"), pe.rect.center(), 21., pe.scale, t.tx);
            crate::gfx::hold_hint(&hit, icon!("que"));
            if hit.clicked() {
                sort_sheet = true;
            }
            // Filters
            ui.add_space(12.);
            let (_, cr) = ui.allocate_space(vec2(w, CHIP_H));
            self.lib_filter = self.chip_row(ui, "lib", rect, cr.min.y, &FILTERS, self.lib_filter);
            ui.add_space(14. - 6.);
            // Rows, only the visible ones are drawn
            let (rh, art_h) = self.row_metrics();
            let cols = super::home::list_cols(rect);
            let (_, body) = ui.allocate_space(vec2(w, order.len().div_ceil(cols) as f32 * rh));
            if order.is_empty() {
                let msg = if self.lib_loaded { "Nothing here yet" } else { "Loading your library…" };
                ui.painter().text(pos2(rect.center().x, body.min.y + 40.), Align2::CENTER_CENTER, msg, font(14.), t.tm);
            }
            let lines = super::home::visible_rows(ui, vp, body, rh, order.len().div_ceil(cols));
            for n in lines.start * cols..(lines.end * cols).min(order.len()) {
                let ix = order[n];
                let row = super::home::list_cell(rect, body.min.y, rh, cols, n);
                let it = &self.lib_items[ix];
                let off = it.off.is_some();
                let hit = ui.interact(row, ui.scope_id().with(("lib-row", ix)), Sense::click());
                let k = held(ui, &hit);
                let press = super::lift::press(ui, hit.id, &hit);
                // Up above its open menu, this place in the list is empty.
                let away = super::lift::up(ui.ctx(), hit.id).is_some();
                let liquid = crate::glass::liquid_on();
                if !away && liquid {
                    super::lift::glass(ui.painter(), &t, row.expand2(vec2(6., 0.)), 14., super::lift::press_presence(press));
                }
                let from = mark(ui);
                let wash = (!liquid && k > 0.).then(|| (row.expand2(vec2(8., 0.)), t.s2.gamma_multiply(k)));
                if let Some((r, c)) = wash.filter(|_| !away) {
                    ui.painter().rect_filled(r, rad(12.), c);
                }
                let offline = it.id == OFFLINE;
                let art = Rect::from_min_size(pos2(row.min.x, row.center().y - art_h / 2.), vec2(art_h, art_h));
                let ar = if it.round() { 24. } else { 10. };
                let badge = crate::live::list_badge(&it.id);
                super::morph::card(ui, "library", &it.id, art, rad(ar), || if !away {
                    self.thumb_l(ui, it.thumb.as_deref(), art, ar, off, badge)
                });
                let tx = art.max.x + 12.;
                let tw = row.max.x - tx;
                let dim = if off { 0.55 } else { 1. };
                let pinned = self.is_pinned(&it.id);
                let src = ((lib_mixed || off) && !offline).then_some(it.source.as_deref().unwrap_or("yt"));
                if !away {
                    trunc(ui.painter(), pos2(tx, row.center().y - 10.), tw, &it.title, font_w(15., Weight::Semi), t.tx.gamma_multiply(dim));
                    let mut x = tx;
                    let sy = row.center().y + 11.;
                    if pinned {
                        icon(ui, icon!("pin"), pos2(x + 6., sy), 12., t.ax);
                        x += 16.;
                    }
                    x += self.source_mark_if(ui, src, off, x, sy, t.tm);
                    trunc(ui.painter(), pos2(x, sy), (tx + tw - x).max(0.), &it.sub, font(13.), t.tm.gamma_multiply(dim));
                }
                squish(ui, from, row.center(), 1. - 0.02 * k);
                if hit.long_touched() && !offline {
                    super::gesture::haptic(super::gesture::Haptic::Heavy);
                }
                let opens = !offline && (hit.secondary_clicked() || hit.long_touched());
                if opens || away {
                    let mut s = super::lift::Spot::new(&it.id, &it.item().r#type, &it.title, row);
                    (s.url, s.thumb, s.badge, s.gray) = (it.thumb.clone(), true, badge, off);
                    (s.art, s.corners, s.round, s.glass) = (Some(art), rad(ar), it.round(), row.expand2(vec2(6., 0.)));
                    (s.text, s.sub, s.pin) = (Some(Rect::from_min_size(pos2(tx, row.center().y - 24.), vec2(tw, 48.))), it.sub.clone(), pinned);
                    s.mark = src.filter(|_| off || self.sources.multi()).and_then(crate::live::source_icon);
                    (s.ink, s.dim, s.give, s.press, s.bg) = (t.tx, dim, 0.02 * k, press, wash);
                    super::lift::note(ui.ctx(), hit.id, opens, s);
                }
                if hit.clicked() {
                    match &it.off {
                        Some(why) => crate::toast::info(why.clone()),
                        None => {
                            open = Some(if offline { (Route::Downloads, "", String::new()) } else { (it.route(), it.endpoint(), it.id.clone()) });
                        }
                    }
                }
                if let (true, Some(pos)) = (opens, hit.interact_pointer_pos().or(hit.hover_pos())) {
                    self.ctx_menu = Some((pos, crate::menu::Target::Item(it.item())));
                }
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
        let items: Vec<sheet::Item> = SORTS.iter().map(|(_, l)| sheet::Item::new(l)).collect();
        let cur = SORTS.iter().position(|(s, _)| *s == self.lib_sort);
        if let Some(i) = sheet::list_sheet(ui.ctx(), &t, "lib-sort", &mut sort_sheet, "Sort by", &items, cur) {
            self.lib_sort = SORTS[i].0;
        }
        self.lib_menu = sort_sheet;
        if let Some((r, kind, id)) = open {
            if r == Route::Downloads {
                self.go(r);
            } else {
                if let Some((thumb, badge)) = self.lib_items.iter().find(|i| i.id == id).map(|i| (i.thumb.clone(), crate::live::list_badge(&i.id))) {
                    self.morph_from("library", &id, thumb.as_deref(), badge);
                }
                self.open(r, Some((kind, id)));
            }
        }
    }
}
