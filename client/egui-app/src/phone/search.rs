//! Phone UI: the search results page under the dock's search bar. Same backend as the desktop's search page (`Data::search_items`),
//! laid out as song rows (swipe to queue), shelves for albums and artists, and the recent searches while nothing is typed.

use super::home::{BOTTOM, PAD, TOP};
use crate::app::App;
use crate::data::{Item, State};
use crate::gfx::{font, font_w, icon, trunc, Weight};
use eframe::egui::{self, pos2, vec2, Rect, ScrollArea, Sense, Ui};

/// Items of a search kind that are in, or why there are none yet.
fn found(app: &App, ctx: &egui::Context, q: &str, kind: &'static str) -> Result<Vec<Item>, String> {
    let r = app.data.search_items(ctx, q, kind, 0);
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
        let src = self.phone.dock.src;
        let only = if src == 0 { None } else { self.sources.names_for("search").get(src - 1).cloned() };
        let names: std::collections::HashMap<String, String> = self.sources.names().into_iter().collect();
        let keep = |it: &Item| only.as_ref().is_none_or(|n| names.get(it.src()) == Some(n));
        let (songs, albums, artists) = if q.is_empty() { (Err(String::new()), Err(String::new()), Err(String::new())) } else { (found(self, &ctx, &q, "song"), found(self, &ctx, &q, "album"), found(self, &ctx, &q, "artist")) };
        let area = ScrollArea::vertical().id_salt(("phone-search", &q)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let (area, pend) = super::scroll::pre(ui, ("phone-search", &q), area, false, false);
        let po = area.show(&mut App::region(ui, rect), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let w = rect.width();
            let (_, h) = ui.allocate_space(vec2(w, TOP + 6. + 38. + 12.));
            trunc(ui.painter(), pos2(rect.min.x + PAD, h.min.y + TOP + 6. + 19.), w - 2. * PAD, "Search", font_w(30., Weight::Bold), t.tx);
            if q.is_empty() {
                self.phone_recents(ui, rect);
                ui.add_space(BOTTOM);
                return;
            }
            // The join-a-party row sits right under the heading.
            if super::party_ui::is_code(&q) {
                let (_, r) = ui.allocate_space(vec2(w, 66.));
                self.phone_code_row(ui, r);
            }
            let songs: Result<Vec<Item>, String> = songs.map(|v| v.into_iter().filter(|i| keep(i)).collect());
            match &songs {
                Ok(v) if !v.is_empty() => {
                    let refs: Vec<&Item> = v.iter().collect();
                    for (n, it) in refs.iter().enumerate() {
                        let (_, r) = ui.allocate_space(vec2(w, 60.));
                        let row = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
                        if ui.is_rect_visible(row) && self.song_row(ui, row, it, None, ("search", n), n % 2 == 1) {
                            self.phone_commit_search();
                            self.play_item(&ctx, it, &refs);
                        }
                    }
                }
                Ok(_) | Err(_) => {}
            }
            let note = |ui: &mut Ui, text: &str| {
                let (_, r) = ui.allocate_space(vec2(w, 56.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), w - 2. * PAD, text, font(14.), t.tm);
            };
            if let (Err(m), Err(_)) = (&songs, &albums) {
                note(ui, if m.is_empty() { "Nothing found" } else { m });
            }
            for (title, v) in [("Albums", albums), ("Artists", artists)] {
                if let Ok(v) = v {
                    let items: Vec<&Item> = v.iter().filter(|i| keep(i)).collect();
                    if !items.is_empty() {
                        self.card_shelf(ui, rect, title, None, &items);
                    }
                }
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
    }

    /// Past searches: tap one to run it again.
    fn phone_recents(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let recents = self.recents.clone();
        if recents.is_empty() {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 56.));
            trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "Songs, albums, artists, party codes", font(14.), t.tm);
        } else {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 32.));
            trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "RECENT", font_w(11., Weight::Semi), t.tm);
        }
        for (n, s) in recents.iter().enumerate() {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 52.));
            let row = Rect::from_min_max(pos2(rect.min.x + 8., r.min.y), pos2(rect.max.x - 8., r.max.y));
            let hit = ui.interact(row, ui.scope_id().with(("recent", n)), Sense::click());
            if hit.is_pointer_button_down_on() {
                ui.painter().rect_filled(row, 16., egui::Color32::from_white_alpha(18));
            }
            icon(ui, icon!("hist"), pos2(row.min.x + 8. + 12., row.center().y), 20., t.tm);
            trunc(ui.painter(), pos2(row.min.x + 52., row.center().y), row.width() - 60., s, font_w(16., Weight::Medium), t.tx);
            if hit.clicked() {
                self.phone.dock.q = s.clone();
                self.phone.dock.q_at = f64::NEG_INFINITY;
            }
        }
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
}
