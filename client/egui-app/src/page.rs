//! Centre panel: album page (header wash, actions, virtualized track list).

use crate::app::{App, Route};
use crate::data::{Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Painter, Rect, ScrollArea};
use std::sync::Arc;
use std::time::Duration;

pub const ROW_H: f32 = 44.;
const COVER_ROW_H: f32 = 60.;
const COVER_ROW_COMPACT: f32 = 48.;
/// Cover rows are 14px taller than their cover.
const COVER_PAD: f32 = 14.;
const PRELOAD_ROWS: usize = 8;
/// Hero height at the top of the page and height of the floating sticky bar once scrolled past it.
pub const HERO_H: f32 = 248.;
pub const HERO_MIN: f32 = 60.;
pub const HEAD: f32 = 32.;
/// Offline listening: the storage strip between the header and the table.
const STRIP_H: f32 = 104.;
/// The source chips under it, when there is more than one source.
const CHIPS_H: f32 = 44.;
/// Width of a playlist's search field once opened from its header icon.
const FIND_W: f32 = 220.;

/// How a table's rows look: width of the cover beside each row (0 for a number column) and whether a click opens the song's album instead of playing it.
#[derive(Clone, Copy)]
pub struct Look {
    pub cover_w: f32,
    pub open: bool,
    /// Adds an ALBUM column (playlists, whose songs come from many albums).
    pub album: bool,
}

impl Look {
    fn num(self) -> f32 {
        if self.cover_w > 0. { 30. + self.cover_w } else { 36. }
    }
}

/// A playlist's header search, kept per page like the sort.
#[derive(Clone, Default)]
struct Find {
    query: String,
    open: bool,
    /// Take the keyboard when the field is next drawn.
    grab: bool,
    /// The query the list was last laid out for.
    seen: String,
}

/// What the pointer did in a batch of rows, applied once drawing is done.
#[derive(Default)]
pub struct Acts {
    clicked: Option<usize>,
    play: Option<usize>,
    menu: Option<(egui::Pos2, usize)>,
    artist: Option<String>,
    playing: bool,
    like: Option<usize>,
    /// Rows of the page's own song table, the only ones that can be picked.
    table: bool,
}

impl Acts {
    /// Folds in the actions of a later batch of rows (a disc's worth), keeping the first of each.
    fn merge(&mut self, o: Acts) {
        self.clicked = self.clicked.or(o.clicked);
        self.play = self.play.or(o.play);
        self.menu = self.menu.take().or(o.menu);
        self.artist = self.artist.take().or(o.artist);
        self.like = self.like.or(o.like);
        self.playing |= o.playing;
        self.table |= o.table;
    }
}

/// Centre of the number slot from the column's left edge; the number, play icon and equaliser all sit on it.
const NUM_X: f32 = 9.;
/// Height of the "Disc N" divider above the first song of each disc.
const DISC_H: f32 = 34.;

/// Indices where a new disc starts, when the list spans more than one; none otherwise.
fn disc_breaks(tracks: &[Track]) -> Vec<usize> {
    let multi = tracks.iter().filter_map(|t| t.disc).any(|d| tracks.iter().any(|t| t.disc.is_some_and(|e| e != d)));
    if !multi {
        return vec![];
    }
    (0..tracks.len()).filter(|&i| tracks[i].disc.is_some() && (i == 0 || tracks[i - 1].disc != tracks[i].disc)).collect()
}

/// Width reserved right of the time column for the fav and "more" buttons.
const ACT_W: f32 = 64.;

/// Column x-ranges inside a row of width `w`: # (`num` wide) | title (1.6) | artist (1) | album (1, `album` only; else zero wide) | time | buttons.
fn columns(left: f32, w: f32, num: f32, album: bool) -> [(f32, f32); 6] {
    let gaps = if album { 40. } else { 32. };
    let flex = (w - 24. - num - 52. - ACT_W - gaps).max(0.);
    let units = if album { 3.6 } else { 2.6 };
    let (tw, aw) = (flex * 1.6 / units, flex / units);
    let alw = if album { aw } else { 0. };
    let n = left + 12.;
    let title = n + num + 8.;
    let artist = title + tw + 8.;
    let alb = artist + aw + 8.;
    let dur = alb + if album { alw + 8. } else { 0. };
    [(n, num), (title, tw), (artist, aw), (alb, alw), (dur, 52.), (dur + 52. + 8., ACT_W)]
}

/// Three bars with their left edge at `x`, bottoms at `cy + 6`; bouncing while `playing`, otherwise static.
fn equaliser(p: &Painter, x: f32, cy: f32, time: f32, playing: bool, col: Color32) {
    for b in 0..3 {
        let h = if playing { 3. + 9. * (0.5 + 0.5 * (time * 6. + b as f32 * 2.1).sin()) } else { [5., 9., 6.][b] };
        let bx = x + b as f32 * 4.;
        p.rect_filled(Rect::from_min_max(pos2(bx, cy + 6. - h), pos2(bx + 2., cy + 6.)), rad(1.), col);
    }
}

/// Buffering indicator: a steady dot with two sonar ripples that swell and fade, half a cycle apart.
pub fn spinner(p: &Painter, center: egui::Pos2, r: f32, time: f32, col: Color32) {
    p.ctx().request_repaint_after(Duration::from_millis(33));
    let ease = |t: f32| 1. - (1. - t).powi(3);
    for k in 0..2 {
        let t = (time / 1.4 + k as f32 * 0.5).fract();
        p.circle_stroke(center, r * (0.3 + 0.7 * ease(t)), egui::Stroke::new(1.6, col.gamma_multiply((1. - t).powf(1.5))));
    }
    p.circle_filled(center, r * 0.2, col.gamma_multiply(0.8 + 0.2 * (time * 4.5).sin()));
}

/// Indices into `tracks` of the rows to show: those matching every word of `query` (in the title, artists or album),
/// ordered by `sort` = (column: 1 title, 2 artist, 3 album, 4 time; ascending), case-insensitively; blanks first when ascending.
fn view(tracks: &[Track], query: &str, sort: Option<(usize, bool)>) -> Vec<usize> {
    let query = query.to_lowercase();
    let mut v: Vec<usize> = (0..tracks.len()).collect();
    if !query.trim().is_empty() {
        v.retain(|&i| {
            let t = &tracks[i];
            let text = format!("{}\n{}\n{}", t.title, t.artists.join(", "), t.album.as_deref().unwrap_or("")).to_lowercase();
            query.split_whitespace().all(|w| text.contains(w))
        });
    }
    if let Some((col, asc)) = sort {
        match col {
            1 => v.sort_by_cached_key(|&i| tracks[i].title.to_lowercase()),
            2 => v.sort_by_cached_key(|&i| tracks[i].artists.join(", ").to_lowercase()),
            3 => v.sort_by_cached_key(|&i| tracks[i].album.as_deref().unwrap_or("").to_lowercase()),
            _ => v.sort_by_key(|&i| tracks[i].duration_sec),
        }
        if !asc {
            v.reverse();
        }
    }
    v
}

impl App {
    /// Shared card shell for every route: shadow, rounded panel, routed content, bottom fade and corner fix (scrolled content is only clipped to a rect).
    pub fn page(&mut self, ui: &mut egui::Ui, card: Rect) {
        self.pl_ctx = None; // set again below by a playlist page the user can edit
        if crate::phone::is_phone() && self.phone_page(ui, card) {
            return;
        }
        let t = self.t;
        let mut owned = App::region(ui, card.expand(40.));
        let ui = &mut owned;
        let p = ui.painter().clone();

        // Card: shadow outside, panel fill and rounded clip inside.
        shadow(&p, card, 18., 10, 32, 61);
        p.rect_filled(card, rad(18.), t.s1);
        let mut ui = App::region(ui, card);
        let ui = &mut ui;
        let p = ui.painter().clone();

        match self.route {
            Route::Album | Route::Artist if self.sel.is_some() => {
                let (kind, id) = self.sel.clone().unwrap();
                self.live_detail(ui, card, kind, &id);
            }
            Route::Discography if self.sel.is_some() => {
                let id = self.sel.clone().unwrap().1;
                self.discography_page(ui, card, &id);
            }
            Route::LibraryTracks if self.sel.is_some() => {
                let id = self.sel.clone().unwrap().1;
                self.library_tracks_page(ui, card, &id);
            }
            Route::History => self.stats_page(ui, card),
            Route::Downloads => self.offline_page(ui, card),
            Route::Local => self.local_page(ui, card),
            r => self.plain(ui, card, r),
        }
        round_corners_shadowed(&p, card, 18., t.s0, 10, 32, 61);
    }

    /// Plain header (title + subtitle) over a track table, a card grid, or a placeholder.
    fn plain(&mut self, ui: &mut egui::Ui, card: Rect, r: Route) {
        if r == Route::Search {
            return self.search_page(ui, card);
        }
        let t = self.t;
        let p = ui.painter().clone();
        let shelf = self.sel.as_ref().map(|s| s.1.clone()).unwrap_or_default();
        let (title, sub) = match r {
            Route::Home => ("Home", ""),
            Route::Shelf => (shelf.as_str(), self.shelf.as_ref().filter(|s| s.0 == shelf).map_or("", |s| s.1.as_str())),
            Route::Local => ("Local Music", ""),
            Route::Album => ("Album", ""),
            Route::Artist => ("Artist", ""),
            Route::Settings => ("Settings", ""),
            _ => ("Spotify import", "Your Spotify playlists"),
        };
        // Home draws its own header inside its scroll area so it scrolls with the feed.
        let home = r == Route::Home;
        if !home {
            trunc(&p, pos2(card.min.x + 22., card.min.y + 38.), card.width() - 44., title, font_w(26., Weight::Bold), t.tx);
            trunc(&p, pos2(card.min.x + 22., card.min.y + 66.), card.width() - 44., sub, font(13.), t.tm);
        }
        let top = if home { card.min.y } else { card.min.y + 90. };
        match r {
            Route::Import => self.import_page(ui, card, top),
            Route::Local => {}
            Route::Album => self.note(ui, card, top, "Pick an album from Home, Search or your library."),
            Route::Artist => self.note(ui, card, top, "Pick an artist from Home, Search or your library."),
            Route::Home => self.home_page(ui, card, top),
            Route::Shelf => self.shelf_page(ui, card, top),
            Route::Settings => self.settings_page(ui, card, top),
            _ => {}
        }
    }

    fn bone(&self, ui: &egui::Ui, x: f32, y: f32, w: f32, h: f32) {
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, h)), rad(h / 2.), self.t.s2);
    }

    /// Track-row placeholders from `y` to the bottom of the card, laid out on the real table columns.
    fn row_bones(&self, ui: &egui::Ui, card: Rect, y: f32) {
        let rh = if self.opts.compact { 34. } else { ROW_H };
        let cols = columns(card.min.x + 6., card.width() - 12., 36., false);
        let (mut y, mut i) = (y, 0);
        while y + rh <= card.max.y {
            let k = [0.8, 0.55, 0.9, 0.65, 0.45][i % 5];
            let cy = y + rh / 2.;
            self.bone(ui, cols[0].0 + NUM_X - 5., cy - 3., 10., 6.);
            self.bone(ui, cols[1].0, cy - 5., cols[1].1 * k, 10.);
            self.bone(ui, cols[2].0, cy - 5., cols[2].1 * k * 0.7, 10.);
            self.bone(ui, cols[4].0 + cols[4].1 - 28., cy - 5., 28., 10.);
            y += rh;
            i += 1;
        }
    }

    /// An album, playlist or artist page while it loads: the real hero from what the opened card already told us, then placeholder rows.
    pub fn detail_skeleton(&mut self, ui: &mut egui::Ui, card: Rect, kind: &str, title: &str, cover: Option<&str>, sub: &str) {
        let (head, round) = match kind { "artists" => ("Artist", true), "playlists" | "spotify" => ("Playlist", false), _ => ("Album", false) };
        self.hero(ui, card, round, head, title, None, sub, cover, &[], None, 0.);
        if kind == "artists" {
            return self.cards_skeleton(ui, card, card.min.y + HERO_H, 1);
        }
        let look = Look { cover_w: 0., open: false, album: false };
        self.table_head(ui, card.min.y + HERO_H + 14., card.min.x + 6., card.max.x - 6., look, None);
        self.row_bones(ui, card, card.min.y + HERO_H + HEAD);
    }

    /// `rows` rows of cover-and-two-lines cards on the full-shelf grid; 0 for as many as fit.
    fn cards_skeleton(&self, ui: &egui::Ui, card: Rect, top: f32, rows: usize) {
        let (l, w) = (card.min.x + 14., card.width() - 28.);
        let (cols, cw) = crate::live::grid(w, 160., self.gap());
        let (mut y, mut n) = (top + 8., 0);
        while y + cw < card.max.y && (rows == 0 || n < rows) {
            for c in 0..cols {
                let x = l + c as f32 * (cw + self.gap());
                ui.painter().rect_filled(Rect::from_min_size(pos2(x, y), vec2(cw, cw)), rad(10.), self.t.s2);
                self.bone(ui, x, y + cw + 10., cw * 0.7, 12.);
                self.bone(ui, x, y + cw + 28., cw * 0.45, 10.);
            }
            y += cw + 48.;
            n += 1;
        }
    }

    pub fn wall_skeleton(&self, ui: &egui::Ui, card: Rect, top: f32) {
        self.cards_skeleton(ui, card, top, 0);
    }

    /// Quick-pick tiles (on the "All" chip) and a shelf of cards under the home header, which ends at `y`.
    pub fn home_skeleton(&self, ui: &egui::Ui, card: Rect, y: f32) {
        let (l, w) = (card.min.x + 14., card.width() - 28.);
        let mut y = y;
        if crate::live::CHIPS[self.home_chip].1.is_empty() {
            let cols = (((w + self.gap()) / 240.) as usize).clamp(2, 4);
            let cw = (w - 16. - self.gap() * (cols - 1) as f32) / cols as f32;
            for n in 0..cols * 2 {
                let cell = Rect::from_min_size(pos2(l + 8. + (n % cols) as f32 * (cw + self.gap()), y + (n / cols) as f32 * (56. + self.gap())), vec2(cw, 56.));
                ui.painter().rect_filled(cell, rad(8.), self.t.s2);
            }
            y += 56. * 2. + self.gap() + 16.;
        }
        self.bone(ui, l + 8., y + 16., 160., 16.);
        self.cards_skeleton(ui, card, y + 28., 0);
    }

    /// The totals tiles, then placeholder rows.
    pub fn stats_skeleton(&self, ui: &egui::Ui, card: Rect, top: f32) {
        self.bone(ui, card.min.x + 22., top + 50., 280., 36.);
        self.row_bones(ui, card, top + 110.);
    }

    /// Scroll-away full hero with seamless wash/banner, plus a floating frosted sticky bar once scrolled past it.
    /// `save` is (kind, id, saved) when the page can be added to the library. `off` is how far the page below has scrolled.
    pub fn hero(&mut self, ui: &mut egui::Ui, card: Rect, round: bool, _kicker: &str, title: &str, by: Option<(&str, Option<&str>)>, sub: &str, cover_url: Option<&str>, tracks: &[Track], save: Option<(&'static str, &str, bool)>, off: f32) {
        let t = self.t;
        // Album and artist pages can be right-clicked and opened from the menu; `sel` is only set on those.
        let page_item = match (&self.sel, self.route) {
            (Some((kind, id)), Route::Album | Route::Artist) if *kind != "song" => {
                // The page's own data says which source it is and whether the user can edit it, which the menu's entries depend on.
                let loaded = self.data.detail(ui.ctx(), kind, id).ready().map(|d| d.item.clone());
                let lib = (*kind == "playlists").then(|| self.data.library_item(id)).flatten();
                Some(Item {
                    r#type: match *kind { "albums" => "album", "playlists" => "playlist", "artists" => "artist", _ => "spotify" }.into(),
                    id: id.clone(),
                    title: title.into(),
                    thumbnail: cover_url.map(String::from),
                    source: loaded.as_ref().and_then(|i| i.source.clone()),
                    banner: loaded.as_ref().and_then(|i| i.banner.clone()),
                    author: loaded.as_ref().and_then(|i| i.author.clone()),
                    author_avatar: loaded.as_ref().and_then(|i| i.author_avatar.clone()),
                    editable: loaded.as_ref().is_some_and(|i| i.editable) || lib.as_ref().is_some_and(|i| i.editable),
                    mine: loaded.as_ref().is_some_and(|i| i.mine) || lib.as_ref().is_some_and(|i| i.mine),
                    savable: loaded.as_ref().is_some_and(|i| i.savable) || lib.as_ref().is_some_and(|i| i.savable),
                    saved: loaded.as_ref().and_then(|i| i.saved).or_else(|| lib.as_ref().and_then(|i| i.saved)),
                    ..Default::default()
                })
            }
            _ => None,
        };
        let banner = page_item.as_ref().filter(|_| self.route == Route::Artist && self.opts.artist_banner).and_then(|i| i.banner.as_deref());
        let badge = match page_item.as_ref() {
            Some(i) if i.r#type == "playlist" => crate::live::list_badge(&i.id),
            None if self.route == Route::Downloads => crate::live::list_badge(crate::library::OFFLINE),
            _ => None,
        };
        let searchable = self.route == Route::Downloads || self.route == Route::Album && matches!(self.sel.as_ref().map(|s| s.0), Some("playlists" | "spotify"));
        let find_open = searchable && ui.ctx().data(|d| d.get_temp::<Find>(self.find_id())).is_some_and(|f| f.open);
        let bar_a = tween(ui.ctx(), ui.scope_id().with("hero-bar"), if off > HERO_H - 72. { 1. } else { 0. }, if reduced_motion() { 0. } else { 0.22 }, |t| bezier(0.22, 1., 0.36, 1., t));

        // 1. Full hero scrolling away with the page.
        if off < HERO_H + 16. {
            let y0 = card.min.y - off;
            let full = Rect::from_min_size(pos2(card.min.x, y0), vec2(card.width(), HERO_H));
            let wash_tex = self.g.wash(ui.ctx(), &t, banner.or(cover_url));
            if let Some(url) = banner {
                ui.painter().rect_filled(full, rad(0.), t.s1);
                paint_cover(ui, url, full, rad(0.), Color32::WHITE);
            }
            if self.opts.tint {
                let veil = Color32::WHITE.gamma_multiply(if banner.is_some() { 0.5 } else { 1. });
                egui::Image::new(sized(wash_tex, 1.)).fit_to_exact_size(full.size()).tint(veil).paint_at(ui, full);
                if self.opts.viz_ambient {
                    // The header glow, drawn again on top as added light that swells with the music.
                    let lv = crate::viz::levels(ui.ctx(), &self.pl.engine);
                    crate::viz::repaint(ui.ctx(), &lv);
                    let g = (lv.gate() * (0.1 + 0.4 * lv.bass + 0.9 * lv.punch + 0.5 * lv.kick) * 255.).min(255.) as u8;
                    for _ in 0..3 {
                        if g > 0 {
                            egui::Image::new(sized(wash_tex, 1.)).fit_to_exact_size(full.size()).tint(Color32::from_rgba_premultiplied(g, g, g, 0)).paint_at(ui, full);
                        }
                    }
                }
            } else if banner.is_none() {
                ui.painter().rect_filled(full, rad(0.), t.s2);
            }
            if banner.is_some() {
                fade_down(ui.painter(), full, t.s1);
            }

            // When the sticky bar is active, clip the hero child UI below HERO_MIN so clicks on the bar never hit the hero underneath.
            let hero_clip = if bar_a > 0.5 {
                Rect::from_min_max(pos2(card.min.x, card.min.y + HERO_MIN), card.max)
            } else {
                card
            }
            .intersect(ui.clip_rect());
            let mut hui = ui.new_child(egui::UiBuilder::new().id_salt("hero-full").max_rect(full));
            hui.set_clip_rect(hero_clip);
            self.hero_full(&mut hui, card, full, round, title, by, sub, cover_url, badge, tracks, save, &page_item, searchable && bar_a <= 0.5, find_open);
        }

        // 2. Solid sticky bar.
        if bar_a > 0.01 {
            let dy = -6. * (1. - bar_a);
            let bar = Rect::from_min_size(pos2(card.min.x, card.min.y + dy), vec2(card.width(), HERO_MIN));
            let [r, g, b, _] = t.s1.to_array();
            ui.painter().rect_filled(bar, rad(0.), Color32::from_rgba_unmultiplied(r, g, b, (255. * bar_a).round() as u8));
            ui.painter().line_segment(
                [pos2(bar.min.x, bar.max.y - 0.5), pos2(bar.max.x, bar.max.y - 0.5)],
                egui::Stroke::new(1., t.edge().gamma_multiply(bar_a)),
            );
            let mut bui = ui.new_child(egui::UiBuilder::new().id_salt("hero-bar").max_rect(bar));
            bui.set_clip_rect(bar.intersect(card).intersect(ui.clip_rect()));
            bui.set_opacity(bar_a);
            self.hero_bar(&mut bui, bar, round, title, by, sub, cover_url, badge, tracks, &page_item, searchable, bar_a > 0.5, find_open);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hero_full(&mut self, ui: &mut egui::Ui, card: Rect, full: Rect, round: bool, title: &str, by: Option<(&str, Option<&str>)>, sub: &str, cover_url: Option<&str>, badge: Option<&'static str>, tracks: &[Track], save: Option<(&'static str, &str, bool)>, page_item: &Option<Item>, show_find: bool, find_open: bool) {
        let t = self.t;
        let p = ui.painter().clone();
        let wash_hit = ui.interact(full, ui.scope_id().with("wash"), egui::Sense::click());
        if let (true, Some(it), Some(pos)) = (wash_hit.secondary_clicked(), page_item, wash_hit.interact_pointer_pos()) {
            self.ctx_menu = Some((pos, Target::Item(it.clone())));
        }

        let y0 = full.min.y;
        let side = 176.;
        // A video's wide thumbnail keeps its shape instead of being cropped square.
        let wide = cover_url.filter(|_| !round).and_then(|u| wide_aspect(ui.ctx(), u, vec2(side, side))).filter(|a| *a > 1.3);
        let art = Rect::from_min_size(pos2(card.min.x + 26., y0 + 36.), vec2(side * wide.unwrap_or(1.), side));
        let ar = if round { side / 2. } else { 12. };
        // While the picture is enlarged it has left its slot; the viewer flies back to wherever the slot is now.
        match self.viewer.as_mut().filter(|v| Some(v.url.as_str()) == cover_url) {
            Some(v) => (v.from, v.radius) = (art, ar),
            None => {
                shadow(&p, art, ar, 6, 22, 71);
                self.thumb_l(ui, cover_url, art, ar, false, badge);
            }
        }
        if let Some(url) = cover_url.filter(|u| matches!(self.route, Route::Album | Route::Artist) && cover_aspect(ui.ctx(), u, art.size()).is_some()) {
            let hit = press(ui, "hero-art", art);
            if hit.clicked() {
                self.open_viewer(ui.ctx(), url, title, art, ar);
            }
            if let (true, Some(it), Some(pos)) = (hit.secondary_clicked(), page_item, hit.interact_pointer_pos()) {
                self.ctx_menu = Some((pos, Target::Item(it.clone())));
            }
        }
        let (mx, bottom) = (art.max.x + 24., art.max.y);

        let mw = (card.max.x - 26. - mx).max(0.);
        let ay = bottom - 35.;
        let by_y = ay - 22.;

        // Title (no kicker above it).
        let title_f = font_w(if title.chars().count() > 26 { 32. } else { 40. }, Weight::Bold);
        let title_cy = by_y - 16. - title_f.size * 0.55;
        trunc(&p, pos2(mx, title_cy), mw, title, title_f, t.tx);

        // Metadata row: source mark + artist avatar + clickable artist link + · + sub.
        let (name, aid) = by.unzip();
        let aid = aid.flatten();
        let one = tracks.first().filter(|f| tracks.iter().all(|t| t.source == f.source)).map(|f| f.source.as_str()).or(page_item.as_ref().and_then(|i| i.source.as_deref()).filter(|_| tracks.is_empty()));
        let mut x = mx + self.source_mark(ui, one, mx, by_y, t.tm);
        if let Some(n) = name {
            let nf = font_w(14., Weight::Semi);
            let ax0 = x;
            let own = page_item.as_ref().and_then(|i| i.author_avatar.clone());
            if own.is_some() || aid.is_some() || page_item.as_ref().is_some_and(|i| i.author.is_some()) {
                let pic = own.or_else(|| self.data.detail(ui.ctx(), "artists", aid?).ready().and_then(|d| d.item.thumbnail.clone()));
                self.avatar(ui, pic.as_deref(), pos2(x + 10., by_y), 10., Some(n));
                x += 27.;
            }
            let r = trunc(&p, pos2(x, by_y), (card.max.x - 26. - x).max(0.), n, nf, t.tx);
            if let Some(id) = aid {
                let link = Rect::from_min_max(pos2(ax0, r.min.y), r.max);
                let hit = ui.interact(link.expand2(vec2(2., 4.)), ui.scope_id().with("hero-artist"), egui::Sense::click());
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    p.line_segment([r.left_bottom() + vec2(0., 1.), r.right_bottom() + vec2(0., 1.)], (1., t.tx));
                }
                if hit.clicked() {
                    self.open_artist(id);
                }
            }
            x = r.max.x + 6.;
            if !sub.is_empty() {
                p.text(pos2(x, by_y), Align2::LEFT_CENTER, "·", font(14.), t.tm);
                x += 14.;
            }
        }
        trunc(&p, pos2(x, by_y), (card.max.x - 26. - x).max(0.), sub, font(13.5), t.tm);

        // Action row directly below metadata.
        let play_w = 14. + 16. + 8. + text_w(&p, "Play", font_w(13., Weight::Semi)) + 18.;
        let play = Rect::from_min_size(pos2(mx, ay), vec2(play_w, 35.));
        let r = ui.interact(play, ui.scope_id().with("play"), egui::Sense::click());
        p.rect_filled(play, rad(17.5), if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax });
        icon(ui, icon!("play"), pos2(play.min.x + 22., play.center().y), 16., t.on_ax);
        p.text(pos2(play.min.x + 14. + 16. + 8., play.center().y), Align2::LEFT_CENTER, "Play", font_w(13., Weight::Semi), t.on_ax);
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, 0, false);
        }
        let mut x = play.max.x + 8.;
        if icon_button(ui, &t, "page-shuffle", pos2(x + 17.5, ay + 17.5), 35., icon!("shuf"), 18., t.tm).clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, 0, true);
        }
        x += 43.;
        let radio = page_item.as_ref().filter(|i| matches!(i.r#type.as_str(), "album" | "artist" | "playlist") && !self.sources.with_cap("radio").is_empty());
        if let Some(it) = radio {
            let hit = icon_button(ui, &t, "page-radio", pos2(x + 17.5, ay + 17.5), 35., icon!("radio"), 18., t.tm);
            if hit.on_hover_text("Start radio").clicked() {
                self.touch_page();
                self.pl.item_radio(ui.ctx(), &it.r#type, &it.id, it.source.as_deref().unwrap_or("yt"));
            }
            x += 43.;
        }
        let mut labels = Vec::new();
        if let Some((kind, id, saved)) = save {
            let owned = page_item.as_ref().is_some_and(|i| i.editable || i.mine)
                || (kind == "playlists" && self.data.library_item(id).is_some_and(|i| i.editable || i.mine));
            if !owned {
                let label = if page_item.as_ref().is_some_and(|i| i.saved.is_some()) {
                    if saved { "Favorited" } else { "Favorite" }
                } else if saved {
                    "Saved"
                } else {
                    "Save"
                };
                labels.push(label);
            }
        }
        if matches!(self.sel.as_ref().map(|s| s.0), Some("spotify")) {
            labels.push("Export");
        }
        // ponytail: checks every song against the downloads each frame; cache if a huge playlist's header lags.
        let saveable: Vec<&Track> = tracks.iter().filter(|t| crate::downloads::can(t)).collect();
        if page_item.as_ref().is_some_and(|i| matches!(i.r#type.as_str(), "album" | "playlist" | "spotify")) && !saveable.is_empty() {
            labels.push(if saveable.iter().all(|t| crate::downloads::has(t)) { "Remove downloads" } else { "Download" });
        }
        if self.route == Route::Artist {
            labels.push("Discography");
        }
        for label in labels {
            let w = text_w(&p, label, font(13.)) + 24.;
            let b = Rect::from_min_size(pos2(x, ay), vec2(w, 35.));
            let disco = label == "Discography";
            let hot = tonal(ui, &t, label, b, 8., disco.then(|| t.ax.gamma_multiply(0.22)));
            if hot.clicked() {
                if label == "Export" {
                    self.data.export_spotify(ui.ctx(), title, tracks);
                } else if label == "Download" || label == "Remove downloads" {
                    crate::downloads::toggle_all(tracks);
                } else if label == "Discography" {
                    if let Some((_, id)) = self.sel.clone() {
                        self.open(Route::Discography, Some(("discography", id)));
                    }
                } else if let Some((kind, id, saved)) = save {
                    self.data.save(ui.ctx(), kind, id, !saved);
                }
            }
            p.text(b.center(), Align2::CENTER_CENTER, label, font(13.), if hot.hovered() { t.tx } else if disco { t.ax } else { t.tm });
            x += w + 8.;
        }
        if let Some(it) = page_item {
            let more = Rect::from_min_size(pos2(x, ay), vec2(35., 35.));
            if icon_button(ui, &t, "page-more", more.center(), 35., icon!("more"), 18., t.tm).clicked() {
                self.toggle_menu(Some(more), (pos2(more.min.x, more.max.y + 6.), Target::Item(it.clone())));
            }
            x += 43.;
        }
        if show_find {
            let find_w = if find_open { FIND_W } else { 35. };
            let right = card.max.x - 26.;
            let w = find_w.min(right - x).max(35.);
            self.find_box(ui, Rect::from_min_size(pos2(right - w, ay), vec2(w, 35.)));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hero_bar(&mut self, ui: &mut egui::Ui, bar: Rect, round: bool, title: &str, by: Option<(&str, Option<&str>)>, sub: &str, cover_url: Option<&str>, badge: Option<&'static str>, tracks: &[Track], page_item: &Option<Item>, searchable: bool, show_find: bool, find_open: bool) {
        let t = self.t;
        let p = ui.painter().clone();
        let cy = bar.center().y;
        let ay = cy - 16.;

        // Right-side compact controls (32px tall): Play pill, Shuffle, More, and playlist find_box.
        let play_w = 12. + 14. + 6. + text_w(&p, "Play", font_w(12.5, Weight::Semi)) + 16.;
        let bar_find_w = if !searchable { 0. } else if find_open { FIND_W.min((bar.width() * 0.35).max(120.)) } else { 32. };
        let acts_w = play_w
            + 8. + 32.
            + if page_item.is_some() { 8. + 32. } else { 0. }
            + if searchable { 8. + bar_find_w } else { 0. };
        let rx0 = bar.max.x - 22. - acts_w;

        // Left: 36x36 mini cover + stacked title & secondary line.
        let mini_art = Rect::from_min_size(pos2(bar.min.x + 22., cy - 18.), vec2(36., 36.));
        self.thumb_l(ui, cover_url, mini_art, if round { 18. } else { 6. }, false, badge);
        let tx = mini_art.max.x + 12.;
        let tw = (rx0 - 16. - tx).max(0.);
        let secondary = match by.map(|(n, _)| n) {
            Some(n) if !sub.is_empty() => format!("{n} · {sub}"),
            Some(n) => n.to_string(),
            None => sub.to_string(),
        };
        if secondary.is_empty() {
            trunc(&p, pos2(tx, cy), tw, title, font_w(14.5, Weight::Bold), t.tx);
        } else {
            trunc(&p, pos2(tx, cy - 8.), tw, title, font_w(14.5, Weight::Bold), t.tx);
            trunc(&p, pos2(tx, cy + 9.), tw, &secondary, font(11.5), t.tm);
        }

        // Right controls.
        let play = Rect::from_min_size(pos2(rx0, ay), vec2(play_w, 32.));
        let r = ui.interact(play, ui.scope_id().with("bar-play"), egui::Sense::click());
        p.rect_filled(play, rad(16.), if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax });
        icon(ui, icon!("play"), pos2(play.min.x + 19., cy), 14., t.on_ax);
        p.text(pos2(play.min.x + 12. + 14. + 6., cy), Align2::LEFT_CENTER, "Play", font_w(12.5, Weight::Semi), t.on_ax);
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, 0, false);
        }
        let mut x = play.max.x + 8.;
        if icon_button(ui, &t, "bar-shuffle", pos2(x + 16., cy), 32., icon!("shuf"), 16., t.tm).clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, 0, true);
        }
        x += 40.;
        if let Some(it) = page_item {
            let more = Rect::from_min_size(pos2(x, ay), vec2(32., 32.));
            if icon_button(ui, &t, "bar-more", more.center(), 32., icon!("more"), 16., t.tm).clicked() {
                self.toggle_menu(Some(more), (pos2(more.min.x, more.max.y + 6.), Target::Item(it.clone())));
            }
            x += 40.;
        }
        if searchable && show_find {
            self.find_box(ui, Rect::from_min_size(pos2(x, ay), vec2(bar_find_w, 32.)));
        }
    }

    /// Song table filling the card below the collapsed hero, in one scroll area: the tall hero's space, the column
    /// header, virtualized rows, then (with `footer`: artist id, own shelves, note) the page's shelves.
    /// Returns the scroll offset, which collapses the hero.
    pub fn tracks_table(&mut self, ui: &mut egui::Ui, card: Rect, tracks: &[Track], footer: Option<(&str, &[Section], &str)>) -> f32 {
        // Songs with their own covers (playlists) get a cover column in place of the number column.
        let offline = self.route == Route::Downloads;
        let local_artist = self.route == Route::Local && matches!(self.sel.as_ref().map(|s| s.0), Some("local-artist"));
        let covers = offline || local_artist || self.route == Route::Album && matches!(self.sel.as_ref().map(|s| s.0), Some("playlists" | "spotify"));
        let look = if covers { Look { cover_w: self.cover_px(), open: !(offline || local_artist), album: true } } else { Look { cover_w: 0., open: false, album: false } };
        let rh = if covers { self.cover_row_h() } else if self.opts.compact { 34. } else { ROW_H };
        let (tl, tr) = (card.min.x + 6., card.max.x - 6.);
        let list = card;
        let mut lui = App::region(ui, list);
        lui.spacing_mut().item_spacing = vec2(0., 0.);
        // Header clicks sort the list: (column, ascending); kept per page so it survives a visit elsewhere.
        let sort_id = ui.scope_id().with(("sort", self.route, &self.sel));
        let mut sort: Option<(usize, bool)> = ui.ctx().data(|d| d.get_temp(sort_id)).flatten();
        if self.pick_scope != Some(sort_id) {
            self.picked.clear();
            self.pick_scope = Some(sort_id);
        }
        let find_id = self.find_id();
        let find: Find = ui.ctx().data(|d| d.get_temp(find_id)).unwrap_or_default();
        let query = find.query.as_str();
        // Filtered and sorted rows are kept until the songs (address, length, ids and playability), the query or the sort change.
        let shown = (sort.is_some() || !query.trim().is_empty()).then(|| {
            let cache_id = sort_id.with("order");
            let songs = cache_id.with((tracks.as_ptr() as usize, tracks.len(), query, sort));
            let fp = tracks.iter().fold(songs, |f, t| f.with((&t.id, t.resolving, t.unavailable)));
            match ui.ctx().data(|d| d.get_temp::<(egui::Id, Arc<(Vec<usize>, Vec<Track>)>)>(cache_id)) {
                Some((f, v)) if f == fp => v,
                _ => {
                    let o = view(tracks, query, sort);
                    let rows = o.iter().map(|&i| tracks[i].clone()).collect();
                    let v = Arc::new((o, rows));
                    ui.ctx().data_mut(|d| d.insert_temp(cache_id, (fp, v.clone())));
                    v
                }
            }
        });
        let order = shown.as_ref().map(|v| &v.0);
        let tracks = shown.as_ref().map_or(tracks, |v| &v.1[..]);
        let shown_sort = sort;
        let n = tracks.len();
        let breaks = if order.is_none() { disc_breaks(tracks) } else { vec![] };
        // Offline listening: one chip per source (with "All" first) once the downloads come from more than one.
        let chips_id = egui::Id::unique("offline-chips");
        let (labels, cur_chip): (Vec<String>, usize) = if offline { ui.ctx().data(|d| d.get_temp(chips_id)).unwrap_or_default() } else { Default::default() };
        let chips_h = if labels.len() > 2 { CHIPS_H } else { 0. };
        let strip = if offline { STRIP_H + chips_h } else { 0. };
        let base = HERO_H + strip + HEAD;
        let sa = ScrollArea::vertical().id_salt(("tracks", self.route, &self.sel)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let sa = match crate::gfx::page_bar_set(&lui) {
            Some(o) => sa.vertical_scroll_offset(o),
            None => sa,
        };
        let out = sa.show_viewport(&mut lui, |ui, vp| {
            ui.add_space(HERO_H);
            if offline {
                let (_, r) = ui.allocate_space(vec2(list.width(), STRIP_H));
                self.storage_strip(ui, Rect::from_min_max(pos2(tl + 16., r.min.y + 6.), pos2(tr - 16., r.max.y - 12.)));
                if chips_h > 0. {
                    let (_, r) = ui.allocate_space(vec2(list.width(), chips_h));
                    let names: Vec<&str> = labels.iter().map(String::as_str).collect();
                    let sel = self.chips(ui, "offline-src", tl + 16., r.min.y, &names, cur_chip);
                    if sel != cur_chip {
                        ui.ctx().data_mut(|d| d.insert_temp(chips_id, (labels.clone(), sel)));
                        ui.ctx().request_repaint();
                    }
                }
            }
            let (_, head) = ui.allocate_space(vec2(list.width(), HEAD));
            self.table_head(ui, head.min.y + 14., tl, tr, look, Some(&mut sort));
            // Rows are virtualized by hand (not `show_rows`) so the footer can follow the last one.
            // Dividers make rows later than the first disc sit lower, so the range errs wide: starting as if all of them were above, ending as if none were.
            let pad = DISC_H * breaks.len() as f32;
            let (first, last) = ((((vp.min.y - base - pad).max(0.) / rh) as usize).min(n), ((((vp.max.y - base).max(0.) / rh).ceil() as usize) + 1).min(n));
            if let Some((kind, id)) = self.sel.as_ref().map(|s| (s.0, s.1.as_str())).filter(|(kind, id)| *kind == "spotify" || id.starts_with("spotify:")) {
                let pad = 16;
                let start = first.saturating_sub(pad);
                let end = (last + pad).min(n);
                // Matching works on the page's own order, not the searched or sorted one.
                self.data.want_spotify(ui.ctx(), kind, id, (start..end).map(|i| order.as_ref().map_or(i, |o| o[i])));
            }
            // Load the covers just outside the viewport, so rows scroll in with them already there.
            if look.cover_w > 0. {
                for tk in tracks[first.saturating_sub(PRELOAD_ROWS)..first].iter().chain(&tracks[last..(last + PRELOAD_ROWS).min(n)]) {
                    if let Some(u) = &tk.thumbnail {
                        crate::gfx::preload_cover(ui.ctx(), u, vec2(look.cover_w, rh - COVER_PAD));
                    }
                }
            }
            ui.add_space(first as f32 * rh + DISC_H * breaks.partition_point(|&b| b < first) as f32);
            let mut acts = Acts::default();
            let cuts = std::iter::once(first).chain(breaks.iter().copied().filter(|&b| b > first && b < last)).chain([last]).collect::<Vec<_>>();
            for w in cuts.windows(2) {
                if breaks.binary_search(&w[0]).is_ok() {
                    self.disc_divider(ui, tracks[w[0]].disc.unwrap_or(0), (tl, tr));
                }
                acts.merge(self.track_rows(ui, "table", tracks, w[0]..w[1], (tl, tr), rh, look));
            }
            ui.add_space((n - last) as f32 * rh + DISC_H * (breaks.len() - breaks.partition_point(|&b| b < last)) as f32);
            if n == 0 && !query.is_empty() {
                let (_, r) = ui.allocate_space(vec2(list.width(), ROW_H));
                trunc(ui.painter(), pos2(tl + 12., r.center().y), tr - tl - 24., "No songs match your search.", font(13.), self.t.tm);
            }
            if let Some((artist_id, own, note)) = footer {
                self.track_footer(ui, (card.min.x + 14., card.width() - 28., list.width()), tracks, artist_id, own, note);
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
            acts
        });
        scroll_fades(&lui, &out, self.t.s1);
        crate::gfx::page_bar(&lui, out.id, &out, card.min.y + (HERO_H - out.state.clamped_offset().y).max(HERO_MIN), self.t.tf);
        self.apply_acts(ui, tracks, out.inner, look);
        self.table_keys(ui, tracks);
        // A new query starts from the first match, not from wherever the full list was scrolled to.
        if find.query != find.seen {
            if out.state.clamped_offset().y > HERO_H - HERO_MIN {
                ui.ctx().data_mut(|d| d.insert_temp(lui.scope_id().with("page-bar-set"), HERO_H - HERO_MIN));
                ui.ctx().request_repaint();
            }
            ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Find>(find_id).seen = find.query.clone());
        }
        if sort != shown_sort {
            ui.ctx().data_mut(|d| d.insert_temp(sort_id, sort));
            ui.ctx().request_repaint();
        }
        out.state.clamped_offset().y
    }

    fn disc_divider(&self, ui: &mut egui::Ui, disc: u32, (tl, tr): (f32, f32)) {
        let (_, r) = ui.allocate_space(vec2(tr - tl + 12., DISC_H));
        let (x, y) = (tl + NUM_X + 16., r.center().y + 4.);
        icon(ui, icon!("alb"), pos2(x, y), 14., self.t.tf);
        ui.painter().text(pos2(x + 14., y), Align2::LEFT_CENTER, format!("Disc {disc}"), font_w(11.5, Weight::Semi), self.t.tf);
    }

    fn find_id(&self) -> egui::Id {
        egui::Id::unique(("find", self.route, &self.sel))
    }

    /// Playlist search at the right end of the header, in `r`: an icon until clicked (or Ctrl F), then a field.
    /// Esc closes it, as does leaving it empty.
    fn find_box(&self, ui: &mut egui::Ui, r: Rect) {
        let t = self.t;
        let (key, id) = (self.find_id(), egui::Id::unique("find-box"));
        let mut f: Find = ui.ctx().data(|d| d.get_temp(key)).unwrap_or_default();
        let before = (f.query.clone(), f.open);
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            (f.open, f.grab) = (true, true);
        }
        // A field gives up focus on Esc before it is drawn, so "lost this frame" counts too.
        let had = ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id));
        if f.open && had && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            (f.open, f.query) = (false, String::new());
        }
        if !f.open {
            let s = r.height();
            if icon_button(ui, &t, "find", pos2(r.max.x - s / 2., r.center().y), s, icon!("search"), if s <= 32. { 16. } else { 18. }, t.tm).clicked() {
                (f.open, f.grab) = (true, true);
            }
        } else {
            if std::mem::take(&mut f.grab) {
                ui.memory_mut(|m| m.request_focus(id));
            }
            ui.painter().rect_filled(r, rad(8.), t.s2);
            if ui.memory(|m| m.has_focus(id)) {
                ui.painter().rect_stroke(r, rad(8.), egui::Stroke::new(2., t.ax), egui::StrokeKind::Inside);
            }
            icon(ui, icon!("search"), pos2(r.min.x + 18., r.center().y), 16., t.tm);
            let edit = Rect::from_min_max(pos2(r.min.x + 34., r.min.y), pos2(r.max.x - 8., r.max.y));
            ui.put(edit, egui::TextEdit::singleline(&mut f.query).id(id).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER)
                .font(font(12.5)).hint_text(egui::RichText::new("Search in playlist").color(t.tm)).desired_width(edit.width()));
            f.open = !f.query.is_empty() || ui.memory(|m| m.has_focus(id));
        }
        if (f.query.clone(), f.open) != before {
            ui.ctx().request_repaint();
        }
        ui.ctx().data_mut(|d| d.insert_temp(key, f));
    }

    /// Offline listening: the downloaded songs as one playlist, with the downloads that are running first.
    fn offline_page(&mut self, ui: &mut egui::Ui, card: Rect) {
        let all = crate::downloads::rows();
        let chips_id = egui::Id::unique("offline-chips");
        let picked = ui.ctx().data(|d| d.get_temp::<(Vec<String>, usize)>(chips_id)).map_or(0, |(_, i)| i);
        // Rebuilt when the downloads (a new `rows` list) or the chip change; running downloads' progress is read per row.
        type Page = (Arc<Vec<Track>>, usize, Arc<(Vec<String>, usize, Vec<Track>, Vec<Track>, String)>);
        let cache_id = egui::Id::unique("offline-page");
        let page = match ui.ctx().data(|d| d.get_temp::<Page>(cache_id)) {
            Some((a, p, v)) if Arc::ptr_eq(&a, &all) && p == picked => v,
            _ => {
                // The source chips (drawn in the table's scroll area) and the one picked; a pick whose source is gone falls back to All.
                let norm = |s: &str| if s == "youtube" { "yt".to_string() } else { s.to_string() };
                let mut sources: Vec<String> = vec![];
                for t in all.iter() {
                    if !sources.contains(&norm(&t.source)) {
                        sources.push(norm(&t.source));
                    }
                }
                let picked = if picked <= sources.len() { picked } else { 0 };
                let labels: Vec<String> = ["All".to_string()].into_iter().chain(sources.iter().map(|s| self.sources.name(s))).collect();
                let songs: Vec<Track> = match picked {
                    0 => all.to_vec(),
                    n => all.iter().filter(|t| norm(&t.source) == sources[n - 1]).cloned().collect(),
                };
                let (_, _, by) = crate::downloads::stats();
                let bytes: u64 = by.iter().map(|(_, b)| b).sum();
                let mut sub = crate::live::summary(&songs);
                if bytes > 0 {
                    sub += &format!(" · {}", if bytes >= 1 << 30 { format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{} MB", (bytes + (1 << 19)) >> 20) });
                }
                let ready = crate::downloads::ready(&songs);
                let v = Arc::new((labels, picked, songs, ready, sub));
                ui.ctx().data_mut(|d| d.insert_temp::<Page>(cache_id, (all.clone(), picked, v.clone())));
                v
            }
        };
        let (labels, picked, songs, ready, sub) = &*page;
        ui.ctx().data_mut(|d| d.insert_temp(chips_id, (labels.clone(), *picked)));
        let off = if songs.is_empty() {
            self.note(ui, card, card.min.y + HERO_H - 30., "Nothing saved yet. Right-click a song and pick Download.");
            0.
        } else {
            self.tracks_table(ui, card, songs, None)
        };
        self.hero(ui, card, false, "Offline", "Offline listening", None, sub, None, ready, None, off);
    }

    /// A cover whose song is downloading: grey, with the colour wiping in from the bottom as it fills, all under a scrim
    /// with the percentage. When the song has finished, the scrim and the percentage fade out.
    fn download_cover(&self, ui: &mut egui::Ui, url: Option<&str>, r: Rect, d: crate::downloads::Live) {
        let p = ui.painter().clone();
        p.rect_filled(r, rad(6.), self.t.s3);
        let frac = d.p.unwrap_or(0.).clamp(0., 1.);
        if let Some(u) = url {
            paint_cover_gray(ui, u, r, rad(6.), Color32::WHITE);
            let mut lit = ui.new_child(egui::UiBuilder::new().max_rect(r));
            lit.set_clip_rect(Rect::from_min_max(pos2(r.min.x, r.max.y - r.height() * frac), r.max).intersect(ui.clip_rect()));
            paint_cover(&lit, u, r, rad(6.), Color32::WHITE);
        }
        let k = d.done.map_or(1., |s| 1. - ((s - 0.1) / 0.6).clamp(0., 1.));
        p.rect_filled(r, rad(6.), Color32::from_black_alpha((130. * k) as u8));
        if k > 0. {
            let text = if d.p.is_some() { format!("{}%", (frac * 100.) as u32) } else { "…".into() };
            p.text(r.center(), Align2::CENTER_CENTER, text, font_w(11., Weight::Semi), Color32::WHITE.gamma_multiply(k));
        }
        if d.done.is_some_and(|s| s < crate::downloads::FADE) {
            ui.ctx().request_repaint();
        }
    }

    /// Offline listening: what the downloads take on disk, split by source. `r` is the whole panel; its content keeps an
    /// even 18px from every edge.
    fn storage_strip(&self, ui: &egui::Ui, r: Rect) {
        const PAD: f32 = 18.;
        let (t, p) = (self.t, ui.painter());
        let (songs, running, by) = crate::downloads::stats();
        p.rect_filled(r, rad(14.), t.s2);
        let total: u64 = by.iter().map(|(_, b)| b).sum();
        let size = |b: u64| if b >= 1 << 30 { format!("{:.1} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{} MB", (b + (1 << 19)) >> 20) };
        let (l, rt) = (r.min.x + PAD, r.max.x - PAD);
        let head_y = r.min.y + PAD + 2.;
        p.text(pos2(l, head_y), Align2::LEFT_CENTER, "On this device", font_w(13., Weight::Semi), t.tm);
        let used = if total > 0 { size(total) } else { format!("{songs} song{}", if songs == 1 { "" } else { "s" }) };
        let used_w = text_w(p, &used, font_w(13., Weight::Bold));
        p.text(pos2(rt, head_y), Align2::RIGHT_CENTER, &used, font_w(13., Weight::Bold), t.tx);
        if running > 0 {
            p.text(pos2(rt - used_w - 12., head_y), Align2::RIGHT_CENTER, format!("{running} downloading"), font_w(13., Weight::Semi), t.ax);
        }
        let bar = Rect::from_min_size(pos2(l, head_y + 14.), vec2(rt - l, 8.));
        if total == 0 {
            p.rect_filled(bar, rad(4.), t.s3);
            return;
        }
        // Segments share the bar with a 2px gap; only its two ends are rounded.
        let gap = 2.;
        let usable = bar.width() - gap * (by.len() - 1) as f32;
        let mut x = bar.min.x;
        for (i, (src, b)) in by.iter().enumerate() {
            let w = (usable * *b as f32 / total as f32).max(4.);
            let (first, last) = (i == 0, i + 1 == by.len());
            let c = |on: bool| if on { 4 } else { 1 };
            let rounding = egui::CornerRadius { nw: c(first), sw: c(first), ne: c(last), se: c(last) };
            p.rect_filled(Rect::from_min_size(pos2(x, bar.min.y), vec2(w, 8.)), rounding, source_colour(src, i, &t));
            x += w + gap;
        }
        let ly = bar.max.y + 18.;
        let mut lx = l;
        for (i, (src, b)) in by.iter().enumerate() {
            p.circle_filled(pos2(lx + 4., ly), 4., source_colour(src, i, &t));
            let name = self.sources.name(src);
            let label = format!("{name}  {}", size(*b));
            let w = text_w(p, &label, font(12.5));
            p.text(pos2(lx + 15., ly), Align2::LEFT_CENTER, label, font(12.5), t.tm);
            lx += 15. + w + 20.;
        }
    }

    /// "# TITLE ARTIST TIME" with its rule, centred on `hy`. With `sort`, the labels are buttons: a click on a column
    /// cycles ascending, descending, off; "#" turns sorting off.
    pub fn table_head(&self, ui: &egui::Ui, hy: f32, tl: f32, tr: f32, look: Look, mut sort: Option<&mut Option<(usize, bool)>>) {
        let (t, p) = (self.t, ui.painter());
        let cols = columns(tl, tr - tl, look.num(), look.album);
        let head = font_w(11., Weight::Semi);
        let cur = sort.as_deref().copied().flatten();
        for (i, label) in ["#", "TITLE", "ARTIST", "ALBUM", "TIME"].iter().enumerate() {
            let (cx, cw) = cols[i];
            if i == 3 && !look.album {
                continue;
            }
            let hit = sort.is_some().then(|| press(ui, ("head", i), Rect::from_min_size(pos2(cx - 4., hy - 12.), vec2(cw + 8., 24.))));
            let active = cur.filter(|c| c.0 == i);
            let col = if active.is_some() || hit.as_ref().is_some_and(|h| h.hovered()) { t.tx } else { t.tf };
            if i == 0 {
                p.text(pos2(cx + NUM_X, hy), Align2::CENTER_CENTER, label, head.clone(), col);
            } else if i == 4 {
                p.text(pos2(cx + cw, hy), Align2::RIGHT_CENTER, label, head.clone(), col);
            } else {
                p.text(pos2(cx, hy), Align2::LEFT_CENTER, label, head.clone(), col);
            }
            if let Some((_, asc)) = active {
                // Caret beside the label (left of it for the right-aligned TIME).
                let w = text_w(p, label, head.clone());
                let x = if i == 4 { cx + cw - w - 9. } else { cx + w + 9. };
                let d = if asc { -2. } else { 2. };
                p.add(egui::Shape::line(vec![pos2(x - 3.5, hy - d), pos2(x, hy + d), pos2(x + 3.5, hy - d)], (1.5, t.tx)));
            }
            if let (Some(s), Some(h)) = (sort.as_deref_mut(), hit) {
                if h.clicked() {
                    *s = match (i, *s) {
                        (0, _) => None,
                        (_, Some((c, true))) if c == i => Some((i, false)),
                        (_, Some((c, false))) if c == i => None,
                        _ => Some((i, true)),
                    };
                }
            }
        }
        p.line_segment([pos2(tl + 12., hy + 14.), pos2(tr - 12., hy + 14.)], (1., t.s2));
    }

    /// Rows `range` of `tracks`, stacked down `ui` between x `tl..tr`; `sid` keeps two tables on a page apart.
    /// Row height of lists with covers (search songs, playlists), following the density setting.
    pub fn cover_row_h(&self) -> f32 {
        if self.opts.compact { COVER_ROW_COMPACT } else { COVER_ROW_H }
    }

    pub fn cover_px(&self) -> f32 {
        self.cover_row_h() - COVER_PAD
    }

    /// Starts loading what is liked, once, so the stars know.
    pub fn load_likes(&mut self, ctx: &egui::Context) {
        self.data.detail(ctx, "playlists", "LM");
        let ids: Vec<String> = self.sources.list(ctx).and_then(|l| l.ok()).unwrap_or_default().into_iter().filter(|s| s.enabled && s.r#type != "youtube" && s.caps.iter().any(|c| c == "like")).map(|s| s.id).collect();
        if !ids.is_empty() {
            self.data.load_source_likes(ctx, ids);
        }
    }

    pub fn track_rows(&mut self, ui: &mut egui::Ui, sid: &'static str, tracks: &[Track], range: std::ops::Range<usize>, (tl, tr): (f32, f32), rh: f32, look: Look) -> Acts {
        let t = self.t;
        let cols = columns(tl, tr - tl, look.num(), look.album);
        let time = ui.ctx().input(|i| i.time) as f32;
        let mut a = Acts::default();
        // A playlist or album from one source says so once, in its header; rows only say it when the list mixes sources.
        let mixed = crate::sources::mixed(tracks.iter().map(|t| t.source.as_str()));
        for ix in range {
            let (_, r) = ui.allocate_space(vec2(tr - tl + 12., rh));
            let row = Rect::from_min_max(pos2(tl, r.min.y), pos2(tr, r.max.y));
            // Even-numbered rows (2nd, 4th, ...) sit on a brighter band. Hover is read off the pointer position, not the
            // row's own response, so the row stays lit while the pointer is over a button or link inside it.
            let hot = ui.rect_contains_pointer(row);
            let band = if hot { t.s2 } else { t.s1.lerp_to_gamma(t.s2, 0.5) };
            let table = sid == "table";
            a.table = table;
            let chosen = table && self.picked.contains(&tracks[ix].id);
            let band = if chosen { t.s1.lerp_to_gamma(t.ax, if hot { 0.34 } else { 0.26 }) } else { band };
            let hit = tonal(ui, &t, (sid, "row", ix), row, 8., (hot || chosen || ix % 2 == 1).then_some(band));
            if hit.clicked() {
                let m = ui.input(|i| i.modifiers);
                if table && (m.command || m.shift) {
                    self.pick(tracks, ix, m);
                } else {
                    a.clicked = Some(ix);
                    if table {
                        self.picked.clear();
                        self.pick_anchor = ix;
                    }
                }
            }
            if let (true, Some(pos)) = (hit.secondary_clicked(), hit.interact_pointer_pos()) {
                a.menu = Some((pos, ix));
            }
            let tk = &tracks[ix];
            let pending = tk.resolving;
            // Offline listening: a song still downloading shows its progress on the cover and can't be played yet.
            let dl = if self.route == Route::Downloads { crate::downloads::live(tk) } else { None };
            let dim = pending || tk.unavailable || dl.is_some_and(|d| d.done.is_none());
            let cur = self.pl.is_current(tk);
            let playing = cur && self.pl.playing;
            // The equaliser is the only continuous animation, repainted at ~30fps.
            a.playing |= playing;
            let cy = row.center().y;
            let p = &ui.painter().clone();
            if look.cover_w > 0. {
                let mut cover = Rect::from_min_size(pos2(cols[0].0 + 26., cy - (rh - COVER_PAD) / 2.), vec2(look.cover_w, rh - COVER_PAD));
                p.text(pos2(cols[0].0 + NUM_X, cy), Align2::CENTER_CENTER, tk.track_no.map_or(ix + 1, |n| n as usize), font(13.), if dim { t.tf } else { t.tm });
                // A wide thumbnail (a video) is shown whole, letterboxed in its slot, instead of cropped to fill it.
                let wide = tk.thumbnail.as_deref().and_then(|u| wide_aspect(ui.ctx(), u, cover.size())).filter(|a| *a > 1.3 && look.cover_w <= rh - COVER_PAD);
                if let Some(a) = wide {
                    cover = Rect::from_center_size(cover.center(), vec2(cover.width(), cover.width() / a));
                }
                if let Some(d) = dl {
                    self.download_cover(ui, tk.thumbnail.as_deref(), cover, d);
                } else {
                    self.thumb(ui, tk.thumbnail.as_deref(), cover, 6.);
                    if dim {
                        p.rect_filled(cover, rad(6.), Color32::from_black_alpha(150));
                        if pending {
                            spinner(p, cover.center(), (rh - COVER_PAD) * 0.22, time, Color32::WHITE);
                        }
                    } else if cur {
                        p.rect_filled(cover, rad(6.), Color32::from_black_alpha(120));
                        equaliser(p, cover.center().x - 5., cy, time, playing, Color32::WHITE);
                    } else if hot {
                        p.rect_filled(cover, rad(6.), Color32::from_black_alpha(120));
                        icon(ui, icon!("play"), cover.center(), 18., Color32::WHITE);
                    }
                }
                // Rows with their own cover open the song's album; the cover plays it.
                if hot && !dim && press(ui, (sid, "row-play", ix), cover).clicked() {
                    a.play = Some(ix);
                }
            } else if cur {
                equaliser(p, cols[0].0 + NUM_X - 5., cy, time, playing, t.ax);
            } else if pending {
                spinner(p, pos2(cols[0].0 + NUM_X, cy), 7., time, Color32::WHITE);
            } else if hot {
                icon(ui, icon!("play"), pos2(cols[0].0 + NUM_X, cy), 14., t.tx);
            } else {
                p.text(pos2(cols[0].0 + NUM_X, cy), Align2::CENTER_CENTER, tk.track_no.map_or(ix + 1, |n| n as usize), font(13.), t.tm);
            }
            let title_col = if dim { t.tf } else if cur { t.ax } else { t.tx };
            title_trunc(ui, p, pos2(cols[1].0, cy), cols[1].1, &tk.title, if cur && !dim { font_w(14., Weight::Semi) } else { font_w(14., Weight::Medium) }, title_col, tk.explicit.then_some((15., if dim { t.tf } else { t.tm })));
            // The first artist links to its page; the rest of the credit follows in plain text.
            let known = tk.artists.first().filter(|a| !a.is_empty());
            let first_artist = known.map_or(crate::data::UNKNOWN_ARTIST, String::as_str);
            let rest = if tk.artists.len() > 1 { format!(", {}", tk.artists[1..].join(", ")) } else { String::new() };
            // Saved for offline listening (from this or another source); the list that is the downloads says so already.
            let saved = self.route != Route::Downloads && tk.source != crate::local::SOURCE && crate::downloads::has(tk);
            let bw = if saved { downloaded_badge(ui, &t, pos2(cols[2].0 + 7., cy)) } else { 0. };
            let sdx = bw + self.source_mark(ui, mixed.then_some(tk.source.as_str()), cols[2].0 + bw, cy, if dim { t.tf } else { t.tm });
            let (ax0, aw) = (cols[2].0 + sdx, cols[2].1 - sdx);
            let fw = text_w(p, first_artist, font(13.)).min(aw);
            let ar = Rect::from_min_size(pos2(ax0, cy - 9.), vec2(fw, 18.));
            let link = !dim && tk.artist_id.is_some() && known.is_some();
            let over = link && ui.rect_contains_pointer(ar);
            let p = ui.painter();
            trunc(p, pos2(ax0, cy), aw, first_artist, font(13.), if over { t.tx } else if dim { t.tf } else { t.tm });
            if over {
                p.line_segment([ar.left_bottom() + vec2(0., -1.), ar.right_bottom() + vec2(0., -1.)], (1., t.tx));
            }
            if fw < aw - 8. {
                trunc(p, pos2(ax0 + fw, cy), aw - fw, &rest, font(13.), if dim { t.tf } else { t.tm });
            }
            if link && press(ui, (sid, "row-artist", ix), ar).clicked() {
                a.artist = tk.artist_id.clone();
            }
            if look.album {
                trunc(ui.painter(), pos2(cols[3].0, cy), cols[3].1, tk.album.as_deref().unwrap_or(""), font(13.), if dim { t.tf } else { t.tm });
            }
            ui.painter().text(pos2(cols[4].0 + cols[4].1, cy), Align2::RIGHT_CENTER, tk.dur(), font(13.), if dim { t.tf } else { t.tm });
            // Fav and more: shown on hover (the fav star stays while liked).
            let likable = self.sources.can(&tk.source, "like");
            let liked = likable && self.data.is_liked(tk);
            if hot || liked {
                if likable {
                    let col = if liked { t.ax } else { t.tm };
                    if icon_button(ui, &t, (sid, "row-fav", ix), pos2(cols[5].0 + 14., cy), 28., if liked { icon!("starf") } else { icon!("star") }, 16., col).clicked() {
                        a.like = Some(ix);
                    }
                }
                let more = pos2(cols[5].0 + 46., cy);
                if icon_button(ui, &t, (sid, "row-more", ix), more, 28., icon!("more"), 16., t.tm).clicked() {
                    a.menu = Some((pos2(more.x - 14., more.y + 16.), ix));
                }
            }
        }
        a
    }

    /// Ctrl click toggles a row, Shift click picks everything from the last clicked row (Ctrl Shift adds it to the rest).
    fn pick(&mut self, tracks: &[Track], ix: usize, m: egui::Modifiers) {
        if m.shift {
            if !m.command {
                self.picked.clear();
            }
            let (a, b) = (self.pick_anchor.min(ix), self.pick_anchor.max(ix).min(tracks.len() - 1));
            self.picked.extend(tracks[a..=b].iter().map(|t| t.id.clone()));
        } else {
            let id = &tracks[ix].id;
            if !self.picked.remove(id) {
                self.picked.insert(id.clone());
            }
            self.pick_anchor = ix;
        }
    }

    /// The picked songs, in the order the table shows them.
    fn chosen(&self, tracks: &[Track]) -> Vec<Track> {
        tracks.iter().filter(|t| self.picked.contains(&t.id)).cloned().collect()
    }

    /// Ctrl A picks every song, Esc lets go, Ctrl C copies the picked songs and Ctrl V adds the copied ones to the playlist on the page.
    fn table_keys(&mut self, ui: &egui::Ui, tracks: &[Track]) {
        let ctx = ui.ctx();
        if ctx.memory(|m| m.focused().is_some()) || self.ctx_menu.is_some() || self.pl_pick.is_some() || self.name_ask.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
            self.picked.extend(tracks.iter().map(|t| t.id.clone()));
        }
        if !self.picked.is_empty() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.picked.clear();
        }
        // Copy and paste arrive as events of their own, not as key presses.
        for e in ctx.input(|i| i.events.clone()) {
            match e {
                egui::Event::Copy if !self.picked.is_empty() => self.copy_tracks(ctx, self.chosen(tracks)),
                egui::Event::Paste(text) if !self.clip.0.is_empty() && text == self.clip.1 => self.paste_tracks(ctx),
                _ => {}
            }
        }
    }

    /// Remembers `ts` for a paste, and puts their links on the system clipboard (which is also how a paste knows the copy is still current).
    pub fn copy_tracks(&mut self, ctx: &egui::Context, ts: Vec<Track>) {
        let text = ts.iter().map(|t| if t.source == crate::local::SOURCE { t.title.clone() } else { crate::menu::track_link(t) }).collect::<Vec<_>>().join("\n");
        ctx.copy_text(text.clone());
        crate::toast::info(format!("Copied {} {}", ts.len(), if ts.len() == 1 { "song" } else { "songs" }));
        self.clip = (ts, text);
    }

    fn paste_tracks(&mut self, ctx: &egui::Context) {
        let Some(item) = self.pl_ctx.as_deref().and_then(|id| self.data.library_item(id)) else {
            return crate::toast::info("Open one of your playlists to paste songs into it");
        };
        let src = item.source.as_deref().unwrap_or("yt");
        let plan = self.sources.plan(src, &self.clip.0);
        if plan.is_empty() {
            return crate::toast::error(format!("These songs can't go on a {} playlist", self.sources.name(src)));
        }
        self.data.put_songs(ctx, src, Some(&item.id), item.title, plan);
    }

    pub fn apply_acts(&mut self, ui: &egui::Ui, tracks: &[Track], a: Acts, look: Look) {
        if let Some(id) = a.artist {
            return self.open_artist(&id);
        }
        // Rows still resolving or with no YouTube counterpart have nothing to play yet.
        let usable = |ix: usize| !tracks[ix].resolving && !tracks[ix].unavailable;
        if a.play.is_some_and(usable) || (!look.open && a.clicked.is_some_and(usable)) {
            self.touch_page();
        }
        match (a.clicked, a.play) {
            (_, Some(ix)) if usable(ix) => self.pl.play_tracks(ui.ctx(), tracks, ix, false),
            (Some(ix), _) if usable(ix) && look.open => self.open_song(tracks[ix].clone()),
            (Some(ix), _) if usable(ix) => self.pl.play_tracks(ui.ctx(), tracks, ix, false),
            _ => {}
        }
        if let Some(ix) = a.like {
            let on = !self.data.is_liked(&tracks[ix]);
            self.data.like(ui.ctx(), tracks[ix].clone(), on);
        }
        if let Some((pos, ix)) = a.menu {
            if a.table && self.picked.contains(&tracks[ix].id) {
                self.ctx_menu = Some((pos, Target::Tracks(self.chosen(tracks), self.pl_ctx.clone())));
            } else {
                if a.table {
                    self.picked.clear();
                }
                self.ctx_menu = Some((pos, match &self.pl_ctx {
                    Some(id) => Target::PlTrack(tracks[ix].clone(), id.clone()),
                    None => Target::Track(tracks[ix].clone()),
                }));
            }
        }
        if a.playing {
            let ms = if ui.input(|i| i.focused) { 33 } else { 66 };
            ui.ctx().request_repaint_after(Duration::from_millis(ms));
        }
    }

    /// Under the rows: your play count, the page's own shelves (other versions), the artist's other albums, an artist card and similar artists.
    fn track_footer(&mut self, ui: &mut egui::Ui, dims: (f32, f32, f32), tracks: &[Track], artist_id: &str, own: &[Section], note: &str) {
        let t = self.t;
        let (l, w, full) = dims;
        let mut si = 0;
        self.play_count(ui, dims, tracks);
        if !note.is_empty() {
            let (_, r) = ui.allocate_space(vec2(full, 36.));
            trunc(ui.painter(), pos2(l + 8., r.center().y), w - 16., note, font(12.), t.tf);
        }
        for s in own {
            self.carousel(ui, dims, &s.title, s.items.iter(), si, true);
            si += 1;
        }
        if artist_id.is_empty() {
            return ui.add_space(crate::gfx::MINI_GUTTER);
        }
        let d = self.data.detail(ui.ctx(), "artists", artist_id);
        let ready = d.ready();
        let (mut open, mut sub) = (false, None);
        if let Some(a) = &ready {
            let skip: Vec<&str> = tracks.iter().filter_map(|t| t.album_id.as_deref()).collect();
            // "Appears on" is other artists' releases, and a popular release is listed again under its kind.
            let mut seen: std::collections::HashSet<&str> = skip.into_iter().collect();
            let more: Vec<&Item> = a.sections.iter().filter(|s| !s.title.eq_ignore_ascii_case("Appears on")).flat_map(|s| &s.items).filter(|i| i.r#type == "album" && seen.insert(i.id.as_str())).collect();
            let by = tracks.first().and_then(|t| t.artists.first()).map_or(a.item.title.as_str(), String::as_str);
            if !more.is_empty() {
                self.carousel(ui, dims, &format!("More by {by}"), more.into_iter(), si, true);
                si += 1;
            }

            // Artist card: round photo, name, audience and the start of the bio; the card opens the artist.
            let (_, hd) = ui.allocate_space(vec2(full, 44.));
            let p = ui.painter().clone();
            trunc(&p, pos2(l + 8., hd.center().y + 6.), w - 16., "About the artist", font_w(17., Weight::Bold), t.tx);
            const PHOTO: f32 = 132.;
            let tw = (w - 16. - PHOTO - 20. - 20. - 16.).max(0.);
            let bio = a.description.as_deref().filter(|_| self.opts.show_bio).map(|b| wrapped(&p, b, font(13.), t.tm, tw, 4));
            let text_h = 24. + 24. + 8. + bio.as_ref().map_or(0., |g| g.size().y + 10.) + 35.;
            let h = text_h.max(PHOTO) + 40.;
            let (_, row) = ui.allocate_space(vec2(full, h + 24.));
            let card = Rect::from_min_size(pos2(l + 8., row.min.y), vec2(w - 16., h));
            if tonal(ui, &t, "about-card", card, 14., Some(t.s2)).clicked() {
                open = true;
            }
            let photo = Rect::from_min_size(card.min + vec2(20., 20.), vec2(PHOTO, PHOTO));
            self.thumb(ui, a.item.thumbnail.as_deref(), photo, PHOTO / 2.);
            let tx = photo.max.x + 20.;
            let mut y = card.min.y + 20.;
            trunc(&p, pos2(tx, y + 12.), tw, &a.item.title, font_w(24., Weight::Bold), t.tx);
            y += 30.;
            if let Some(m) = a.monthly_listeners.as_deref().filter(|_| self.opts.show_monthly) {
                trunc(&p, pos2(tx, y + 8.), tw, m, font(13.), t.tm);
            }
            y += 24.;
            if let Some(g) = bio {
                let gh = g.size().y;
                p.galley(pos2(tx, y), g, t.tm);
                y += gh + 10.;
            }
            if let Some(ch) = a.channel_id.as_deref() {
                let label = if a.subscribed { "Subscribed" } else { "Subscribe" };
                let b = Rect::from_min_size(pos2(tx, y), vec2(text_w(&p, label, font_w(13., Weight::Semi)) + 28., 35.));
                let r = press(ui, "about-sub", b);
                let (fill, ink) = if a.subscribed { (if r.hovered() { Color32::from_gray(225) } else { Color32::WHITE }, Color32::BLACK) } else { (if r.hovered() { t.ax.gamma_multiply(0.9) } else { t.ax }, t.on_ax) };
                p.rect_filled(b, rad(17.5), fill);
                p.text(b.center(), Align2::CENTER_CENTER, label, font_w(13., Weight::Semi), ink);
                if r.clicked() {
                    sub = Some((ch.to_string(), !a.subscribed));
                    open = false;
                }
            }

            let similar: Vec<&Item> = a.sections.iter().flat_map(|s| &s.items).filter(|i| i.r#type == "artist").collect();
            if !similar.is_empty() {
                self.carousel(ui, dims, "Fans also like", similar.into_iter(), si, true);
            }
        }
        ui.add_space(crate::gfx::MINI_GUTTER);
        if let Some((ch, on)) = sub {
            self.data.subscribe(ui.ctx(), artist_id, &ch, on);
        } else if open {
            self.open_artist(artist_id);
        }
    }

    /// "You've played this N times" for the page's tracks, from the play log (loaded on first use).
    fn play_count(&mut self, ui: &mut egui::Ui, (l, w, full): (f32, f32, f32), tracks: &[Track]) {
        let d = self.data.clone();
        d.history.ensure(ui.ctx(), || Ok(crate::data::Log::load(crate::backend::get("/history/plays")?)));
        let g = d.history.lock();
        let State::Ready(log) = &*g else { return };
        let ids: std::collections::HashSet<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
        let n = log.0.iter().filter(|p| ids.contains(p.track.id.as_str())).count();
        if n == 0 {
            return;
        }
        let (_, r) = ui.allocate_space(vec2(full, 40.));
        let what = if tracks.len() == 1 { "this song" } else { "songs from this album" };
        let text = format!("You've played {what} {n} time{}", if n == 1 { "" } else { "s" });
        trunc(ui.painter(), pos2(l + 8., r.center().y + 8.), w - 16., &text, font(13.), self.t.tm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_searches_and_sorts() {
        let track = |title: &str, artist: &str| Track { title: title.into(), artists: vec![artist.into()], ..Default::default() };
        let t = [track("Bravo", "Zed"), track("alpha", "Zed"), track("Charlie", "Yan")];
        assert_eq!(view(&t, "", None), [0, 1, 2]);
        assert_eq!(view(&t, "ZED", Some((1, true))), [1, 0]);
        assert_eq!(view(&t, "zed bra", None), [0]);
        assert!(view(&t, "nope", None).is_empty());
    }

    #[test]
    fn disc_breaks_only_for_multi_disc() {
        let t = |d: Option<u32>| Track { disc: d, ..Default::default() };
        assert!(disc_breaks(&[t(Some(1)), t(Some(1))]).is_empty());
        assert!(disc_breaks(&[t(None), t(None)]).is_empty());
        assert_eq!(disc_breaks(&[t(Some(1)), t(Some(1)), t(Some(2)), t(Some(2))]), [0, 2]);
    }
}

/// The colour a source's slice of the storage bar and its legend dot wear.
fn source_colour(src: &str, i: usize, t: &crate::theme::Theme) -> Color32 {
    match src {
        "youtube" | "yt" => Color32::from_rgb(255, 59, 59),
        "spotify" => Color32::from_rgb(30, 215, 96),
        "soundcloud" => Color32::from_rgb(255, 122, 26),
        "jellyfin" | "navidrome" => Color32::from_rgb(74, 168, 255),
        _ => [t.ax, t.tm][i % 2],
    }
}

/// The small "downloaded" mark beside a song's artist: an accent disc with a down arrow. Returns the width it took.
fn downloaded_badge(ui: &egui::Ui, t: &crate::theme::Theme, c: egui::Pos2) -> f32 {
    let p = ui.painter();
    p.circle_filled(c, 7., t.ax);
    let s = egui::Stroke::new(1.6, t.on_ax);
    p.line_segment([c + vec2(0., -3.), c + vec2(0., 2.8)], s);
    p.add(egui::Shape::line(vec![c + vec2(-2.6, 0.2), c + vec2(0., 3.), c + vec2(2.6, 0.2)], s));
    20.
}
