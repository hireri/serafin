//! Phone album, playlist and artist pages and the "Show all" shelf page. The data and rules are the desktop's
//! (`App::detail_head`, `detail_playable`, `Data::detail`); only the layout differs: a centred header, a row of
//! actions, swipe-to-queue song rows and the page's shelves.

use super::home::{dev_scroll, visible_rows, BOTTOM, PAD, TOP};
use crate::app::{App, Route};
use crate::data::{Detail, Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use eframe::egui::{self, pos2, vec2, Align2, Rect, ScrollArea, Sense, Ui};

const ROW: f32 = 60.;

impl App {
    /// The round back button and (optionally) a title, in the row under the top bar.
    fn back_row(&mut self, ui: &mut Ui, rect: Rect, title: Option<&str>) {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), TOP + 52.));
        let c = pos2(rect.min.x + 8. + 22., r.max.y - 26.);
        let hit = ui.interact(Rect::from_center_size(c, vec2(48., 48.)), ui.scope_id().with("detail-back"), Sense::click());
        if hit.is_pointer_button_down_on() {
            ui.painter().circle_filled(c, 22., t.s2);
        }
        icon(ui, icon!("back"), c, 24., t.tx);
        if let Some(title) = title {
            trunc(ui.painter(), pos2(c.x + 34., c.y), rect.max.x - PAD - c.x - 34., title, font_w(20., Weight::Bold), t.tx);
        }
        if hit.clicked() {
            self.back();
        }
    }

    /// A round 48px action button; true when tapped.
    fn round_btn(&self, ui: &Ui, key: &str, c: egui::Pos2, ic: &'static str, on: bool) -> bool {
        let t = self.t;
        let hit = ui.interact(Rect::from_center_size(c, vec2(48., 48.)), ui.scope_id().with(("detail-btn", key)), Sense::click());
        let fill = if on { t.axc } else if hit.is_pointer_button_down_on() { t.s3 } else { t.s2 };
        ui.painter().circle_filled(c, 24., fill);
        icon(ui, ic, c, 24., if on { t.tx } else { t.tm.lerp_to_gamma(t.tx, 0.4) });
        hit.clicked()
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
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let peek = self.peek.clone().filter(|i| i.id == id);
        let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
        let po = area.show_viewport(&mut App::region(ui, rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.back_row(ui, rect, None);
            match &state {
                Ok(p) => self.detail_body(ui, rect, vp, kind, id, p),
                Err(Some(e)) => {
                    let (_, r) = ui.allocate_space(vec2(rect.width(), 80.));
                    trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, e, font(13.), self.t.tf);
                }
                Err(None) => {
                    let (title, cover) = peek.as_ref().map_or(("", None), |i| (i.title.as_str(), i.thumbnail.as_deref().filter(|_| !(kind == "artists" && id.starts_with("UC")))));
                    self.detail_head_block(ui, rect, kind == "artists", title, cover, "", None, "", true);
                }
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
    }

    /// Cover, title, who it is by and the subtitle, all centred. `bones` draws the placeholder lines of a page still loading.
    #[allow(clippy::too_many_arguments)]
    fn detail_head_block(&mut self, ui: &mut Ui, rect: Rect, round: bool, title: &str, cover: Option<&str>, sub: &str, by: Option<(&str, Option<&str>)>, one: &str, bones: bool) {
        let t = self.t;
        let side = (rect.width() - 96.).clamp(160., 260.);
        let (_, r) = ui.allocate_space(vec2(rect.width(), side + 18. + 62. + 14. + 22. + 20. + 18.));
        let art = Rect::from_center_size(pos2(rect.center().x, r.min.y + side / 2.), vec2(side, side));
        let ar = if round { side / 2. } else { 14. };
        let badge = if one.is_empty() { None } else { crate::live::list_badge(one) };
        // The picture tapped to get here stays under the page's own until that has loaded, so the swap never blinks.
        let from = self.origin.as_ref().and_then(|o| o.url.clone()).filter(|u| badge.is_none() && Some(u.as_str()) != cover);
        let over = from.as_ref().and(cover).map(|u| {
            let loaded = cover_texture(ui.ctx(), u, art.size()).is_some();
            (u.to_owned(), ui.ctx().animate_bool_with_time(egui::Id::NULL.with(("hero-fade", u)), loaded, 0.2))
        });
        super::morph::hero(ui, art, rad(ar), over.clone(), || {
            shadow(ui.painter(), art, ar, 8, 24, 80);
            match &from {
                Some(u) => {
                    self.thumb(ui, Some(u), art, ar);
                    if let Some((u, alpha)) = &over {
                        paint_cover(ui, u, art, rad(ar), egui::Color32::WHITE.gamma_multiply(*alpha));
                    }
                }
                None => self.thumb_l(ui, cover, art, ar, false, badge),
            }
        });
        if let Some(u) = cover.filter(|u| !round && badge.is_none() && cover_aspect(ui.ctx(), u, art.size()).is_some()) {
            let hit = press(ui, "detail-art", art);
            if hit.clicked() {
                self.open_viewer(ui.ctx(), u, title, art, ar);
            }
        }
        let cx = rect.center().x;
        let w = rect.width() - 2. * PAD;
        let mut y = art.max.y + 18.;
        if bones {
            for (bw, bh) in [(w * 0.6, 22.), (w * 0.35, 14.)] {
                ui.painter().rect_filled(Rect::from_center_size(pos2(cx, y + bh / 2. + 4.), vec2(bw, bh)), rad(bh / 2.), t.s2);
                y += bh + 14.;
            }
        }
        let mut job = egui::text::LayoutJob::single_section(title.to_owned(), egui::TextFormat { font_id: font_w(26., Weight::Bold), color: t.tx, ..Default::default() });
        (job.wrap.max_width, job.wrap.max_rows, job.halign) = (w, 2, egui::Align::Center);
        job.wrap.overflow_character = Some('…');
        let g = ui.painter().layout_job(job);
        let gh = g.size().y;
        if !bones {
            ui.painter().galley(pos2(cx, y), g, t.tx);
            y += gh;
        }
        let mut line = y + 14.;
        if let Some((name, aid)) = by {
            let f = font_w(15., Weight::Semi);
            let nw = text_w(ui.painter(), name, f.clone()).min(w);
            let b = Rect::from_center_size(pos2(cx, line), vec2(nw + 8., 28.));
            trunc(ui.painter(), pos2(cx - nw / 2., line), w, name, f, t.tx);
            if let Some(id) = aid {
                if ui.interact(b, ui.scope_id().with("detail-by"), Sense::click()).clicked() {
                    self.open_artist(id);
                }
            }
            line += 22.;
        }
        if !sub.is_empty() {
            let sw = text_w(ui.painter(), sub, font(13.)).min(w);
            trunc(ui.painter(), pos2(cx - sw / 2., line), w, sub, font(13.), t.tm);
        }
    }

    fn detail_body(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, kind: &'static str, id: &str, p: &Detail) {
        let t = self.t;
        let h = self.detail_head(kind, id, p);
        let playable = Self::detail_playable(kind, id, p);
        let by = h.by.as_ref().map(|(a, b)| (a.as_str(), b.as_deref()));
        self.pl_ctx = (kind == "playlists" && p.item.editable).then(|| id.to_string());
        self.detail_head_block(ui, rect, h.round, &p.item.title, p.item.thumbnail.as_deref(), &h.sub, by, if p.item.r#type == "playlist" { &p.item.id } else { "" }, false);
        // Actions: Play, Shuffle, save, more
        let (_, r) = ui.allocate_space(vec2(rect.width(), 48.));
        let play_w = 132.;
        let radio = Some(&p.item).filter(|i| matches!(i.r#type.as_str(), "album" | "artist" | "playlist") && !self.sources.with_cap("radio").is_empty());
        let saved = h.save.as_ref().map(|s| s.2);
        let n = 3 + saved.is_some() as usize;
        let total = play_w + (n - 1) as f32 * 56.;
        let mut x = rect.center().x - total / 2.;
        let play = Rect::from_min_size(pos2(x, r.min.y), vec2(play_w, 48.));
        let hit = ui.interact(play, ui.scope_id().with("detail-play"), Sense::click());
        ui.painter().rect_filled(play, rad(24.), if hit.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax });
        icon(ui, icon!("play"), pos2(play.min.x + 30., play.center().y), 20., t.on_ax);
        ui.painter().text(pos2(play.min.x + 50., play.center().y), Align2::LEFT_CENTER, "Play", font_w(16., Weight::Semi), t.on_ax);
        if hit.clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), &playable, 0, false);
        }
        x += play_w + 8.;
        if self.round_btn(ui, "shuffle", pos2(x + 24., r.center().y), icon!("shuf"), false) {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), &playable, 0, true);
        }
        x += 56.;
        if let Some((k, sid, on)) = &h.save {
            if self.round_btn(ui, "save", pos2(x + 24., r.center().y), if *on { icon!("starf") } else { icon!("star") }, *on) {
                self.data.save(ui.ctx(), k, sid, !on);
            }
            x += 56.;
        }
        if self.round_btn(ui, "more", pos2(x + 24., r.center().y), icon!("more"), false) {
            self.ctx_menu = Some((pos2(x + 24., r.max.y), Target::Item(p.item.clone())));
        }
        // Chips for the rest of what the desktop header offers
        let saveable: Vec<&Track> = p.tracks.iter().filter(|t| crate::downloads::can(t)).collect();
        let mut chips: Vec<&str> = vec![];
        if radio.is_some() {
            chips.push("Start radio");
        }
        if matches!(p.item.r#type.as_str(), "album" | "playlist" | "spotify") && !saveable.is_empty() {
            chips.push(if saveable.iter().all(|t| crate::downloads::has(t)) { "Remove downloads" } else { "Download" });
        }
        if kind == "spotify" {
            chips.push("Export");
        }
        if kind == "artists" {
            chips.push("Discography");
        }
        if !chips.is_empty() {
            ui.add_space(14.);
            let (_, cr) = ui.allocate_space(vec2(rect.width(), super::home::CHIP_H));
            let hit = self.chip_row(ui, "detail-chips", rect, cr.min.y, &chips, usize::MAX);
            if let Some(&c) = chips.get(hit) {
                match c {
                    "Start radio" => {
                        self.touch_page();
                        self.pl.item_radio(ui.ctx(), &p.item.r#type, &p.item.id, p.item.source.as_deref().unwrap_or("yt"));
                    }
                    "Download" | "Remove downloads" => crate::downloads::toggle_all(&p.tracks),
                    "Export" => self.data.export_spotify(ui.ctx(), &p.item.title, &p.tracks),
                    _ => self.open(Route::Discography, Some(("discography", id.to_string()))),
                }
            }
        }
        ui.add_space(18.);
        // Songs
        if !p.tracks.is_empty() {
            let tracks = &p.tracks;
            self.track_block(ui, rect, vp, tracks, "tracks");
        }
        // The page's shelves; an artist's Top songs are rows
        for s in &p.sections {
            self.detail_section(ui, rect, vp, s, kind == "artists");
        }
        if !h.note.is_empty() {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 40.));
            ui.painter().text(pos2(rect.min.x + PAD, r.center().y), Align2::LEFT_CENTER, &h.note, font(13.), t.tf);
        }
    }

    /// `tracks` as swipe rows, only the visible ones drawn; a tap plays the list from there.
    pub(crate) fn track_block(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, tracks: &[Track], key: &str) {
        let (_, body) = ui.allocate_space(vec2(rect.width(), tracks.len() as f32 * ROW));
        let mut play = None;
        for n in visible_rows(ui, vp, body, ROW, tracks.len()) {
            let row = Rect::from_min_size(pos2(rect.min.x + PAD, body.min.y + n as f32 * ROW), vec2(rect.width() - 2. * PAD, ROW));
            let tr = &tracks[n];
            if self.song_row(ui, row, &tr.item(), None, (key, n), n % 2 == 1) {
                play = Some(n);
            }
        }
        if let Some(n) = play {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, n, false);
        }
    }

    fn detail_section(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, s: &Section, top_songs: bool) {
        let songs: Vec<Track> = s.items.iter().filter(|i| i.r#type == "song").map(|i| i.track()).collect();
        if top_songs && s.title == "Top songs" && songs.len() == s.items.len() {
            self.section_head(ui, rect, &s.title, None, false);
            return self.track_block(ui, rect, vp, &songs, "top");
        }
        let items: Vec<&Item> = s.items.iter().collect();
        if !items.is_empty() {
            self.card_shelf(ui, rect, &s.title, s.source.as_deref(), &items);
        }
    }

    /// A home shelf listed in full: a two-column grid of covers.
    pub(crate) fn phone_shelf(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let Some((_, title)) = self.sel.clone() else { return };
        let items: Vec<Item> = match self.shelf.clone().filter(|s| s.0 == title) {
            Some((_, _, items)) => items,
            None => {
                let d = self.data.clone();
                let g = d.home.lock();
                let State::Ready(secs) = &*g else { return };
                let kind = crate::live::CHIPS[self.home_chip].1;
                secs.iter().filter(|s| s.title == title).flat_map(|s| &s.items).filter(|i| kind.is_empty() || i.r#type == kind).cloned().collect()
            }
        };
        let cw = (rect.width() - 2. * PAD - 12.) / 2.;
        let rh = cw + 8. + 20. + 20. + 12.;
        let rows = items.len().div_ceil(2);
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-shelf", &title)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, ("phone-shelf", &title), area, false, false);
        let po = area.show_viewport(&mut App::region(ui, rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.back_row(ui, rect, Some(&title));
            ui.add_space(8.);
            let (_, body) = ui.allocate_space(vec2(rect.width(), rows as f32 * rh));
            for r in visible_rows(ui, vp, body, rh, rows) {
                for c in 0..2 {
                    let Some(it) = items.get(r * 2 + c) else { break };
                    let cell = Rect::from_min_size(pos2(rect.min.x + PAD + c as f32 * (cw + 12.), body.min.y + r as f32 * rh), vec2(cw, rh));
                    let hit = ui.interact(cell, ui.scope_id().with(("shelf-card", r, c)), Sense::click());
                    let art = Rect::from_min_size(cell.min, vec2(cw, cw));
                    let (k, from) = (held(ui, &hit), mark(ui));
                    let ar = if it.r#type == "artist" { cw / 2. } else { 14. };
                    super::morph::card(ui, "grid", &it.id, art, rad(ar), || self.thumb(ui, it.thumbnail.as_deref(), art, ar));
                    let ty = cell.min.y + cw + 8. + 10.;
                    title_trunc(ui, ui.painter(), pos2(cell.min.x, ty), cw, &it.title, font_w(14., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
                    let dx = self.source_mark_if(ui, (badge || it.unavailable).then_some(it.src()), it.unavailable, cell.min.x, ty + 20., t.tm);
                    trunc(ui.painter(), pos2(cell.min.x + dx, ty + 20.), cw - dx, it.sub(), font(13.), t.tm);
                    squish(ui, from, cell.center(), 1. - 0.04 * k);
                    if hit.clicked() {
                        self.morph_from("grid", &it.id, it.thumbnail.as_deref(), None);
                        self.open_item(ui.ctx(), it);
                    }
                    self.card_menu(&hit, cell, it);
                }
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
    }
}
