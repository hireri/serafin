//! Phone UI: the search results page under the dock's search bar. Same backend as the desktop's search page (`Data::search_items`).
//! One chip row picks the kind of result (All shows a top result and a short run of each kind, a chip shows one kind in full and
//! pages on); a second row, only with several providers, narrows by source. Recent searches show while nothing is typed.

use super::home::{cover_at, PAD, TOP};
use super::liquid::{self, PressEffect};
use crate::app::App;
use crate::data::{Item, State, Track};
use crate::gfx::*;
use eframe::egui::{self, pos2, vec2, Id, Rect, ScrollArea, Sense, Ui};

/// Chip label and the kind `search_items` takes.
const TYPES: [(&str, &str); 7] = [("All", ""), ("Songs", "song"), ("Videos", "video"), ("Albums", "album"), ("Artists", "artist"), ("Playlists", "playlist"), ("Podcasts", "podcast")];
const ALL: usize = 0;
const SONGS: usize = 1;
const VIDEOS: usize = 2;

/// Items of a search kind that are in, or why there are none yet (empty message: nothing found).
fn found(app: &App, ctx: &egui::Context, q: &str, kind: &'static str, page: usize) -> Result<Vec<Item>, String> {
    let r = app.data.search_items(ctx, q, kind, page);
    let g = r.lock();
    match &*g {
        State::Ready(v) if v.is_empty() => Err(String::new()),
        State::Ready(v) => Ok(v.to_vec()),
        State::Failed(e) => Err(e.clone()),
        _ => Err("Searching…".into()),
    }
}

impl App {
    /// `rect` is the whole area below the status bar (the top bar's 52 is reserved inside, like every page).
    pub(crate) fn phone_search(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let q = self.submitted.clone();
        let kinds = crate::live::search_kinds();
        // A chip that "Music only" has just taken away falls back to All.
        if !kinds.contains(&self.phone.dock.ty) {
            self.phone.dock.ty = ALL;
        }
        let ty = self.phone.dock.ty;
        let src = self.phone.dock.src;
        let names = self.sources.names_for("search");
        let only = if src == 0 { None } else { names.get(src - 1).cloned() };
        let by_name: std::collections::HashMap<String, String> = self.sources.names().into_iter().collect();
        let keep = |it: &Item| only.as_ref().is_none_or(|n| by_name.get(it.src()) == Some(n));

        let pages_id = Id::unique(("phone-search-pages", &q, ty));
        let pages = ctx.data(|d| d.get_temp::<usize>(pages_id)).unwrap_or(1);
        let mut more = false;
        let none = || -> Result<Vec<Item>, String> { Err(String::new()) };
        let (mut main, mut videos, mut albums, mut artists, mut playlists, mut top) = (none(), none(), none(), none(), none(), None);
        let mut all_lists = [none(), none(), none(), none()];
        if !q.is_empty() {
            if ty == ALL {
                all_lists = ["song", "video", "album", "artist"].map(|k| if k == "video" && !kinds.contains(&VIDEOS) { none() } else { found(self, &ctx, &q, k, 0) });
                playlists = found(self, &ctx, &q, "playlist", 0);
                top = found(self, &ctx, &q, "top", 0).ok().and_then(|v| v.into_iter().next());
            } else {
                // Every page asked for so far, appended; reaching the end asks for the next one.
                let kind = TYPES[ty].1;
                let mut seen = std::collections::HashSet::new();
                let mut list = Vec::new();
                let mut first = Err(String::new());
                for n in 0..pages {
                    match found(self, &ctx, &q, kind, n) {
                        Ok(v) => {
                            more = true;
                            list.extend(v.into_iter().filter(|i| seen.insert((i.src().to_string(), i.id.clone()))));
                        }
                        Err(m) => {
                            more = false;
                            if n == 0 {
                                first = Err(m);
                            }
                        }
                    }
                }
                main = if list.is_empty() { first } else { Ok(list) };
            }
        }
        let [songs, vids, alb, art] = all_lists;
        if ty == ALL {
            (main, videos, albums, artists) = (songs, vids, alb, art);
        }

        let area = ScrollArea::vertical().id_salt(("phone-search", &q, ty)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let (area, pend) = super::scroll::pre(ui, ("phone-search", &q, ty), area, false, false);
        let mut src_sheet = self.phone.dock.src_menu;
        let page = rect;
        // Sideways the search field is at the top, beside the rail: the results line up under it in place of a title.
        let rail = super::layout::rail(super::layout::screen(&ctx));
        let rect = if rail { page.with_max_x(page.min.x + page.width().min(1000.)) } else { super::layout::column(page, super::layout::WIDE) };
        let po = area.show(&mut super::layout::page_region(ui, page), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let w = rect.width();
            let (_, h) = ui.allocate_space(vec2(w, if rail { 72. } else { TOP + 12. }));
            if !rail {
                trunc(ui.painter(), pos2(rect.min.x + PAD, h.min.y + TOP / 2.), w - 2. * PAD, "Search", font_w(30., Weight::Bold), t.tx);
            }
            // Nothing to filter before there are results.
            if !q.is_empty() && self.opts.search_chips {
                let labels: Vec<&str> = kinds.iter().map(|&i| TYPES[i].0).collect();
                let (_, cr) = ui.allocate_space(vec2(w, 38.));
                // With several sources the last slot is one "Everywhere" button that opens a list.
                let bw = if names.len() > 1 { text_w(ui.painter(), if src == 0 { "Everywhere" } else { &names[src - 1] }, font(14.)).max(60.) + 54. } else { 0. };
                let chips = Rect::from_min_max(rect.min, pos2(rect.max.x - bw, rect.max.y));
                let picked = kinds[self.chip_row(ui, "search-type", chips, cr.min.y, &labels, kinds.iter().position(|&i| i == ty).unwrap_or(0))];
                if picked != ty {
                    self.phone.dock.ty = picked;
                }
                if bw > 0. {
                    let b = Rect::from_min_size(pos2(rect.max.x - bw, cr.min.y), vec2(bw - PAD + 8., 38.));
                    let hit = ui.interact(b, ui.scope_id().with("search-src-btn"), Sense::click());
                    if hit.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let pe = PressEffect::update(ui, &hit, 1.0);
                    let body = pe.rect;
                    let radius = body.width().min(body.height()) * 0.5;
                    let fill = t.s2.lerp_to_gamma(t.s3, pe.hover.max(pe.amount.clamp(0., 1.)));
                    ui.painter().rect_filled(body, rad(radius), fill);
                    let s = pe.scale;
                    ui.painter().text(pos2(body.min.x + 14. * s, body.center().y), egui::Align2::LEFT_CENTER, if src == 0 { "Everywhere" } else { &names[src - 1] }, font(14. * s), t.tx);
                    let c = pos2(body.max.x - 18. * s, body.center().y);
                    ui.painter().add(egui::Shape::line(vec![c + vec2(-4.5 * s, -2. * s), c + vec2(0., 2.5 * s), c + vec2(4.5 * s, -2. * s)], egui::Stroke::new(1.8, t.tm)));
                    if hit.clicked() {
                        src_sheet = true;
                    }
                }
            }
            if q.is_empty() {
                self.phone_idle(ui, rect);
                ui.add_space(super::home::bottom(ui.ctx()));
                return;
            }
            ui.add_space(8.);
            if super::party_ui::is_code(&q) {
                let r = super::layout::strip(ui, rect, 66.);
                self.phone_code_row(ui, r);
            }
            let note = |ui: &mut Ui, text: &str| {
                let (_, r) = ui.allocate_space(vec2(w, 56.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), w - 2. * PAD, text, font(14.), t.tm);
            };
            let keep_all = |r: Result<Vec<Item>, String>| r.map(|v| v.into_iter().filter(|i| keep(i)).collect::<Vec<_>>()).and_then(|v| if v.is_empty() { Err(String::new()) } else { Ok(v) });

            if ty != ALL {
                let list = keep_all(main);
                match &list {
                    Ok(v) if ty == SONGS => self.search_songs(ui, rect, v, usize::MAX),
                    Ok(v) if ty == VIDEOS => self.search_videos(ui, rect, v, usize::MAX),
                    Ok(v) => {
                        let items: Vec<&Item> = v.iter().collect();
                        self.search_grid(ui, rect, &items);
                    }
                    Err(m) => note(ui, if m.is_empty() { "Nothing found" } else { m }),
                }
                // Laid out below everything: once it is nearly in view, ask for the next page.
                let (_, end) = ui.allocate_space(vec2(w, 1.));
                if more && list.is_ok() && ui.clip_rect().expand(300.).intersects(end) {
                    ctx.data_mut(|d| d.insert_temp(pages_id, pages + 1));
                    ctx.request_repaint();
                }
                ui.add_space(super::home::bottom(ui.ctx()));
                return;
            }

            let (songs, videos, albums, artists, playlists) = (keep_all(main), keep_all(videos), keep_all(albums), keep_all(artists), keep_all(playlists));
            let first = |r: &Result<Vec<Item>, String>| r.as_ref().ok().and_then(|v| v.first().cloned());
            // The source's own top result, else the first album, else the first artist.
            if let Some(it) = top.filter(|i| keep(i)).or_else(|| first(&albums)).or_else(|| first(&artists)) {
                self.section_head(ui, rect, "Top result", None, false);
                self.search_top(ui, rect, &it);
            }
            if let Ok(v) = &songs {
                if self.section_head(ui, rect, "Songs", None, v.len() > 5) {
                    self.phone.dock.ty = SONGS;
                }
                self.search_songs(ui, rect, v, 5);
            }
            if let Ok(v) = &videos {
                if self.section_head(ui, rect, "Videos", None, v.len() > 3) {
                    self.phone.dock.ty = VIDEOS;
                }
                self.search_videos(ui, rect, v, 3);
            }
            for (title, v) in [("Albums", &albums), ("Artists", &artists), ("Playlists", &playlists)] {
                if let Ok(v) = v {
                    let items: Vec<&Item> = v.iter().collect();
                    self.card_shelf(ui, rect, title, None, &items);
                }
            }
            if [&songs, &videos, &albums, &artists, &playlists].iter().all(|r| r.is_err()) {
                let wait = [&songs, &videos, &albums, &artists, &playlists].iter().find_map(|r| r.as_ref().err().filter(|m| !m.is_empty()));
                note(ui, wait.map_or("Nothing found", |m| m.as_str()));
            }
            ui.add_space(super::home::bottom(ui.ctx()));
        });
        super::scroll::post(ui.ctx(), pend, &po);
        if names.len() > 1 {
            let items: Vec<super::sheet::Item> = std::iter::once("Everywhere").chain(names.iter().map(String::as_str)).map(super::sheet::Item::new).collect();
            if let Some(i) = super::sheet::list_sheet(ui.ctx(), &t, "search-src", &mut src_sheet, "Search in", &items, Some(src)) {
                self.phone.dock.src = i;
            }
        }
        self.phone.dock.src_menu = src_sheet;
    }

    /// Up to `n` song rows; a tap plays from that song through the rest.
    fn search_songs(&mut self, ui: &mut Ui, rect: Rect, v: &[Item], n: usize) {
        let ctx = ui.ctx().clone();
        let shown: Vec<&Item> = v.iter().take(n).collect();
        for (i, it) in shown.iter().enumerate() {
            let (rh, _) = self.row_metrics();
            let (_, r) = ui.allocate_space(vec2(rect.width(), rh));
            let row = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
            if ui.is_rect_visible(row) && self.song_row(ui, row, it, None, ("search", i)) {
                self.phone_commit_search();
                self.play_item(&ctx, it, &shown);
            }
        }
    }

    /// Up to `n` video rows, played as tracks.
    fn search_videos(&mut self, ui: &mut Ui, rect: Rect, v: &[Item], n: usize) {
        let ctx = ui.ctx().clone();
        let tracks: Vec<Track> = v.iter().map(Item::track).collect();
        for (i, it) in v.iter().take(n).enumerate() {
            let (rh, _) = self.row_metrics();
            let (_, r) = ui.allocate_space(vec2(rect.width(), rh));
            let row = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
            if ui.is_rect_visible(row) && self.song_row(ui, row, it, None, ("search-video", i)) {
                self.phone_commit_search();
                let here = Some(crate::data::Origin::new("search", "", "search"));
                self.pl.play_tracks(&ctx, &tracks, i, false, here);
            }
        }
    }

    /// The best match as one card: cover, what it is, and a play button. Tapping the card opens it.
    fn search_top(&mut self, ui: &mut Ui, rect: Rect, it: &Item) {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), 88. + 8.));
        let card = Rect::from_min_size(pos2(rect.min.x + PAD, r.min.y), vec2(rect.width() - 2. * PAD, 88.));
        let hit = ui.interact(card, ui.scope_id().with("search-top"), Sense::click());
        let (k, from) = (held(ui, &hit), mark(ui));
        ui.painter().rect_filled(card, rad(20.), t.s2.lerp_to_gamma(t.s3, k));
        let art = Rect::from_min_size(pos2(card.min.x + 12., card.center().y - 32.), crate::live::art_size(it, 64.));
        let corners = rad(if it.r#type == "artist" { 32. } else { 12. });
        if !self.card_lift(ui, &hit, card, it, art, corners, 0.02 * k, |_| {}) {
            cover_at(ui, it.thumbnail.as_deref(), art, corners);
        }
        let play = egui::Rect::from_center_size(pos2(card.max.x - 12. - 22., card.center().y), vec2(44., 44.));
        let x = art.max.x + 14.;
        let w = play.min.x - 10. - x;
        let kind = match it.r#type.as_str() {
            "song" => "Song",
            "video" => "Video",
            "album" => "Album",
            "artist" => "Artist",
            "playlist" => "Playlist",
            "podcast" => "Podcast",
            _ => "",
        };
        let sub = [kind, it.sub()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        trunc(ui.painter(), pos2(x, card.center().y - 11.), w, &it.title, font_w(17., Weight::Bold), t.tx);
        trunc(ui.painter(), pos2(x, card.center().y + 11.), w, &sub, font(13.), t.tm);
        squish(ui, from, card.center(), 1. - 0.02 * k);
        let (pb, pgel) = liquid::plain_press_button(ui, &t, "search-top-play", play, 22., t.tx, false);
        icon_scaled(ui, icon!("play"), pgel.rect.center(), 20., pgel.scale, t.s0);
        if pb.clicked() {
            self.phone_commit_search();
            self.play_item(ui.ctx(), it, &[]);
        } else if hit.clicked() {
            self.open_item(ui.ctx(), it);
        }
    }

    /// Albums, artists, playlists or podcasts in full: two covers across.
    fn search_grid(&mut self, ui: &mut Ui, rect: Rect, items: &[&Item]) {
        let t = self.t;
        let w = (rect.width() - 2. * PAD - 12.) / 2.;
        let rh = w + 8. + 40. + 12.;
        let (_, r) = ui.allocate_space(vec2(rect.width(), items.len().div_ceil(2) as f32 * rh));
        for (n, it) in items.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.min.x + PAD + (n % 2) as f32 * (w + 12.), r.min.y + (n / 2) as f32 * rh), vec2(w, rh - 12.));
            if !ui.is_rect_visible(cell) {
                continue;
            }
            let hit = ui.interact(cell, ui.scope_id().with(("search-grid", n)), Sense::click());
            let (k, from) = (held(ui, &hit), mark(ui));
            let art = Rect::from_min_size(cell.min, vec2(w, w));
            let corners = rad(if it.r#type == "artist" { w / 2. } else { 14. });
            if !self.card_lift(ui, &hit, cell, it, art, corners, 0.04 * k, |_| {}) {
                cover_at(ui, it.thumbnail.as_deref(), art, corners);
            }
            trunc(ui.painter(), pos2(cell.min.x, art.max.y + 18.), w, &it.title, font_w(14., Weight::Semi), t.tx);
            trunc(ui.painter(), pos2(cell.min.x, art.max.y + 38.), w, it.sub(), font(13.), t.tm);
            squish(ui, from, cell.center(), 1. - 0.04 * k);
            if hit.clicked() {
                self.open_item(ui.ctx(), it);
            }
        }
    }

    /// What shows while the box is empty: recents, Browse tiles and shelves, in the desktop idle page's order. Each part can be
    /// switched off in Settings.
    fn phone_idle(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let (w, o) = (rect.width(), self.opts.clone());
        ui.add_space(8.);
        if o.search_recents {
            if self.recents.is_empty() {
                let (_, r) = ui.allocate_space(vec2(w, 56.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), w - 2. * PAD, "Songs, albums, artists, party codes", font(14.), t.tm);
            } else {
                let (_, r) = ui.allocate_space(vec2(w, 32.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), w - 2. * PAD, "RECENT", font_w(11., Weight::Semi), t.tm);
                let clear = Rect::from_center_size(pos2(rect.max.x - PAD - 28., r.center().y), vec2(72., 44.));
                let (hit, pe) = liquid::plain_press_button(ui, &t, "recent-clear", clear, 22., egui::Color32::TRANSPARENT, false);
                let col = t.tm.lerp_to_gamma(t.tx, pe.amount.clamp(0., 1.));
                ui.painter().text(pos2(rect.max.x - PAD, r.center().y) + (pe.rect.center() - clear.center()), egui::Align2::RIGHT_CENTER, "Clear", font(13. * pe.scale), col);
                if hit.clicked() {
                    self.recents.clear();
                }
            }
            let mut gone = None;
            for (n, s) in self.recents.clone().iter().take(crate::palette::RECENTS).enumerate() {
                let (_, r) = ui.allocate_space(vec2(w, 52.));
                let row = Rect::from_min_max(pos2(rect.min.x + 8., r.min.y), pos2(rect.max.x - 8., r.max.y));
                let x = Rect::from_center_size(pos2(row.max.x - 24., row.center().y), vec2(44., 44.));
                let hit = ui.interact(row, ui.scope_id().with(("recent", n)), Sense::click());
                let (rm, pe) = liquid::plain_press_button(ui, &t, ("recent-x", n), x, 22., egui::Color32::TRANSPARENT, false);
                if hit.is_pointer_button_down_on() && !rm.is_pointer_button_down_on() {
                    ui.painter().rect_filled(row, 16., egui::Color32::from_white_alpha(18));
                }
                icon(ui, icon!("hist"), pos2(row.min.x + 26., row.center().y), 20., t.tm);
                trunc(ui.painter(), pos2(row.min.x + 52., row.center().y), row.width() - 52. - 48., s, font_w(16., Weight::Medium), t.tx);
                icon_scaled(ui, icon!("x"), pe.rect.center(), 18., pe.scale, t.tm.lerp_to_gamma(t.tx, pe.amount.clamp(0., 1.)));
                if rm.clicked() {
                    gone = Some(n);
                } else if hit.clicked() {
                    self.phone.dock.q = s.clone();
                    self.phone.dock.q_at = f64::NEG_INFINITY;
                }
            }
            if let Some(n) = gone {
                self.recents.remove(n);
            }
        }
        if o.search_browse {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 32.));
            trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "BROWSE", font_w(11., Weight::Semi), t.tm);
            if let Some(m) = self.browse_tiles(ui, rect.min.x + PAD, rect.width() - 2. * PAD, 150.) {
                self.phone.dock.q = format!("{m} music");
                self.phone.dock.q_at = f64::NEG_INFINITY;
            }
            ui.add_space(8.);
        }
        if o.search_top_played {
            if self.phone.dock.top.is_none() {
                self.data.ensure_history(ui.ctx());
                if let crate::data::State::Ready(l) = &*self.data.history.lock() {
                    self.phone.dock.top = Some(crate::palette::top_played(l));
                }
            }
            if let Some(top) = self.phone.dock.top.clone().filter(|v| !v.is_empty()) {
                let items: Vec<&Item> = top.iter().collect();
                self.card_shelf(ui, rect, "Most played", None, &items);
            }
        }
        if o.search_browse {
            self.data.ensure_explore(ui.ctx());
            // The charts run to a hundred a shelf; a screenful of each, as on the desktop's idle page.
            let shelves: Vec<(String, Vec<Item>)> = match &*self.data.explore.lock() {
                State::Ready(v) => v.iter().take(4).map(|s| (s.title.clone(), s.items.iter().take(20).cloned().collect::<Vec<_>>())).filter(|s| !s.1.is_empty()).collect(),
                _ => Vec::new(),
            };
            for (title, items) in &shelves {
                let refs: Vec<&Item> = items.iter().collect();
                self.card_shelf(ui, rect, title, None, &refs);
            }
        }
    }
}
