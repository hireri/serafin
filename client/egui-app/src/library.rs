//! Left sidebar: page nav, library header/search/filters and a virtualized item list.

use crate::gfx::Calm;
use crate::app::{App, Route};
use crate::gfx::*;
use crate::live::grid;
use crate::data::State;
use crate::menu::{self, Item, Target};
use eframe::egui::{self, pos2, vec2, Align2, Rect, ScrollArea, Sense};

pub struct LibItem {
    pub id: String,
    pub thumb: Option<String>,
    pub title: String,
    pub sub: String,
    pub by: String,
    /// Index into `FILTERS`: 1 playlist, 2 album, 3 artist.
    pub kind: usize,
    pub editable: bool,
    /// Why the item's source is off or unreachable; the row is greyed out and cannot be opened.
    pub off: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LibSort {
    Recents,
    Alpha,
    Creator,
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LibView {
    Compact,
    List,
    Grid,
    Grid2,
}

const SORTS: [(LibSort, &str); 3] = [(LibSort::Recents, "Recents"), (LibSort::Alpha, "Alphabetical"), (LibSort::Creator, "Creator")];
const VIEWS: [(LibView, &str, &str); 4] =
    [(LibView::Compact, icon!("vc"), "Compact list"), (LibView::List, icon!("vl"), "List"), (LibView::Grid, icon!("vg"), "Grid of covers"), (LibView::Grid2, icon!("grid"), "Grid with titles")];

/// The id of the built-in "Offline listening" playlist in the library list: the downloads, which can't be edited or deleted.
pub const OFFLINE: &str = "offline";

const NAV: [(&str, &str, &str, Route); 3] = [
    ("Home", icon!("home"), icon!("homef"), Route::Home),
    ("Local Music", icon!("dir"), icon!("dirf"), Route::Local),
    ("History & stats", icon!("hist"), icon!("histf"), Route::History),
];
const FILTERS: [&str; 4] = ["All", "Playlists", "Albums", "Artists"];

impl LibItem {
    pub fn round(&self) -> bool {
        self.kind == 3
    }

    pub fn route(&self) -> Route {
        if self.round() { Route::Artist } else { Route::Album }
    }

    pub fn from_item(kind: usize, i: crate::data::Item) -> LibItem {
        let label = ["", "Playlist", "Album", "Artist"][kind];
        let by = i.subtitle.clone().unwrap_or_default();
        let shown = if kind == 2 && by.is_empty() { crate::data::UNKNOWN_ARTIST } else { by.as_str() };
        let sub = if kind == 3 || shown.is_empty() { label.to_string() } else { format!("{label} · {shown}") };
        LibItem { id: i.id, thumb: i.thumbnail, title: i.title, sub, by, kind, editable: i.editable, off: i.unavailable.then(|| i.reason.unwrap_or_default()), source: i.source }
    }

    /// As a generic item, for the right-click menu.
    pub fn item(&self) -> crate::data::Item {
        let r#type = ["", "playlist", "album", "artist"][self.kind].to_string();
        crate::data::Item { r#type, id: self.id.clone(), title: self.title.clone(), thumbnail: self.thumb.clone(), editable: self.editable, source: self.source.clone(), ..Default::default() }
    }

    pub fn endpoint(&self) -> &'static str {
        ["", "playlists", "albums", "artists"][self.kind]
    }
}

/// "Recents": what was last played comes first. The rest takes turns across kinds and sources,
/// each keeping the order its provider sent, so no kind or source sits in a block.
fn sort_recents(order: &mut [usize], items: &[LibItem], used: &[String]) {
    let mut seen = std::collections::HashMap::new();
    let turn: Vec<usize> = items
        .iter()
        .map(|i| {
            let n = seen.entry((i.kind, i.source.as_deref())).or_insert(0);
            *n += 1;
            *n
        })
        .collect();
    order.sort_by_cached_key(|&i| (used.iter().position(|u| *u == items[i].id).unwrap_or(usize::MAX), turn[i]));
}

impl App {
    pub fn touch_lib(&mut self, id: &str) {
        if crate::data::is_radio(id) {
            return;
        }
        self.lib_played.retain(|u| u != id);
        self.lib_played.insert(0, id.to_string());
        self.lib_played.truncate(200);
    }

    /// Something was played from the open album, playlist or artist page.
    pub fn touch_page(&mut self) {
        if let (Route::Album | Route::Artist, Some((_, id))) = (self.route, self.sel.clone()) {
            self.touch_lib(&id);
        }
    }

    /// Liked/favorites lists start pinned, everything else unpinned.
    pub fn is_pinned(&self, id: &str) -> bool {
        (crate::live::is_liked_list(id) || id == OFFLINE) != self.pin_flipped.iter().any(|p| p == id)
    }

    /// Keeps `lib_items` in step with the daemon's library (and the sources it comes from), plus the Offline listening row.
    pub(crate) fn sync_library(&mut self, ctx: &egui::Context) {
        let d = self.data.clone();
        let _ = self.sources.list(ctx);
        match self.sources.take_changed(ctx) {
            Some(true) => {
                d.reset_content();
                d.refilter(); // suggestions were made against the old set of sources
            }
            Some(false) => d.home.refresh(ctx, self.home_loader()),
            None => {}
        }
        d.load_library(ctx);
        match &*d.library.lock() {
            State::Ready(v) if !self.lib_loaded || self.lib_rev != d.lib_rev.load(std::sync::atomic::Ordering::Relaxed) => {
                self.lib_items = v.iter().map(|(k, i)| LibItem::from_item(*k, i.clone())).collect();
                self.lib_rev = d.lib_rev.load(std::sync::atomic::Ordering::Relaxed);
                self.lib_loaded = true;
            }
            State::Loading | State::Idle => self.lib_loaded = false,
            _ => {}
        }
        // Offline listening is there once something is saved, even with no connection to load the rest of the library.
        let (songs, running, _) = crate::downloads::stats();
        if songs + running == 0 {
            // Nothing saved: the playlist is not worth a row.
            self.lib_items.retain(|i| i.id != OFFLINE);
        } else {
            let sub = format!("Playlist · {songs} song{}", if songs == 1 { "" } else { "s" });
                        match self.lib_items.iter_mut().find(|i| i.id == OFFLINE) {
                Some(i) => i.sub = sub,
                None => self.lib_items.push(LibItem { id: OFFLINE.into(), thumb: None, title: "Offline listening".into(), sub, by: String::new(), kind: 1, editable: false, off: None, source: None }),
            }
        }
    }

    /// The library items to list, filtered by chip and search, in the chosen sort with pinned ones first.
    pub(crate) fn lib_order(&self) -> Vec<usize> {
        let q = self.lib_search.to_lowercase();
        let mut order: Vec<usize> = (0..self.lib_items.len())
            .filter(|&i| {
                let it = &self.lib_items[i];
                (self.opts.auto_playlists || (it.id != "LM" && it.id != OFFLINE)) && !(self.opts.hide_off && it.off.is_some()) && (self.lib_filter == 0 || it.kind == self.lib_filter) && (q.is_empty() || it.title.to_lowercase().contains(&q))
            })
            .collect();
        let items = &self.lib_items;
        match self.lib_sort {
            LibSort::Recents => sort_recents(&mut order, items, &self.lib_played),
            LibSort::Alpha => order.sort_by_cached_key(|&i| items[i].title.to_lowercase()),
            LibSort::Creator => order.sort_by_cached_key(|&i| (items[i].by.to_lowercase(), items[i].title.to_lowercase())),
        }
        // Stable, so pinned and unpinned each keep the order chosen above.
        order.sort_by_key(|&i| !self.is_pinned(&items[i].id));
        order
    }

    /// `open_t` is the 0..1 expansion progress; text fades with it and the filter row grows with it.
    pub fn library(&mut self, ui: &mut egui::Ui, rect: Rect, open_t: f32) {
        let base_t = self.t;
        let liquid = crate::glass::liquid_on();
        let outer_p = ui.painter().clone();
        let (t, glass_dark) = if liquid {
            let bd = crate::liquid::surface_adaptive(
                &outer_p,
                &base_t,
                ui.scope_id().with("lib-rail"),
                rect,
                crate::glass::rounded((rect.width(), rect.height()), 20.),
                20.,
                crate::liquid::MaterialKind::Regular,
                1.0,
                None,
                None,
                true,
            );
            outer_p.rect_stroke(
                rect,
                rad(20.),
                egui::Stroke::new(1., if base_t.dark { egui::Color32::WHITE.gamma_multiply(0.11) } else { egui::Color32::WHITE.gamma_multiply(0.55) }),
                egui::StrokeKind::Inside,
            );
            (bd.ink_theme(&base_t), bd.darkness)
        } else {
            (base_t, base_t.dark as u8 as f32)
        };
        crate::liquid::with_on_glass(liquid, || {
        let mut owned = App::region(ui, rect);
        let ui = &mut owned;
        let p = ui.painter().clone();
        self.sync_library(ui.ctx());
        let ta = ((open_t - 0.35) / 0.65).clamp(0., 1.); // text opacity
        let (x0, x1) = (rect.min.x + 8., rect.max.x - 8.);
        let mut y = rect.min.y + if liquid { 6. } else { 12. };

        // In liquid glass mode, the floating sidebar carries the brand mark at its top (level with the toolbar, `BAR_Y`).
        if liquid {
            let brand_r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 32.));
            // 4pt down to sit on the toolbar's row; the rows below have room and stay put.
            let brand_r = brand_r.translate(vec2(0., 4.));
            let br = ui.interact(brand_r, ui.scope_id().with("rail-brand"), Sense::click());
            if br.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if br.clicked() {
                self.go(Route::Home);
            }
            self.draw_brand_logo(ui, pos2(x0 + 26., brand_r.center().y));
            if open_t >= 0.05 && ta > 0.01 {
                let bw = (x1 - x0 - 60.).max(0.);
                if bw > 4. {
                    trunc(&p, pos2(x0 + 54., brand_r.center().y), bw, "Serafin", font_w(15., Weight::Bold), t.tx.gamma_multiply(ta));
                }
            }
            y += 32. + 10.;
        }

        let sel_fill = if liquid {
            crate::liquid::SurfaceColors::glass_strong_fill(glass_dark)
        } else {
            t.axc
        };
        let row_rad = if liquid { 12. } else { 10. };
        let subtle_fill = if liquid {
            crate::liquid::SurfaceColors::glass_fill(glass_dark)
        } else {
            t.s2
        };

        // Page nav: 3 rows, icon slot fixed 26px from the row's left edge.
        let auto = self.opts.auto_playlists;
        // One highlight that travels between the pages, and fades where none of them is open.
        let (nav_slot, nav_top) = (p.add(egui::Shape::Noop), y);
        for (i, (label, ic, icf, route)) in NAV.iter().enumerate().filter(|(_, n)| auto || !matches!(n.3, Route::History)) {
            let row = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 38.));
            let on = self.route == *route;
            let col = if on { t.tx } else { t.tm };
            let ic_col = if on && liquid { t.ax } else { col };
            if on {
                let at = crate::phone::motion::tick(ui.ctx(), egui::Id::unique("lib-nav-at"), y - nav_top, crate::phone::motion::PAGE);
                ui.data_mut(|d| d.insert_temp(egui::Id::unique("lib-nav-y"), at));
            }
            let resp = tonal(ui, &t, ("nav", i), row, row_rad, on.then_some(egui::Color32::TRANSPARENT));
            if !self.lib_open {
                crate::tip::tip(&resp, &base_t, label, false);
            }
            if resp.clicked() {
                self.go(*route);
            }
            icon(ui, if on { icf } else { ic }, pos2(row.min.x + 26., row.center().y), 18., ic_col);
            if open_t >= 0.05 && ta > 0.01 {
                let tw = (row.width() - 62.).clamp(0., 160.);
                if tw > 4. {
                    trunc(&p, pos2(row.min.x + 56., row.center().y), tw, label, if on { font_w(13., Weight::Semi) } else { font(13.) }, col.gamma_multiply(ta));
                }
            }
            y += 39.;
        }
        let nav_k = ui.ctx().calm_bool_ease(egui::Id::unique("lib-nav-on"), NAV.iter().any(|n| n.3 == self.route), 0.16, ease_out);
        let nav_at = ui.data(|d| d.get_temp::<f32>(egui::Id::unique("lib-nav-y"))).unwrap_or(0.);
        p.set(nav_slot, egui::Shape::rect_filled(Rect::from_min_size(pos2(x0, nav_top + nav_at), vec2(x1 - x0, 38.)), rad(row_rad), sel_fill.gamma_multiply(nav_k)));
        y += 5. + 8.;

        // Header: collapse button keeps its position; title fades.
        let hdr_c = pos2(x0 + 26., y + 16.);
        let toggle_r = icon_button(ui, &t, "lib-toggle", hdr_c, 32., icon!("col"), 16., t.tm);
        if !self.lib_open {
            crate::tip::tip(&toggle_r, &base_t, "Expand library", false);
        }
        if toggle_r.clicked() {
            self.lib_open = !self.lib_open;
        }
        if open_t >= 0.05 && ta > 0.01 {
            let tw = (x1 - x0 - 58. - 76.).clamp(0., 180.);
            if tw > 4. {
                trunc(&p, pos2(x0 + 58., y + 16.), tw, "Your library", font_w(14., Weight::Semi), t.tx.gamma_multiply(ta));
            }
        }
        // These fade with the width both ways. Only an open sidebar takes their clicks; otherwise they are just paint.
        let live = self.lib_open && open_t > 0.55;
        if ta > 0.01 {
            if !self.sources.with_cap("playlist_write").is_empty() {
                let (c, col) = (pos2(x1 - 52., y + 16.), t.tm.gamma_multiply(ta));
                if live {
                    let r = icon_button(ui, &t, "lib-new", c, 32., icon!("plus"), 16., col);
                    crate::tip::tip(&r, &base_t, "New playlist", false);
                    if r.clicked() {
                        self.new_playlist(pos2(x1 - 52., y + 36.), vec![]);
                    }
                } else {
                    icon(ui, icon!("plus"), c, 16., col);
                }
            }
            let busy = self.lib_shuffle.is_some();
            let (c, col) = (pos2(x1 - 16., y + 16.), if busy { t.tf } else { t.tm }.gamma_multiply(ta));
            if live {
                let r = icon_button(ui, &t, "lib-shuffle", c, 32., icon!("shuf"), 16., col);
                crate::tip::tip(&r, &base_t, if busy { "Gathering your library…" } else { "Shuffle your library" }, false);
                if r.clicked() {
                    self.shuffle_library(ui.ctx());
                }
            } else {
                icon(ui, icon!("shuf"), c, 16., col);
            }
        }
        y += 32. + 8.;

        // Search: real text input when open, plain icon button when collapsed.
        let sr = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0 - 36. * open_t, 32.));
        let sr_rad = if liquid { 16. } else { 8. };
        let search_id = egui::Id::unique("lib-search");
        if ta > 0.01 {
            p.rect_filled(sr, rad(sr_rad), subtle_fill.gamma_multiply(ta));
        }
        let edit = Rect::from_min_size(pos2(sr.min.x + 48., sr.min.y), vec2((sr.max.x - sr.min.x - 56.).max(0.), 32.));
        if !live && ta > 0.01 && edit.width() > 4. {
            // What the field would show, fading with the width like the rest.
            let (text, col) = if self.lib_search.is_empty() { ("Search your library", t.tm) } else { (self.lib_search.as_str(), t.tx) };
            trunc(&p, pos2(edit.min.x + 4., edit.center().y), edit.width() - 8., text, font(12.5), col.gamma_multiply(ta));
        }
        if !self.lib_open {
            let r = tonal(ui, &t, "lib-search-btn", sr, sr_rad, None);
            crate::tip::tip(&r, &base_t, "Search your library", false);
            if r.clicked() {
                self.lib_open = true;
                self.focus_lib_search = true;
            }
        } else if live {
            if self.focus_lib_search {
                ui.memory_mut(|m| m.request_focus(search_id));
                self.focus_lib_search = false;
            }
            if ui.memory(|m| m.has_focus(search_id)) {
                p.rect_stroke(sr, rad(sr_rad), egui::Stroke::new(1.75, t.ax), egui::StrokeKind::Inside);
            }
            let te = ui.put(edit, egui::TextEdit::singleline(&mut self.lib_search).id(search_id).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER)
                .font(font(12.5)).hint_text(egui::RichText::new("Search your library").color(t.tm)).desired_width(edit.width()));
            crate::phone::ime::bind(ui.ctx(), &te, &mut self.lib_search);
        }
        icon(ui, icon!("search"), pos2(sr.min.x + 26., sr.center().y), 18., t.tm);

        // Sort / view button (hidden when collapsed); its icon shows the current view.
        let vb = Rect::from_min_size(pos2(x1 - 32., y), vec2(32., 32.));
        let cur = VIEWS.iter().find(|v| v.0 == self.lib_view).map_or(icon!("vl"), |v| v.1);
        if !self.lib_open {
            self.lib_menu = false;
        }
        if !live && ta > 0.01 {
            p.rect_filled(vb, rad(sr_rad), subtle_fill.gamma_multiply(ta));
            icon(ui, cur, vb.center(), 16., t.tm.gamma_multiply(ta));
        } else if live {
            let r = ui.interact(vb, ui.scope_id().with("lib-view"), Sense::click());
            let vb_fill = if r.is_pointer_button_down_on() || r.hovered() {
                if liquid { sel_fill } else { t.s3 }
            } else {
                subtle_fill
            };
            p.rect_filled(vb, rad(sr_rad), vb_fill.gamma_multiply(ta));
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                self.lib_menu = !self.lib_menu;
            }
            icon(ui, cur, vb.center(), 16., t.tm.gamma_multiply(ta));
        }
        let segs: Vec<_> = VIEWS.iter().enumerate().map(|(i, (v, ic, tip))| (10 + i, *ic, *tip, *v == self.lib_view)).collect();
        let mut items = vec![Item::Heading("Sort by")];
        items.extend(SORTS.iter().enumerate().map(|(i, (s, l))| Item::Check(i, l, *s == self.lib_sort)));
        items.extend([Item::Heading("View as"), Item::Seg(&segs)]);
        match menu::show(ui.ctx(), &base_t, "lib-menu", &mut self.lib_menu, pos2(x0, vb.max.y + 6.), vb, &items) {
            Some(i) if i < 10 => self.lib_sort = SORTS[i].0,
            Some(i) => self.lib_view = VIEWS[i - 10].0,
            None => {}
        }
        y += 32. + 8.;

        // Filters: height eases to 0 when collapsed, pulling the list up.
        let fh = 30. * open_t;
        if open_t >= 0.05 && ta > 0.01 {
            let mut x = x0 + 6.;
            let fp = p.with_clip_rect(Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), fh)));
            let on_ink = if liquid { if t.dark { egui::Color32::from_gray(14) } else { egui::Color32::WHITE } } else { t.s0 };
            for (i, f) in FILTERS.iter().enumerate() {
                let on = i == self.lib_filter;
                let w = text_w(&p, f, font(12.)) + 20.;
                let r = Rect::from_min_size(pos2(x, y + 2.), vec2(w, 26.));
                let resp = ui.interact(r, ui.scope_id().with(("filter", i)), Sense::click());
                if resp.clicked() {
                    self.lib_filter = i;
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                fp.rect_filled(r, rad(13.), if on { t.tx } else { subtle_fill }.gamma_multiply(ta));
                fp.text(r.center(), Align2::CENTER_CENTER, f, if on { font_w(12., Weight::Medium) } else { font(12.) },
                    if on { on_ink } else if resp.hovered() { t.tx } else { t.tm }.gamma_multiply(ta));
                x += w + 4.;
            }
        }
        y += fh + 8. * open_t;

        // Visible items (filter pills + search) in sort order. ponytail: rebuilt per frame, cache if the list gets large.
        let order = self.lib_order();

        // Only a list that mixes sources badges each row (items from a source that is off always do); a single-source list needs no repeating.
        let lib_mixed = crate::sources::mixed(order.iter().filter(|&&i| self.lib_items[i].id != OFFLINE).map(|&i| self.lib_items[i].source.as_deref().unwrap_or("yt")));

        // List: virtualized by row; grids pack several items per row. Collapsed always shows the icon list.
        // View switches fade the list out, swap, then fade it in; reversing mid-fade just reverses the fade.
        let target = if self.lib_open { self.lib_view } else { LibView::List };
        let settled = self.lib_shown == target;
        let va = ui.ctx().calm_bool_ease(egui::Id::unique("lib-view-fade"), settled, 0.15, crate::gfx::ease_out);
        if !settled && va <= 0. {
            self.lib_shown = target;
        }
        let view = self.lib_shown;
        // Grids lay out against the open width so they don't reflow while the sidebar animates.
        let inner = if view == LibView::List || view == LibView::Compact { x1 - x0 } else { self.lib_w - 16. };
        let ((cols, cw), gap) = match view {
            LibView::Grid => (grid(inner - 6., 72., 8.), 8.),
            LibView::Grid2 => (grid(inner, 110., 4.), 4.),
            _ => ((1, inner), 0.),
        };
        let row_h = match view {
            LibView::Compact => 30.,
            LibView::List => 50.,
            LibView::Grid => cw + gap,
            LibView::Grid2 => cw - 16. + 58.,
        };
        let on_item = matches!(self.route, Route::Album | Route::Artist);
        let mut open_item: Option<(Route, &'static str, String)> = None;
        let mut play_req: Option<crate::data::Item> = None;
        let mut menu_at: Option<(egui::Pos2, Target)> = None;
        let list = Rect::from_min_max(pos2(rect.min.x, y), pos2(rect.max.x, rect.max.y - if liquid { 10. } else { 0. }));
        let mut lui = App::region(ui, list);
        lui.spacing_mut().item_spacing = vec2(0., 0.);
        lui.set_opacity(va);
        let bar = if self.lib_open { egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded } else { egui::scroll_area::ScrollBarVisibility::AlwaysHidden };
        let out = ScrollArea::vertical().id_salt("lib-list").auto_shrink(false).scroll_bar_visibility(bar)
            .show_rows(&mut lui, row_h, order.len().div_ceil(cols) + (crate::gfx::MINI_GUTTER / row_h).ceil() as usize, |ui, range| {
                let base = ui.opacity();
                for r in range {
                    let (_, row) = ui.allocate_space(vec2(list.width(), row_h));
                    for c in 0..cols {
                        let Some(&ix) = order.get(r * cols + c) else { break };
                        let it = &self.lib_items[ix];
                        let off = it.off.is_some();
                        ui.set_opacity(if off { base * 0.55 } else { base });
                        let offline = it.id == OFFLINE;
                        let on = if offline { self.route == Route::Downloads } else { on_item && self.sel.as_ref().is_some_and(|(k, i)| *k == it.endpoint() && *i == it.id) };
                        let ax = x0 + if view == LibView::Grid { 3. } else { 0. } + c as f32 * (cw + gap);
                        let cell = Rect::from_min_size(pos2(ax, row.min.y), vec2(cw, if view == LibView::Grid { cw } else { row_h }));
                        let hit = tonal(ui, &t, ("li", ix), cell, if view == LibView::Grid { 8. } else { row_rad }, (on && view != LibView::Grid).then_some(sel_fill));
                        if let Some(why) = &it.off {
                            crate::tip::tip(&hit, &base_t, why, false);
                        } else {
                            if !self.lib_open {
                                crate::tip::tip(&hit, &base_t, &it.title, false);
                            }
                            if hit.hovered() && !offline {
                                self.data.detail(ui.ctx(), it.endpoint(), &it.id);
                            }
                        }
                        if hit.clicked() {
                            if let Some(why) = &it.off {
                                crate::toast::info(why.clone());
                            } else {
                                open_item = Some(if offline { (Route::Downloads, "", String::new()) } else { (it.route(), it.endpoint(), it.id.clone()) });
                            }
                        }
                        if let (true, false, Some(pos)) = (hit.secondary_clicked(), offline, hit.interact_pointer_pos()) {
                            menu_at = Some((pos, Target::Item(it.item())));
                        }
                        let tp = ui.painter().clone();
                        let badge = match view {
                            LibView::List => Some((pos2(cell.min.x + 26., cell.center().y), 28.)),
                            LibView::Grid => Some((cell.center(), 30.)),
                            LibView::Grid2 => Some((pos2(cell.max.x - 8. - 12. - 16., cell.min.y + 8. + (cw - 16.) - 12. - 16.), 32.)),
                            LibView::Compact => None,
                        };
                        let (tx, ty, tw) = match view {
                            LibView::Compact => (cell.min.x + 10., cell.center().y, cell.width() - 20.),
                            LibView::List => {
                                let art = Rect::from_center_size(pos2(cell.min.x + 26., cell.center().y), vec2(40., 40.));
                                self.thumb_l(ui, it.thumb.as_deref(), art, if it.round() { 20. } else { 6. }, off, crate::live::list_badge(&it.id));
                                (cell.min.x + 56., cell.center().y, cell.max.x - cell.min.x - 62.)
                            }
                            LibView::Grid => {
                                self.thumb_l(ui, it.thumb.as_deref(), cell, if it.round() { cw / 2. } else { 6. }, off, crate::live::list_badge(&it.id));
                                if on {
                                    tp.rect_stroke(cell.expand(2.), rad(8.), egui::Stroke::new(2., t.tx), egui::StrokeKind::Outside);
                                }
                                if let Some((at, size)) = badge {
                                    if !off && self.play_badge(ui, cell, at, size, ("lib-play", ix)) {
                                        play_req = Some(it.item());
                                    }
                                }
                                continue;
                            }
                            LibView::Grid2 => {
                                let art = Rect::from_min_size(cell.min + vec2(8., 8.), vec2(cw - 16., cw - 16.));
                                self.thumb_l(ui, it.thumb.as_deref(), art, if it.round() { (cw - 16.) / 2. } else { 6. }, off, crate::live::list_badge(&it.id));
                                (art.min.x, art.max.y + 8. + 8., cw - 16.)
                            }
                        };
                        if let Some((at, size)) = badge.filter(|_| view != LibView::Grid) {
                            if !off && self.play_badge(ui, cell, at, size, ("lib-play", ix)) {
                                play_req = Some(it.item());
                            }
                        }
                        let pinned = self.is_pinned(&it.id);
                        let pin_mark = |x: f32, y: f32, col| {
                            if !pinned {
                                return 0.;
                            }
                            icon(ui, icon!("pin"), pos2(x + 6., y), 12., col);
                            16.
                        };
                        if view == LibView::Compact {
                            let tr = trunc(&tp, pos2(tx, ty), tw, &it.title, font_w(13., Weight::Medium), t.tx);
                            let sx = tr.max.x + 6.;
                            let sx = sx + pin_mark(sx, ty, t.ax);
                            let dx = self.source_mark_if(ui, ((lib_mixed || off) && !offline).then_some(it.source.as_deref().unwrap_or("yt")), off, sx, ty, t.tm);
                            trunc(&tp, pos2(sx + dx, ty), (tx + tw - sx - dx).max(0.), &format!("· {}", it.sub), font(12.), t.tm);
                        } else {
                            let dy = if view == LibView::List { 8. } else { 9. };
                            let fade = if view == LibView::List { ta } else { 1. };
                            if fade > 0.01 && tw > 4. {
                                trunc(&tp, pos2(tx, ty - if view == LibView::List { dy } else { 0. }), tw, &it.title, font_w(13., Weight::Medium), t.tx.gamma_multiply(fade));
                                let sy = ty + if view == LibView::List { 9. } else { 17. };
                                let pw = pin_mark(tx, sy, t.ax.gamma_multiply(fade));
                                let dx = pw + if fade > 0.5 { self.source_mark_if(ui, ((lib_mixed || off) && !offline).then_some(it.source.as_deref().unwrap_or("yt")), off, tx + pw, sy, t.tm) } else { 0. };
                                trunc(&tp, pos2(tx + dx, sy), (tw - dx).max(0.), &it.sub, font(12.), t.tm.gamma_multiply(fade));
                            }
                        }
                    }
                }
            });
        if !liquid {
            scroll_fades(&lui, &out, t.s0);
        }
        if let Some((r, kind, id)) = open_item {
            if r == Route::Downloads {
                self.go(r);
            } else {
                self.open(r, Some((kind, id)));
            }
        }
        if let Some(it) = play_req {
            if it.id == OFFLINE {
                let songs = crate::downloads::list();
                self.pl.play_tracks(ui.ctx(), &songs, 0, false);
            } else {
                self.play_item(ui.ctx(), &it, &[]);
            }
        }
        if let Some(m) = menu_at {
            self.ctx_menu = Some(m);
        }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_mixes_kinds_and_sources() {
        let it = |id: &str, kind, source: &str| LibItem { id: id.into(), thumb: None, title: id.into(), sub: String::new(), by: String::new(), kind, editable: false, off: None, source: Some(source.into()) };
        let items = [it("p1", 1, "yt"), it("p2", 1, "yt"), it("p3", 1, "sp"), it("a1", 2, "yt"), it("r1", 3, "yt")];
        let mut order: Vec<usize> = (0..items.len()).collect();
        sort_recents(&mut order, &items, &["r1".into(), "p2".into()]);
        assert_eq!(order, [4, 1, 0, 2, 3]);
    }
}
