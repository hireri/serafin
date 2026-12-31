//! Phone album, playlist and artist pages and the "Show all" shelf page. The data and rules are the desktop's
//! (`App::detail_head`, `detail_playable`, `Data::detail`); only the layout differs: the picture edge to edge at the top, a tray of
//! actions, swipe-to-queue song rows and the page's shelves, all in colours taken from the cover.

use super::home::{dev_scroll, visible_rows, PAD, TOP};
use super::liquid::{self, MaterialKind, PressEffect};
use crate::app::{App, Route};
use crate::data::{credit_line, Credit, Detail, Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use crate::page::{disc_breaks, DISC_H};
use crate::theme::{oklch, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Response, ScrollArea, Sense, Ui};

const BAR_H: f32 = TOP;
/// Whether the page is still scrolled so far up that its header is behind the status bar.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) fn hero_on_top(ctx: &egui::Context) -> bool {
    super::scroll::page_scroll(ctx).offset < ctx.data(|d| d.get_temp::<f32>(hero_id())).unwrap_or(260.) - BAR_H
}

/// The hero's measured height this frame, so the pinned bar knows where the header ends.
fn hero_id() -> egui::Id {
    egui::Id::unique("phone-detail-hero-h")
}

/// Whether a page this size shows its header beside its songs instead of above them.
fn two_panes(full: Rect) -> bool {
    full.width() >= 840. && full.height() >= 600.
}

/// The credit and the line under it, as far as the card a page was opened from tells: worded as the loaded page will have them.
fn peek_lines(kind: &str, i: &Item) -> (Option<String>, String) {
    let sub = i.subtitle.clone().unwrap_or_default();
    match kind {
        "artists" => (None, String::new()),
        "albums" => {
            let (by, year) = match sub.rsplit_once(" · ") {
                Some((a, y)) if crate::live::is_year(y) => (a.to_string(), y.to_string()),
                _ if crate::live::is_year(&sub) => (String::new(), sub),
                _ => (sub, String::new()),
            };
            (Some(by).filter(|b| !b.is_empty()), meta_line("Album", &year))
        }
        _ if i.author.is_some() => (i.author.clone(), String::new()),
        _ => (None, sub),
    }
}

fn meta_line(meta: &str, sub: &str) -> String {
    [meta, sub].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// A list page's own tools: how its songs are sorted and narrowed down, kept in egui's temp data per page so the pinned
/// bar's pill and the list below it see the same state.
#[derive(Clone, Default)]
struct Tools {
    /// Sort column and ascending, as `page::view` takes them (1 title, 2 artist, 3 album, 4 length).
    sort: Option<(usize, bool)>,
    sort_open: bool,
    query: String,
    find_open: bool,
    /// The find field wants the keyboard this frame.
    grab: bool,
}

fn tools_id(page: &str) -> egui::Id {
    egui::Id::unique(("phone-detail-tools", page))
}

#[allow(clippy::too_many_arguments)]
fn adaptive_icon_button(
    ui: &Ui,
    t: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    icon_uri: &'static str,
    icon_size: f32,
    kind: MaterialKind,
    tint: Option<Color32>,
    ink: Option<Color32>,
) -> Response {
    let uid = ui.scope_id().with(id);
    let r = ui.interact(rect, uid, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gel = PressEffect::update(ui, &r, if ui.is_enabled() { 1.0 } else { 0.0 });
    let body = gel.rect;
    let corner = crate::glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    let bd = liquid::surface_adaptive(
        ui.painter(),
        t,
        uid,
        body,
        corner,
        radius,
        kind,
        1.0,
        Some(&gel),
        tint.map(|c| (c.gamma_multiply(0.86), 0.0)),
        tint.is_none(),
    );
    // Adapts as the pill beside it does (`button_group_icons`).
    let col = ink.unwrap_or_else(|| bd.adapt_ink(t, t.tx));
    icon_scaled(ui, icon_uri, body.center(), icon_size, gel.scale, col);
    crate::gfx::hold_hint(&r, icon_uri);
    r
}

impl App {
    /// The round back button, an optional title, and an optional overflow (`...`) button, in the row under the top bar.
    fn back_row(&mut self, ui: &mut Ui, rect: Rect, title: Option<&str>, more: Option<Target>) {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), TOP));
        let (bx, tx) = super::layout::back_x(ui.ctx(), rect.min.x, 44., 12.);
        let c = pos2(bx, r.max.y - 26.);
        let hit = adaptive_icon_button(ui, &t, "detail-back", Rect::from_center_size(c, vec2(44., 44.)), icon!("back"), 24., MaterialKind::Regular, None, None);
        if let Some(title) = title {
            let right = 60.;
            trunc(ui.painter(), pos2(tx, c.y), rect.max.x - right - tx, title, font_w(20., Weight::Bold), t.tx);
        }
        if let Some(target) = more {
            let mc = pos2(rect.max.x - PAD - 22., r.max.y - 26.);
            let mhit = adaptive_icon_button(ui, &t, "detail-more", Rect::from_center_size(mc, vec2(44., 44.)), icon!("more"), 24., MaterialKind::Regular, None, None);
            if mhit.clicked() {
                self.ctx_menu = Some((pos2(mc.x, r.max.y), target));
            }
        }
        if hit.clicked() {
            self.back();
        }
    }

    fn tools(&self, ctx: &egui::Context, page: &str) -> Tools {
        ctx.data(|d| d.get_temp::<Tools>(tools_id(page))).unwrap_or_default()
    }

    fn set_tools(&self, ctx: &egui::Context, page: &str, tools: Tools) {
        ctx.data_mut(|d| d.insert_temp(tools_id(page), tools));
    }

    /// The find field under a list page's actions: a capsule like the library's search box.
    fn find_field(&mut self, ui: &mut Ui, rect: Rect, page: &str, tools: &mut Tools) {
        let t = self.t;
        ui.add_space(12.);
        let (_, r) = ui.allocate_space(vec2(rect.width(), 46.));
        let field = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
        let sid = egui::Id::unique(("phone-detail-find", page));
        super::liquid::search_bar(ui, &t, sid, field, |ui, t| {
            icon(ui, icon!("search"), pos2(field.min.x + 26., field.center().y), 20., t.tm);
            let edit = Rect::from_min_max(pos2(field.min.x + 46., field.min.y), pos2(field.max.x - 46., field.max.y));
            let te = ui.put(edit, egui::TextEdit::singleline(&mut tools.query).id(sid).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER).font(font(16.)).hint_text(egui::RichText::new("Find in this list").color(t.tm)).desired_width(edit.width()));
            super::ime::bind(ui.ctx(), &te, &mut tools.query);
        });
        if tools.grab {
            ui.memory_mut(|m| m.request_focus(sid));
            tools.grab = false;
        }
        if !tools.query.is_empty() {
            let x = Rect::from_center_size(pos2(field.max.x - 26., field.center().y), vec2(40., 40.));
            let hit = ui.interact(x, ui.scope_id().with("detail-find-clear"), Sense::click());
            if hit.is_pointer_button_down_on() {
                ui.painter().circle_filled(x.center(), 18., Color32::from_white_alpha(18));
            }
            icon(ui, icon!("x"), x.center(), 18., t.tm);
            if hit.clicked() {
                tools.query.clear();
            }
        }
    }

    /// Plain pinned back bar shown on error or empty states.
    fn pinned_back_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let hdr = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        ui.painter().rect_filled(super::layout::bleed(ui.ctx(), hdr.with_min_y(status_top)), 0., t.s0);
        let c = pos2(super::layout::back_x(ui.ctx(), rect.min.x, 44., 0.).0, rect.min.y + BAR_H / 2.);
        let hit = adaptive_icon_button(ui, &t, "detail-back", Rect::from_center_size(c, vec2(44., 44.)), icon!("back"), 24., MaterialKind::Regular, None, None);
        if hit.clicked() {
            self.back();
        }
    }

    /// Album, playlist or artist `id` of `kind` ("albums", "playlists", "artists", "spotify").
    pub(crate) fn phone_detail(&mut self, ui: &mut Ui, rect: Rect, kind: &'static str, id: &str) {
        let d = self.data.detail(ui.ctx(), kind, id);
        // Cloned out so no lock is held while drawing: rows read the Liked songs page, which may be this very one.
        let state = match &*d.lock() {
            State::Ready(p) => Ok(p.clone()),
            State::Failed(e) => Err(Some(e.clone())),
            _ => Err(None),
        };
        let loaded = state.as_ref().ok().map(|p| {
            let h = self.detail_head(kind, id, p);
            let own = Self::detail_playable(ui.ctx(), kind, id, p);
            (p, h, own)
        });
        // Opened from somewhere that only knew its id: the library may know the rest.
        if self.peek.as_ref().is_none_or(|i| i.id != id) {
            self.peek = self.lib_items.iter().find(|i| i.id == id).map(|l| {
                let by = Some(l.by.clone()).filter(|b| !b.is_empty());
                Item { author: by.clone().filter(|_| l.kind == 1 && !l.editable), subtitle: by, ..l.item() }
            });
        }
        let peek = self.peek.clone();
        let known = peek.as_ref().and_then(|i| i.thumbnail.clone()).or_else(|| self.data.radio_cover(id));
        let cover = match &loaded {
            Some((p, ..)) => p.item.thumbnail.clone(),
            None => known.clone(),
        };
        if crate::data::is_radio(id) {
            self.radio_hand_over(ui.ctx(), cover.as_deref());
        }
        let (app_t, had_menu) = (self.t, self.ctx_menu.is_some());
        // From the picture that was tapped, while there is one: the page's own is the same at another address, and going over to
        // it would drop the colours until that has loaded too.
        self.t = self.page_theme(ui.ctx(), known.as_deref().or(cover.as_deref()));
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let full = rect.with_min_y(status_top);
        let bed = super::layout::bleed(ui.ctx(), full);
        ui.painter().rect_filled(bed, 0., self.t.s0);
        if let Some((p, ..)) = loaded.as_ref().filter(|_| kind == "playlists") {
            self.playlist_ready(id, p);
        }
        let failed = matches!(state, Err(Some(_)));
        // A tablet on its side: the header stays on the left while the songs scroll beside it.
        let two = !failed && two_panes(bed);
        let (left, right) = if two { full.split_left_right_at_x(bed.min.x + (bed.width() * 0.42).min(520.)) } else { (full, full) };

        let head = |s: &mut Self, ui: &mut Ui| match &loaded {
            Some((p, h, own)) => {
                let banner = (kind == "artists").then_some(p.item.banner.as_deref()).flatten();
                let one = if p.item.r#type == "playlist" { p.item.id.as_str() } else { "" };
                let line = if h.round { h.sub.clone() } else { meta_line(&h.head, &h.sub) };
                s.detail_hero(ui, left.with_min_y(rect.min.y), status_h, h.round, two, &p.item.title, cover.as_deref(), banner, &line, &h.by, p.item.author_avatar.as_deref(), one, p.about().filter(|_| kind == "playlists").as_deref(), false);
                let save = h.save.as_ref().map(|(k, sid, on)| (*k, sid.as_str(), *on));
                s.detail_actions(ui, left, own.as_deref().map_or(&p.tracks[..], Vec::as_slice), save, (kind == "artists").then_some(id), crate::data::is_radio(id).then_some(id), (kind == "playlists" && s.owns(&p.item)).then_some(id));
            }
            None => {
                let title = peek.as_ref().map_or("", |i| i.title.as_str());
                let (by, line) = peek.as_ref().map_or((None, String::new()), |i| peek_lines(kind, i));
                let one = if matches!(kind, "playlists" | "spotify") { id } else { "" };
                s.detail_hero(ui, left.with_min_y(rect.min.y), status_h, kind == "artists", two, title, cover.as_deref(), None, &line, &by.map(|b| (b, None)).into_iter().collect::<Vec<_>>(), peek.as_ref().and_then(|i| i.author_avatar.as_deref()), one, None, title.is_empty());
            }
        };
        if two {
            let mut pane = super::layout::page_region(ui, left);
            pane.spacing_mut().item_spacing = vec2(0., 0.);
            head(self, &mut pane);
        }
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let edit = self.editing(id);
        let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, edit && self.edit_dragging());
        let list = Rect::from_min_max(pos2(rect.min.x, rect.min.y + BAR_H), pos2(rect.max.x, rect.max.y - 90.));
        let area = match if edit { self.edit_scroll(ui.ctx(), list) } else { None } {
            Some(o) => area.vertical_scroll_offset(o),
            None => area,
        };
        let po = area.show_viewport(&mut if two { App::region(ui, right) } else { super::layout::page_region(ui, right) }, |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            if let Err(Some(e)) = &state {
                ui.add_space(status_h + BAR_H);
                let (_, r) = ui.allocate_space(vec2(rect.width(), 80.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, e, font(13.), self.t.tf);
            } else if two {
                ui.add_space(status_h + BAR_H);
            } else {
                head(self, ui);
            }
            if let Some((p, h, _)) = &loaded {
                self.detail_body(ui, right, vp, kind, id, p, h);
            }
            ui.add_space(super::home::bottom(ui.ctx()));
        });
        let off = if two { 0. } else { po.state.clamped_offset().y };
        super::scroll::post(ui.ctx(), pend, &po);
        // The bar for editing comes down as the page's own goes up, and the other way round.
        let ek = if kind == "playlists" { self.edit_k(ui.ctx(), id) } else { 0. };
        let aside = |k: f32| -(status_h + BAR_H + 12.) * k;
        let bar_in = |s: &mut Self, ui: &mut Ui| {
            let cy = rect.min.y + BAR_H / 2. + aside(1. - (2. * ek - 1.).max(0.));
            s.edit_bar(ui, super::layout::back_x(ui.ctx(), rect.min.x, 40., 0.).0 - 20., rect.max.x - PAD, cy);
        };
        if edit {
            self.edit_scrolled(po.state.clamped_offset().y);
            let screen = super::layout::screen(ui.ctx());
            fade_up(ui.painter(), Rect::from_min_max(pos2(bed.min.x, screen.min.y), pos2(rect.max.x, rect.min.y + BAR_H + 8.)), self.t.s0.gamma_multiply(if off > 0. { 0.86 } else { 0.55 }));
            if crate::glass::liquid_on() {
                crate::glass::new_layer(ui.ctx());
            }
            if ek < 0.5 {
                if let Some((p, h, _)) = &loaded {
                    self.detail_bar(ui, rect.translate(vec2(0., aside(2. * ek))), 0., h.round, &p.item.title, None, "", false, Some(Target::Item(p.item.clone())), &[], kind, id);
                }
            } else {
                bar_in(self, ui);
            }
            self.edit_end(ui, rect);
            self.keep_menu_theme(ui.ctx(), had_menu);
            self.t = app_t;
            return;
        }
        match &loaded {
            Some((p, h, own)) => {
                let playable = own.as_deref().map_or(&p.tracks[..], Vec::as_slice);
                let one = if p.item.r#type == "playlist" { p.item.id.as_str() } else { "" };
                if ek >= 0.5 {
                    bar_in(self, ui);
                }
                let rect = rect.translate(vec2(0., aside((2. * ek).min(1.))));
                self.detail_bar(ui, rect, off, h.round, &p.item.title, cover.as_deref(), one, false, Some(Target::Item(p.item.clone())), playable, kind, id);
            }
            None if failed => self.pinned_back_bar(ui, rect),
            None => self.detail_bar(ui, rect, 0., kind == "artists", "", None, "", true, None, &[], kind, id),
        }
        self.keep_menu_theme(ui.ctx(), had_menu);
        self.t = app_t;
        self.detail_sort_sheet(ui.ctx(), kind, id);
    }

    /// A list page's sort sheet: pick a column, pick it again to flip the order.
    fn detail_sort_sheet(&mut self, ctx: &egui::Context, kind: &'static str, page: &str) {
        let mut tools = self.tools(ctx, page);
        if !tools.sort_open || !matches!(kind, "playlists" | "spotify" | "albums") {
            return;
        }
        let mut open = true;
        // (column, label); an album's songs are all from the one album.
        let cols: Vec<(usize, &str)> = crate::page::SORTS.into_iter().enumerate().filter(|(c, _)| kind != "albums" || *c != 3).collect();
        let labels: Vec<String> = cols
            .iter()
            .map(|(i, l)| match tools.sort {
                Some((c, asc)) if *i == c => format!("{l}  {}", if asc { "↑" } else { "↓" }),
                _ => (*l).to_string(),
            })
            .collect();
        let items: Vec<super::sheet::Item> = labels.iter().map(|l| super::sheet::Item::new(l)).collect();
        if let Some(i) = super::sheet::list_sheet(ctx, &self.t, ("detail-sort", page), &mut open, "Sort songs", &items, tools.sort.and_then(|(s, _)| cols.iter().position(|(c, _)| *c == s))) {
            tools.sort = match (cols[i].0, tools.sort) {
                (0, _) => None,
                (i, Some((c, asc))) if i == c => Some((i, !asc)),
                (i, _) => Some((i, true)),
            };
        }
        tools.sort_open = open;
        self.set_tools(ctx, page, tools);
    }

    /// A song or video with no album, shown like a one-track album page.
    pub(crate) fn phone_single(&mut self, ui: &mut Ui, rect: Rect, id: &str) {
        let Some(track) = self.song.clone() else {
            let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
            let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
            let po = area.show_viewport(&mut super::layout::page_region(ui, rect), |ui, _| {
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                ui.add_space(BAR_H);
                let (_, r) = ui.allocate_space(vec2(rect.width(), 80.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "Pick a song", font(13.), self.t.tf);
                ui.add_space(super::home::bottom(ui.ctx()));
            });
            super::scroll::post(ui.ctx(), pend, &po);
            self.pinned_back_bar(ui, rect);
            return;
        };
        let mut artist_id = track.artist_id.clone();
        let mut loading = false;
        // Until its album has been looked up (see `song_to_album`).
        if matches!(track.source.as_str(), "yt" | "youtube") && !track.id.is_empty() {
            let info = self.data.song_info(ui.ctx(), &track.id);
            let g = info.lock();
            match &*g {
                State::Ready(t) => {
                    if artist_id.is_none() {
                        artist_id = t.artist_id.clone();
                    }
                }
                State::Failed(_) => {}
                _ => loading = true,
            }
        }
        let one = std::slice::from_ref(&track);
        let by = crate::data::credits(track.artists.iter().map(String::as_str), &track.artist_ids, artist_id.as_deref());
        let by = if by.is_empty() { vec![(crate::data::UNKNOWN_ARTIST.into(), None)] } else { by };
        let names = credit_line(&by);
        let sub = if loading { String::new() } else { crate::live::summary(one) };
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let scroll_rect = rect.with_min_y(status_top);
        let (app_t, had_menu) = (self.t, self.ctx_menu.is_some());
        self.t = self.page_theme(ui.ctx(), track.thumbnail.as_deref());
        ui.painter().rect_filled(super::layout::bleed(ui.ctx(), scroll_rect), 0., self.t.s0);
        let po = area.show_viewport(&mut super::layout::page_region(ui, scroll_rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            if loading {
                self.detail_hero(ui, rect, status_h, false, false, &track.title, track.thumbnail.as_deref(), None, "", &[], None, "", None, true);
            } else {
                self.detail_hero(ui, rect, status_h, false, false, &track.title, track.thumbnail.as_deref(), None, &meta_line("Single", &sub), &by, None, "", None, false);
                self.detail_actions(ui, rect, one, None, None, None, None);
                self.track_block(ui, rect, vp, one, "tracks", Some(&names));
            }
            ui.add_space(super::home::bottom(ui.ctx()));
        });
        let off = po.state.clamped_offset().y;
        super::scroll::post(ui.ctx(), pend, &po);
        if loading {
            self.detail_bar(ui, rect, 0., false, &track.title, track.thumbnail.as_deref(), "", true, None, &[], "", id);
        } else {
            self.detail_bar(ui, rect, off, false, &track.title, track.thumbnail.as_deref(), "", false, Some(Target::Track(track.clone())), one, "", id);
        }
        self.keep_menu_theme(ui.ctx(), had_menu);
        self.t = app_t;
    }

    /// A menu opened while this page was drawn keeps the page's colours.
    fn keep_menu_theme(&self, ctx: &egui::Context, had_menu: bool) {
        if !had_menu && self.ctx_menu.is_some() {
            ctx.data_mut(|d| d.insert_temp(super::player::menu_theme_id(), self.t));
        }
    }

    /// The page's colours: the app's, with surfaces and accent drawn from the cover once its tone is known.
    pub(crate) fn page_theme(&mut self, ctx: &egui::Context, cover: Option<&str>) -> Theme {
        let (app, Some(url)) = (self.t, cover) else { return self.t };
        if !self.opts.tint {
            return app;
        }
        let picked = self.accent_tone();
        if picked.is_some_and(|(_, c)| c < 0.02) {
            return app;
        }
        let shown = crate::gfx::cover_in(ctx, url);
        self.g.fetch(ctx, url);
        let tone = picked.or_else(|| self.g.tone(url).flatten());
        let k = if picked.is_some() { 1. } else { shown.min(self.g.art_in(ctx, url)) };
        let Some((hue, chroma)) = tone else { return app };
        let mut t = Theme::tinted((hue, chroma), app.dark);
        t.s0 = if app.dark { oklch(0.2, (chroma * 0.4).min(0.045), hue) } else { oklch(0.93, (chroma * 0.3).min(0.03), hue) };
        // Untinted backgrounds keep the cover's colour in the accent and the glow.
        app.lerp(&self.surfaces(t), k)
    }

    /// The colour the picture dissolves into, a richer step of the page's own that eases back to it further down.
    fn foot(&self) -> Color32 {
        if self.opts.tint { crate::theme::mix(self.t.s0, self.t.ax, 0.13) } else { self.t.s0 }
    }

    /// Page header, drawn from the very top of the screen: the picture edge to edge, dissolving into the page, with the
    /// title over its foot and the credit and metadata under that. `pane`: it is the left half of a tablet page, which
    /// stays put, so the picture also dissolves towards the songs beside it. Records its height for the pinned bar.
    #[allow(clippy::too_many_arguments)]
    fn detail_hero(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        status_h: f32,
        round: bool,
        pane: bool,
        title: &str,
        cover: Option<&str>,
        banner: Option<&str>,
        line: &str,
        by: &[Credit],
        author_avatar: Option<&str>,
        one: &str,
        about: Option<&str>,
        bones: bool,
    ) {
        let t = self.t;
        let foot = if pane { t.s0 } else { self.foot() };
        let x = rect.min.x + PAD + 4.;
        let w = rect.width() - 2. * PAD - 8.;
        let screen = super::layout::screen(ui.ctx());
        let badge = if one.is_empty() { None } else { crate::live::list_badge(one) };
        let banner = banner.filter(|_| self.opts.artist_banner);
        // A square, or a video's own shape down to a point; never so tall that the songs start off screen.
        // The picture runs on under the rail; the text stays beside it.
        let bed = super::layout::bleed(ui.ctx(), rect);
        let probe = vec2(bed.width(), bed.width());
        let wide = cover.filter(|_| badge.is_none()).and_then(|u| wide_aspect(ui.ctx(), u, probe)).filter(|a| *a > 1.3);
        // "Framed" artwork floats clear of the edges, as it does in the player.
        const TOP_GAP: f32 = 10.;
        let framed = self.opts.cover_style == 1 && banner.is_none();
        let frame = {
            let a = wide.unwrap_or(1.);
            let w = (rect.width() * if a > 1. { 0.86 } else { 0.68 }).min(screen.height() * if pane { 0.44 } else { 0.38 } * a);
            vec2(w, w / a)
        };
        let band_h = if framed { status_h + BAR_H + TOP_GAP + frame.y } else { (bed.width() / wide.unwrap_or(1.)).max(bed.width() * 0.72).min(screen.height() * if pane { 0.6 } else { 0.5 }) };
        // Over a banner the artist's own picture stands beside the name; without one it is the header's picture.
        const FACE: f32 = 96.;
        // An artist still loading most likely has one.
        let loading = round && self.sel.as_ref().is_some_and(|(k, id)| *k == "artists" && self.data.detail(ui.ctx(), k, id).ready().is_none());
        let face = cover.filter(|_| round && !bones && (banner.is_some() || loading && self.opts.artist_banner));
        let (x, w) = if face.is_some() { (x - 4. + FACE + 16., w - FACE - 8.) } else { (x, w) };
        let size = if face.is_some() { 32. } else if round { 46. } else { 34. };
        let edit = !one.is_empty() && self.editing(one);
        let title_f = font_w(size, Weight::Bold);
        let title_g = if edit { ui.painter().layout(self.draft(false).to_owned(), title_f.clone(), t.tx, w) } else { wrapped(ui.painter(), title, title_f.clone(), t.tx, w, 2) };
        let th = if bones { size } else { title_g.size().y };
        // The title's first line sits on the picture's dissolved foot; a second one goes on below it.
        let credit_h = if !bones && !by.is_empty() { 32. } else { 0. };
        let meta_h = if line.is_empty() { 0. } else { 22. };
        let describe = edit && self.pl_edit.as_ref().is_some_and(|e| self.sources.can(e.source(), "playlist_describe"));
        let about_g = if describe { Some(ui.painter().layout(self.draft(true).to_owned(), font(14.), t.tm, w)) } else { about.map(|a| wrapped(ui.painter(), a, font(14.), t.tm, w, 3)) };
        // Into editing and out of it: the line about the songs gives its place to the description's field, right under the title's.
        let ek = if one.is_empty() { 0. } else { self.edit_k(ui.ctx(), one) };
        let fields = describe || (ek > 0. && !edit && self.data.detail(ui.ctx(), "playlists", one).ready().is_some_and(|d| self.sources.can(d.item.source.as_deref().unwrap_or("yt"), "playlist_describe")));
        const DOWN: f32 = 15.;
        let text_h = about_g.as_ref().map_or(17., |g| g.size().y.max(17.));
        let plain_h = meta_h + if about.is_some() { text_h + 8. } else { 0. };
        let under_h = if fields { egui::lerp(plain_h..=DOWN + text_h + 7., ek) } else { plain_h };
        let face_y = band_h - 72.;
        let title_y = if face.is_some() { face_y + ((FACE - th - 4. - meta_h) / 2.).max(0.) } else if framed { band_h + 22. } else { band_h - size * 1.5 };
        let total = (title_y + th + 4. + credit_h + under_h).max(if face.is_some() { face_y + FACE } else { 0. }) + egui::lerp(18.0..=4., ek);
        let (_, full) = ui.allocate_space(vec2(rect.width(), total));
        ui.ctx().data_mut(|d| d.insert_temp(hero_id(), title_y + th - status_h));
        if !pane {
            let r = Rect::from_min_size(pos2(bed.min.x, full.min.y + band_h), vec2(bed.width(), screen.height()));
            fade_up(ui.painter(), r, foot);
        }
        if full.max.y <= screen.min.y {
            return;
        }

        let band = Rect::from_min_size(pos2(bed.min.x, full.min.y), vec2(bed.width(), band_h));
        // Where the page's own picture is: the whole band, or the round one on the banner.
        let (slot, slot_r) = if face.is_some() {
            (Rect::from_min_size(full.min + vec2(PAD, face_y), vec2(FACE, FACE)), FACE / 2.)
        } else if framed {
            let r = Rect::from_min_size(pos2(full.center().x - frame.x / 2., band.max.y - frame.y), frame);
            (r, if round { frame.y / 2. } else { super::morph::FRAME_R })
        } else {
            (band, 0.)
        };
        // What a cover still flying in has yet to cover.
        ui.painter().rect_filled(band, 0., foot);
        if face.is_some() {
            no_glint(ui.ctx(), true);
            if let Some(u) = banner {
                let ready = cover_texture(ui.ctx(), u, band.size()).is_some();
                let k = ui.ctx().animate_bool_with_time(egui::Id::NULL.with(("banner-fade", u)), ready, if reduced_motion() { 0. } else { 0.25 });
                paint_cover(ui, u, band, rad(0.), Color32::WHITE.gamma_multiply(k));
            }
            no_glint(ui.ctx(), false);
            super::morph::dissolve(ui.painter(), band, (foot, pane), 1.);
        }
        if bones && cover.is_none() {
            ui.painter().rect_filled(band, 0., t.s2);
            super::morph::dissolve(ui.painter(), band, (foot, pane), 1.);
        } else if let Some(v) = self.viewer.as_mut().filter(|v| Some(v.url.as_str()) == cover) {
            // While the picture is enlarged it has left its slot; the viewer flies back to wherever the slot is now.
            (v.from, v.radius) = (slot, slot_r);
            let left = v.left_behind();
            if let Some(u) = cover.filter(|_| slot_r == 0. && left > 0.) {
                no_glint(ui.ctx(), true);
                paint_cover(ui, u, band, rad(0.), Color32::WHITE.gamma_multiply(left));
                no_glint(ui.ctx(), false);
                super::morph::dissolve(ui.painter(), band, (foot, pane), 1.);
            }
        } else {
            let pic = if face.is_some() { cover } else { banner.or(cover) };
            let from = self.origin.as_ref().and_then(|o| o.url.clone()).or_else(|| self.peek.as_ref().and_then(|i| i.thumbnail.clone())).filter(|u| badge.is_none() && Some(u.as_str()) != pic);
            let over = from.as_ref().and(pic).map(|u| {
                let loaded = cover_texture(ui.ctx(), u, slot.size()).is_some();
                (u.to_owned(), ui.ctx().animate_bool_with_time(egui::Id::NULL.with(("hero-fade", u)), loaded, 0.2))
            });
            let bleed = slot_r == 0.;
            no_glint(ui.ctx(), bleed);
            super::morph::hero(ui, slot, rad(slot_r), over.clone(), bleed.then_some((foot, pane)), || {
                if framed && !round {
                    super::morph::frame_shadow(ui.painter(), slot);
                }
                self.thumb_l(ui, from.as_deref().or(pic), slot, slot_r, false, badge);
                if let Some((u, alpha)) = &over {
                    paint_cover(ui, u, slot, rad(slot_r), Color32::WHITE.gamma_multiply(*alpha));
                }
            });
            no_glint(ui.ctx(), false);
        }
        let p = ui.painter().clone();
        let mut y = full.min.y + title_y;
        if bones && title.is_empty() {
            p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(w * 0.55, size * 0.8)), rad(8.), t.s3);
            return;
        }

        // Under the bar the picture is the bar's.
        let below_bar = Rect::from_min_max(pos2(rect.min.x, rect.min.y + BAR_H), rect.max);
        let art_hit = if slot_r > 0. { slot } else { band.with_max_y(y) }.intersect(below_bar);
        // Low on the picture, where a thumb is, but clear of the title over its foot.
        let at = if slot_r > 0. { pos2(slot.center().x, slot.max.y - 36.) } else { pos2(art_hit.center().x, y - 44.) };
        if edit {
            self.edit_picture(ui, art_hit, at, ek);
        } else if ek > 0. {
            if self.data.detail(ui.ctx(), "playlists", one).ready().is_some_and(|d| self.can_image(&d.item)) {
                crate::playlist::picture_button(ui, &t, at, ek);
            }
        } else if let Some(u) = cover.filter(|u| !bones && art_hit.is_positive() && badge.is_none() && cover_aspect(ui.ctx(), u, slot.size()).is_some()) {
            if press(ui, "detail-art", art_hit).clicked() {
                self.open_viewer(ui.ctx(), u, title, slot, slot_r);
            }
        }

        if edit {
            self.edit_text(ui, false, Rect::from_min_size(pos2(x, y), vec2(w, th)), title_f, t.tx);
        } else {
            crate::playlist::field_left(ui, &t, Rect::from_min_size(pos2(x, y), vec2(w, th)), false, ek);
            p.galley(pos2(x, y), title_g, t.tx);
        }
        y += th + 4.;
        if !by.is_empty() && !bones {
            let my = y + credit_h / 2.;
            let f = font_w(16., Weight::Semi);
            let name = credit_line(by);
            let nw = text_w(&p, &name, f.clone()).min(w - 32.);
            let aid = by[0].1.as_deref();
            let pic = author_avatar
                .map(str::to_owned)
                .or_else(|| self.data.detail(ui.ctx(), "artists", aid?).ready().and_then(|d| d.item.thumbnail.clone()));
            self.avatar(ui, pic.as_deref(), pos2(x + 12., my), 12., Some(&name));
            trunc(&p, pos2(x + 32., my), w - 32., &name, f.clone(), t.tx);
            let line = Rect::from_min_size(pos2(x + 32., my - 20.), vec2(nw, 40.));
            for (mut b, i, id) in crate::player::artist_spans(&p, line, f, by) {
                // The avatar is part of the first name's link.
                if i == 0 {
                    b.min.x = x - 6.;
                }
                let b = b.intersect(below_bar);
                if b.is_positive() && ui.interact(b, ui.scope_id().with(("detail-by", i)), Sense::click()).clicked() {
                    self.open_artist(&id);
                }
            }
        }
        y += credit_h;
        trunc(&p, pos2(x, y + meta_h / 2.), w, line, font(14.), t.tm.gamma_multiply(if fields { (1. - 2. * ek).max(0.) } else { 1. }));
        let at = Rect::from_min_size(pos2(x, y + if fields { egui::lerp(meta_h + 6. ..=DOWN, ek) } else { meta_h + 6. }), vec2(w, text_h));
        if describe {
            self.edit_text(ui, true, at, font(14.), t.tm);
        } else {
            if fields {
                crate::playlist::field_left(ui, &t, at, true, ek);
            }
            if let Some(g) = about_g {
                p.galley(at.min, g, t.tm);
            }
        }
    }

    /// Pinned top bar (Back, More) plus the solid sticky strip (mini cover, title, Play) that fades in as one unit once scrolled past the hero.
    #[allow(clippy::too_many_arguments)]
    fn detail_bar(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        off: f32,
        round: bool,
        title: &str,
        cover: Option<&str>,
        one: &str,
        bones: bool,
        more: Option<Target>,
        playable: &[Track],
        kind: &'static str,
        page: &str,
    ) {
        let t = self.t;
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let ease = |x: f32| bezier(0.22, 1., 0.36, 1., x);
        let dur = if reduced_motion() { 0. } else { 0.22 };
        let hero_h = ui.ctx().data(|d| d.get_temp::<f32>(hero_id())).unwrap_or(260.);
        let bar_k = if bones { 0. } else { tween(ui.ctx(), ui.scope_id().with("phone-bar"), if off > hero_h - BAR_H { 1. } else { 0. }, dur, ease) };
        let bar_rect = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        let bar_cy = rect.min.y + BAR_H / 2.;
        let bed = super::layout::bleed(ui.ctx(), rect);
        let badge = if one.is_empty() { None } else { crate::live::list_badge(one) };
        let has_play = !bones && !playable.is_empty();
        let btn_s = if crate::glass::liquid_on() { 40. } else { 44. };
        let btn_edge = PAD;
        let play_s = if crate::glass::liquid_on() { 40. } else { 32. };
        let btn_gap = if crate::glass::liquid_on() { 10. } else { 6. };
        // The top-right pill: this page's own tools, then its menu, in one capsule (glass when that is on, the same shape in a flat fill when not).
        let tools_n = if more.is_some() { match kind { "albums" if playable.len() < 2 => 0, "playlists" | "spotify" | "albums" => 2, "artists" => 1, _ => 0 } } else { 0 };
        let pill_n = tools_n + more.is_some() as usize;
        let right_base = if pill_n > 0 { btn_edge + pill_n as f32 * btn_s + btn_gap } else { PAD };

        if status_h > 0. && bar_k < 0.99 {
            let scrim = Rect::from_min_max(pos2(bed.min.x, status_top), pos2(rect.max.x, rect.min.y + 12.));
            fade_up(ui.painter(), scrim, t.s0.gamma_multiply(0.55 * (1. - bar_k)));
        }

        let liquid = crate::glass::liquid_on();
        if liquid {
            crate::glass::new_layer(ui.ctx());
        }
        if bar_k > 0.01 {
            let dy = -5. * (1. - bar_k);
            let mut title_ink = t.tx;
            if liquid {
                let scrim = Rect::from_min_max(pos2(bed.min.x, status_top), pos2(rect.max.x, bar_rect.max.y + 18.));
                fade_up(ui.painter(), scrim, t.s0.gamma_multiply(0.86 * bar_k));
            } else {
                let [r, g, b, _] = t.s0.to_srgba_unmultiplied();
                ui.painter().rect_filled(bar_rect.with_min_x(bed.min.x).with_min_y(status_top), 0., egui::Color32::from_rgba_unmultiplied(r, g, b, (255. * bar_k).round() as u8));
                ui.painter().hline(bed.x_range(), bar_rect.max.y, egui::Stroke::new(1., t.edge().gamma_multiply(bar_k)));
            }

            let mut bui = ui.new_child(egui::UiBuilder::new().id_salt("phone-bar-content").max_rect(bar_rect));
            bui.set_clip_rect(bar_rect.expand2(vec2(0., 8.)).intersect(ui.clip_rect()));
            bui.set_opacity(bar_k);

            let pill_l = super::layout::back_x(ui.ctx(), rect.min.x, btn_s, btn_gap).1;
            let right_pad = right_base + if has_play { play_s + btn_gap } else { 0. };
            let pill_r = (rect.max.x - right_pad).max(pill_l + 60.);
            let (mini_x, mini_sz) = if liquid {
                let pill = Rect::from_min_max(pos2(pill_l, bar_cy - 20. + dy), pos2(pill_r, bar_cy + 20. + dy));
                let bd = liquid::surface_adaptive(
                    bui.painter(),
                    &t,
                    bui.scope_id().with("detail-title-pill"),
                    pill,
                    crate::glass::capsule((pill.width(), pill.height())),
                    20.,
                    MaterialKind::Regular,
                    bar_k,
                    None,
                    None,
                    true,
                );
                title_ink = bd.ink_theme(&t).tx;
                (pill.min.x + 6., 28.)
            } else {
                (pill_l, 32.)
            };
            let mini = Rect::from_min_size(pos2(mini_x, bar_cy - mini_sz * 0.5 + dy), vec2(mini_sz, mini_sz));
            let mr = if round { mini_sz * 0.5 } else { 6. };
            if bar_k > 0.5 {
                let over = self
                    .origin
                    .as_ref()
                    .and_then(|o| o.url.as_deref())
                    .filter(|u| badge.is_none() && Some(*u) != cover)
                    .and(cover)
                    .map(|u| (u.to_owned(), 1.));
                super::morph::hero(&bui, mini, rad(mr), over, None, || {
                    self.thumb_l(&bui, cover, mini, mr, false, badge);
                });
            } else {
                self.thumb_l(&bui, cover, mini, mr, false, badge);
            }

            let tx = mini.max.x + 9.;
            let max_w = (pill_r - if liquid { 12. } else { 0. } - tx).max(40.);
            trunc(bui.painter(), pos2(tx, bar_cy + dy), max_w, title, font_w(if liquid { 14.5 } else { 16. }, Weight::Bold), title_ink);

            if has_play {
                let pc = pos2(rect.max.x - right_base - play_s * 0.5, bar_cy + dy);
                let pr = Rect::from_center_size(pc, vec2(play_s, play_s));
                let play_ic = if liquid { 20. } else { 17. };
                if bar_k > 0.5 {
                    if liquid::icon_button(&bui, &t, "detail-compact-play", pr, icon!("play"), play_ic, MaterialKind::Regular, Some(t.ax), t.s0).clicked() {
                        self.touch_page();
                        let here = self.origin_here(ui.ctx());
                        self.pl.play_tracks(ui.ctx(), playable, 0, false, here);
                    }
                } else {
                    let corner = crate::glass::capsule((pr.width(), pr.height()));
                    liquid::surface(bui.painter(), &t, pr, corner, play_s * 0.5, MaterialKind::Regular, bar_k, None, Some((t.ax.gamma_multiply(0.86), 0.0)));
                    icon(&bui, icon!("play"), pc, play_ic, t.s0);
                }
            }
        }

        // Pinned Back and More buttons.
        let back_c = pos2(super::layout::back_x(ui.ctx(), rect.min.x, btn_s, 0.).0, bar_cy);
        let back_hit = adaptive_icon_button(ui, &t, "detail-back", Rect::from_center_size(back_c, vec2(btn_s, btn_s)), icon!("back"), 22., MaterialKind::Regular, None, None);
        if back_hit.clicked() {
            self.back();
        }

        if pill_n > 0 {
            let tools = self.tools(ui.ctx(), page);
            let mut icons: Vec<(&'static str, f32, Color32, bool)> = Vec::with_capacity(pill_n);
            if more.is_some() {
                match kind {
                    "playlists" | "spotify" | "albums" if tools_n == 2 => {
                        icons.push((icon!("sort"), 20., t.tx, true));
                        icons.push((icon!("search"), 20., if tools.find_open { t.ax } else { t.tx }, true));
                    }
                    "artists" => icons.push((icon!("mlink"), 20., t.tx, true)),
                    _ => {}
                }
                icons.push((icon!("more"), 20., t.tx, true));
            }
            let pill = Rect::from_min_size(pos2(rect.max.x - btn_edge - pill_n as f32 * btn_s, bar_cy - btn_s * 0.5), vec2(pill_n as f32 * btn_s, btn_s));
            if let Some(i) = liquid::button_group_icons(ui, &t, ui.scope_id().with(("detail-pill", page)), pill, &icons) {
                if i == pill_n - 1 {
                    if let Some(target) = more {
                        self.ctx_menu = Some((pos2(pill.max.x - btn_s * 0.5, rect.min.y + BAR_H), target));
                    }
                } else if kind == "artists" {
                    if let Some(Target::Item(it)) = &more {
                        ui.ctx().copy_text(crate::menu::item_link(it));
                        crate::toast::info("Link copied");
                    }
                } else {
                    let mut tools = tools;
                    if i == 0 {
                        tools.sort_open = true;
                    } else {
                        tools.find_open = !tools.find_open;
                        if tools.find_open {
                            tools.grab = true;
                        } else {
                            tools.query.clear();
                        }
                    }
                    self.set_tools(ui.ctx(), page, tools);
                }
            }
        }
    }

    /// [`App::detail_tray`], which closes up while the playlist `own` is being edited.
    #[allow(clippy::too_many_arguments)]
    fn detail_actions(&mut self, ui: &mut Ui, rect: Rect, playable: &[Track], save: Option<(&'static str, &str, bool)>, discography: Option<&str>, radio: Option<&str>, own: Option<&str>) {
        const ALL: f32 = 56. + 18.;
        let ek = own.map_or(0., |id| self.edit_k(ui.ctx(), id));
        if ek <= 0. {
            return self.detail_tray(ui, rect, playable, save, discography, radio, own);
        }
        let at = pos2(rect.min.x, ui.cursor().min.y);
        let (_, r) = ui.allocate_space(vec2(rect.width(), ALL * (1. - ek)));
        if ek < 1. {
            let mut c = ui.new_child(egui::UiBuilder::new().id_salt("tray").max_rect(Rect::from_min_size(at, vec2(rect.width(), ALL))));
            c.set_clip_rect(r.intersect(ui.clip_rect()));
            c.set_opacity(1. - ek);
            self.detail_tray(&mut c, rect, playable, save, discography, radio, own);
        }
    }

    /// The page's actions in one tray, shaped like the dock: Play fills what the other two leave. They are Shuffle and
    /// Favourite (Edit on the user's own playlist; an artist's Discography; a radio has Save and Refresh). While one of the page's own songs is up, Play is its play and pause.
    fn detail_tray(&mut self, ui: &mut Ui, rect: Rect, playable: &[Track], save: Option<(&'static str, &str, bool)>, discography: Option<&str>, radio: Option<&str>, own: Option<&str>) {
        const H: f32 = 56.;
        const IN: f32 = 5.;
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), H));
        let tray = Rect::from_min_size(pos2(rect.min.x + PAD, r.min.y), vec2((rect.width() - 2. * PAD).min(440.), H));
        ui.painter().rect_filled(tray, rad(H / 2.), t.tx.gamma_multiply(0.08));
        let ours = !playable.is_empty() && self.page_playing(ui.ctx(), playable);
        let on = ours && self.pl.playing;
        let side = H - 2. * IN;
        let can_keep = radio.is_some() && !playable.is_empty();
        let refreshing = radio.is_some_and(|id| self.data.refreshing_radio(id));
        let saving = radio.is_some_and(|id| self.data.saving_radio(id));
        let mut x = tray.max.x - IN - side / 2.;
        let mut button = |key: &str, ic: &'static str, ink: Color32| {
            let c = pos2(x, tray.center().y);
            x -= side + 4.;
            let (hit, gel) = liquid::plain_press_button(ui, &t, ("detail-btn", key), Rect::from_center_size(c, vec2(side, side)), side / 2., Color32::TRANSPARENT, false);
            let c = gel.rect.center();
            match key {
                "refresh" => crate::page::turning_icon(ui, radio.unwrap_or(""), ic, c, 22., gel.scale, ink, refreshing),
                "keep" if saving => crate::page::spinner(ui.painter(), c, 10., ui.input(|i| i.time) as f32, ink),
                _ => icon_scaled(ui, ic, c, 22., gel.scale, ink),
            }
            crate::gfx::hold_hint(&hit, ic);
            hit.clicked()
        };
        let (mut toggle_save, mut open_disc) = (false, false);
        let edit = own.is_some() && button("edit", icon!("pencil"), t.tx);
        let (mut keep, mut refresh) = (false, false);
        if radio.is_some() {
            refresh = button("refresh", icon!("refresh"), t.tx);
            keep = button("keep", icon!("msave"), if can_keep { t.tx } else { t.tf });
        }
        if let Some((_, _, saved)) = save {
            toggle_save = button("save", if saved { icon!("starf") } else { icon!("star") }, if saved { t.ax } else { t.tx });
        } else if discography.is_some() {
            open_disc = button("discography", icon!("alb"), t.tx);
        }
        // An empty one has nothing to play, only songs to be found.
        let fill = own.filter(|_| playable.is_empty());
        let add = fill.is_none() && own.is_some() && button("add", icon!("plus"), t.tx);
        let shuffle = fill.is_none() && button("shuffle", icon!("shuf"), t.tx);
        let body = Rect::from_min_max(tray.min + vec2(IN, IN), pos2(x + side / 2., tray.max.y - IN));

        let hit = ui.interact(body, ui.scope_id().with("detail-play"), Sense::click());
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let pe = PressEffect::update(ui, &hit, 1.0);
        let b = pe.rect;
        ui.painter().rect_filled(b, rad(b.height() * 0.5), t.ax.gamma_multiply(1.0 - 0.12 * pe.amount.clamp(0., 1.)));
        let (word, ic) = if fill.is_some() { ("Add songs", icon!("plus")) } else if on { ("Pause", icon!("pause")) } else { ("Play", icon!("play")) };
        let label = font_w(16. * pe.scale, Weight::Semi);
        let (icon_s, gap) = (20. * pe.scale, 8. * pe.scale);
        let lx = b.center().x - (icon_s + gap + text_w(ui.painter(), word, label.clone())) * 0.5;
        icon_scaled(ui, ic, pos2(lx + icon_s * 0.5, b.center().y), 20., pe.scale, t.on_ax);
        ui.painter().text(pos2(lx + icon_s + gap, b.center().y), Align2::LEFT_CENTER, word, label, t.on_ax);

        if let (true, Some(id)) = (add || hit.clicked() && fill.is_some(), own) {
            self.find_songs(id, Rect::NOTHING);
        } else if hit.clicked() && ours {
            self.pl.toggle(ui.ctx());
        } else if hit.clicked() || shuffle {
            self.touch_page();
            let here = self.origin_here(ui.ctx());
            self.pl.play_tracks(ui.ctx(), playable, 0, shuffle, here);
        }
        if let (true, Some(id)) = (edit, own) {
            self.edit_page(id);
        }
        if let (true, Some((k, sid, saved))) = (toggle_save, save) {
            self.data.save(ui.ctx(), k, sid, !saved);
        }
        if let Some(id) = radio {
            if refresh {
                self.data.refresh_radio(ui.ctx(), id);
            }
            if keep && can_keep && !saving {
                self.data.save_radio(ui.ctx(), id);
            } else if keep && !can_keep {
                crate::toast::info("Sign in to a service that can keep playlists");
            }
        }
        if let (true, Some(id)) = (open_disc, discography) {
            self.open(Route::Discography, Some(("discography", id.to_string())));
        }
        ui.add_space(18.);
    }

    #[allow(clippy::too_many_arguments)]
    fn detail_body(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, kind: &'static str, id: &str, p: &std::sync::Arc<Detail>, h: &crate::live::Head) {
        let t = self.t;
        self.pl_ctx = (kind == "playlists" && self.owns(&p.item)).then(|| id.to_string());
        // Page-specific actions not in the overflow menu
        if kind == "spotify" {
            ui.add_space(12.);
            let (_, cr) = ui.allocate_space(vec2(rect.width(), super::home::CHIP_H));
            let hit = self.chip_row(ui, "detail-chips", rect, cr.min.y, &["Export"], usize::MAX);
            if hit == 0 {
                self.data.export_spotify(ui.ctx(), &p.item.title, &p.tracks);
            }
        }
        if kind == "playlists" {
            let needs = self.sources.missing(&p.tracks);
            self.needs(ui, (rect.min.x + PAD, rect.max.x - PAD), &needs);
        }
        if self.editing(id) {
            ui.add_space(12.);
            self.edit_rows(ui, (rect.min.x + PAD, rect.max.x - PAD), self.row_metrics().0);
            if self.edit_k(ui.ctx(), id) < 1. {
                self.suggested(ui, (rect.min.x + PAD - 10., rect.max.x - PAD + 10.), self.row_metrics().0, kind, id, p);
            }
            return;
        }
        // The page's own tools: a sort, and a find field while it is open, narrow and reorder the songs in front of them.
        let mut tools = self.tools(ui.ctx(), id);
        if tools.find_open {
            self.find_field(ui, rect, id, &mut tools);
            self.set_tools(ui.ctx(), id, tools.clone());
        }
        // Songs
        if !p.tracks.is_empty() {
            ui.add_space(12.);
            // Kept until the page, the query or the sort changes: sorting and copying a long list every frame costs frames.
            type View = (std::sync::Arc<Detail>, String, Option<(usize, bool)>, std::sync::Arc<Vec<Track>>);
            let filtered = (tools.sort.is_some() || !tools.query.trim().is_empty()).then(|| {
                let key = egui::Id::unique("phone-detail-view");
                match ui.ctx().data(|d| d.get_temp::<View>(key)) {
                    Some((a, q, s, v)) if std::sync::Arc::ptr_eq(&a, p) && q == tools.query && s == tools.sort => v,
                    _ => {
                        let v: std::sync::Arc<Vec<Track>> = std::sync::Arc::new(crate::page::view(&p.tracks, &tools.query, tools.sort).into_iter().map(|i| p.tracks[i].clone()).collect());
                        ui.ctx().data_mut(|d| d.insert_temp::<View>(key, (p.clone(), tools.query.clone(), tools.sort, v.clone())));
                        v
                    }
                }
            });
            let tracks: &[Track] = filtered.as_ref().map_or(&p.tracks[..], |v| v);
            if tracks.is_empty() {
                let (_, r) = ui.allocate_space(vec2(rect.width(), 56.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "No songs match", font(14.), t.tm);
            } else {
                self.track_block(ui, rect, vp, tracks, "tracks", (kind == "albums").then_some(credit_line(&h.by).as_str()));
            }
        }
        if tools.query.trim().is_empty() {
            self.suggested(ui, (rect.min.x + PAD - 10., rect.max.x - PAD + 10.), self.row_metrics().0, kind, id, p);
        }
        // The page's shelves; an artist's Top songs are rows
        if kind == "artists" {
            self.you_row(ui, rect, &p.item.title);
        }
        let mut latest = if kind == "artists" { crate::live::latest_release(&p.sections) } else { None };
        for s in &p.sections {
            // Under the top songs, or first where there are none.
            if !matches!(s.title.as_str(), "Top songs" | "Songs") {
                self.latest_row(ui, rect, latest.take());
            }
            self.detail_section(ui, rect, vp, s, kind == "artists");
        }
        if !h.note.is_empty() {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 40.));
            ui.painter().text(pos2(rect.min.x + PAD, r.center().y), Align2::LEFT_CENTER, &h.note, font(13.), t.tf);
        }
    }

    /// How much you have played this artist, opening your history; nothing for one you have not played.
    fn you_row(&mut self, ui: &mut Ui, rect: Rect, name: &str) {
        let Some(you) = self.you(ui.ctx(), name) else { return };
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), 64.));
        let hit = ui.interact(r, ui.scope_id().with("you"), Sense::click());
        let k = held(ui, &hit);
        let from = mark(ui);
        let art = Rect::from_min_size(pos2(rect.min.x + PAD, r.center().y - 24.), vec2(48., 48.));
        super::home::cover_at(ui, you.top.thumbnail.as_deref(), art, rad(10.));
        let (x, right) = (art.max.x + 14., rect.max.x - PAD);
        icon(ui, icon!("fwd"), pos2(right - 9., r.center().y), 18., t.tm);
        let w = right - 30. - x;
        trunc(ui.painter(), pos2(x, r.center().y - 10.), w, &format!("You’ve played them {}", crate::live::times(you.plays)), font_w(15., Weight::Semi), t.tx);
        trunc(ui.painter(), pos2(x, r.center().y + 11.), w, &format!("{}, mostly {}", you.rank(), you.top.title), font(13.), t.tm);
        squish(ui, from, r.center(), 1. - 0.04 * k);
        if hit.clicked() {
            self.open(Route::History, None);
        }
    }

    fn latest_row(&mut self, ui: &mut Ui, rect: Rect, latest: Option<(&Item, String)>) {
        let Some((it, line)) = latest else { return };
        let t = self.t;
        self.section_head(ui, rect, "Latest release", false);
        let (_, r) = ui.allocate_space(vec2(rect.width(), 112.));
        let cell = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
        let hit = ui.interact(cell, ui.scope_id().with("latest"), Sense::click());
        let (k, from) = (held(ui, &hit), mark(ui));
        let art = Rect::from_min_size(cell.min, vec2(112., 112.));
        let away = self.card_lift(ui, &hit, cell, it, art, rad(14.), 0.03 * k, |_| {});
        super::morph::card(ui, "latest", &it.id, art, rad(14.), || if !away {
            super::home::cover_at(ui, it.thumbnail.as_deref(), art, rad(14.))
        });
        let (x, w) = (art.max.x + 16., cell.max.x - art.max.x - 16.);
        let g = wrapped(ui.painter(), &it.title, font_w(18., Weight::Bold), t.tx, w, 2);
        let (y, h) = (cell.center().y - (g.size().y + 22.) / 2., g.size().y);
        ui.painter().galley(pos2(x, y), g, t.tx);
        trunc(ui.painter(), pos2(x, y + h + 12.), w, &line, font(14.), t.tm);
        squish(ui, from, cell.center(), 1. - 0.03 * k);
        if hit.clicked() {
            self.morph_from("latest", &it.id, it.thumbnail.as_deref(), None);
            self.open_item(ui.ctx(), it);
        }
    }

    /// `tracks` as swipe rows, only the visible ones drawn; a tap plays the list from there.
    pub(crate) fn track_block(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, tracks: &[Track], key: &str, album: Option<&str>) {
        self.track_block_shown(ui, rect, vp, tracks, tracks.len(), key, album);
    }

    fn track_block_shown(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, tracks: &[Track], shown: usize, key: &str, album: Option<&str>) {
        let shown = shown.min(tracks.len());
        let (rh, _) = self.row_metrics();
        // Only an album is split by disc.
        let breaks = album.map_or_else(Vec::new, |_| disc_breaks(&tracks[..shown]));
        let extra = breaks.len() as f32 * DISC_H;
        let (_, body) = ui.allocate_space(vec2(rect.width(), shown as f32 * rh + extra));
        let mut play = None;
        let seen = visible_rows(ui, vp, body, rh, shown);
        self.row_in = self.pl_ctx.as_ref().filter(|_| key == "tracks").map_or(0., |id| self.edit_k(ui.ctx(), id));
        // Dividers push rows down, so earlier ones than the range says can be on screen.
        for n in seen.start.saturating_sub((extra / rh).ceil() as usize)..seen.end {
            let above = breaks.partition_point(|&b| b <= n) as f32 * DISC_H;
            let row = Rect::from_min_size(pos2(rect.min.x + PAD, body.min.y + n as f32 * rh + above), vec2(rect.width() - 2. * PAD, rh));
            if breaks.binary_search(&n).is_ok() {
                let head = Rect::from_min_size(row.min - vec2(0., DISC_H), vec2(row.width(), DISC_H));
                self.disc_divider(&mut App::region(ui, head), tracks[n].disc.unwrap_or(0), (head.min.x, head.max.x));
            }
            let tr = &tracks[n];
            let lead = album.map(|_| tr.track_no.unwrap_or(n as u32 + 1));
            // The album's own artist is on the page already, so a row names one only when it is somebody else.
            let own = album.is_some_and(|a| tr.artists.is_empty() || tr.artists.join(", ") == a);
            let had_menu = self.ctx_menu.is_some();
            if self.song_row_as(ui, row, &tr.item(), own.then_some(""), (key, n), lead) {
                play = Some(n);
            }
            // A row of a playlist the user can edit offers to remove the song.
            if let (false, "tracks", Some(pid), Some((_, menu @ Target::Track(_)))) = (had_menu, key, &self.pl_ctx, &mut self.ctx_menu) {
                *menu = Target::PlTrack(tr.clone(), pid.clone());
            }
        }
        self.row_in = 0.;
        if let Some(n) = play {
            self.touch_page();
            let here = self.origin_here(ui.ctx());
            self.pl.play_tracks(ui.ctx(), tracks, n, false, here);
        }
    }

    fn detail_section(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, s: &Section, top_songs: bool) {
        let songs: Vec<Track> = s.items.iter().filter(|i| i.r#type == "song").map(|i| i.track()).collect();
        if top_songs && matches!(s.title.as_str(), "Top songs" | "Songs") && songs.len() == s.items.len() {
            self.section_head(ui, rect, &s.title, false);
            return self.track_block_shown(ui, rect, vp, &songs, 5, "top", None);
        }
        let items: Vec<&Item> = s.items.iter().collect();
        if !items.is_empty() {
            self.card_shelf(ui, rect, &s.title, &items);
        }
    }

    /// A home shelf listed in full: a grid of covers: two across on a phone, more on a tablet.
    pub(crate) fn phone_shelf(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let Some((_, title)) = self.sel.clone() else { return };
        let items: Vec<Item> = match self.shelf.clone().filter(|s| s.0 == title) {
            Some((_, items)) => items,
            None => {
                let d = self.data.clone();
                let g = d.home.lock();
                let State::Ready(secs) = &*g else { return };
                let kind = crate::live::CHIPS[self.home_chip].1;
                secs.iter().filter(|s| s.title == title).flat_map(|s| &s.items).filter(|i| kind.is_empty() || i.r#type == kind).cloned().collect()
            }
        };
        let cols = ((rect.width() / 200.) as usize).max(2);
        let cw = (rect.width() - 2. * PAD - 12. * (cols - 1) as f32) / cols as f32;
        let rh = cw + 8. + 20. + 20. + 12.;
        let rows = items.len().div_ceil(cols);
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-shelf", &title)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, ("phone-shelf", &title), area, false, false);
        let po = area.show_viewport(&mut super::layout::page_region(ui, rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.back_row(ui, rect, Some(&title), None);
            ui.add_space(8.);
            let (_, body) = ui.allocate_space(vec2(rect.width(), rows as f32 * rh));
            for r in visible_rows(ui, vp, body, rh, rows) {
                for c in 0..cols {
                    let Some(it) = items.get(r * cols + c) else { break };
                    let cell = Rect::from_min_size(pos2(rect.min.x + PAD + c as f32 * (cw + 12.), body.min.y + r as f32 * rh), vec2(cw, rh));
                    let hit = ui.interact(cell, ui.scope_id().with(("shelf-card", r, c)), Sense::click());
                    let art = Rect::from_min_size(cell.min, vec2(cw, cw));
                    let (k, from) = (held(ui, &hit), mark(ui));
                    let ar = if it.r#type == "artist" { cw / 2. } else { 14. };
                    let away = self.card_lift(ui, &hit, cell, it, art, rad(ar), 0.04 * k, |s| s.thumb = true);
                    super::morph::card(ui, "grid", &it.id, art, rad(ar), || if !away {
                        self.thumb(ui, it.thumbnail.as_deref(), art, ar)
                    });
                    let ty = cell.min.y + cw + 8. + 10.;
                    title_trunc(ui, ui.painter(), pos2(cell.min.x, ty), cw, &it.title, font_w(14., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
                    trunc(ui.painter(), pos2(cell.min.x, ty + 20.), cw, it.sub(), font(13.), t.tm);
                    squish(ui, from, cell.center(), 1. - 0.04 * k);
                    if hit.clicked() {
                        self.morph_from("grid", &it.id, it.thumbnail.as_deref(), None);
                        self.open_item(ui.ctx(), it);
                    }
                }
            }
            ui.add_space(super::home::bottom(ui.ctx()));
        });
        super::scroll::post(ui.ctx(), pend, &po);
    }
}
