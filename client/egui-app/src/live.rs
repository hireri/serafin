//! Pages backed by the daemon: home feed, album/artist/playlist detail and the account settings.

use crate::gfx::Hold as _;
use crate::gfx::Calm;
use crate::app::{App, Route};
use crate::backend;
use crate::data::{Credit, Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use crate::page::{page_x, Look, HERO_MIN};
use eframe::egui::{self, pos2, Image, vec2, Align2, Color32, Rect, ScrollArea};
use std::sync::{Arc, Weak};

/// Seconds a carousel arrow takes to slide the row.
const CAR_SLIDE: f64 = 0.45;
pub const CHIPS: [(&str, &str); 5] = [("All", ""), ("Songs", "song"), ("Albums", "album"), ("Playlists", "playlist"), ("Artists", "artist")];
const SEARCH_CHIPS: [&str; 7] = ["All", "Songs", "Videos", "Albums", "Artists", "Playlists", "Podcasts"];

/// The search chips on offer, as indices into `SEARCH_CHIPS` (the phone's list has the same order): "Music only" drops two.
pub(crate) fn search_kinds() -> Vec<usize> {
    let music = crate::data::music_only();
    (0..SEARCH_CHIPS.len()).filter(|&i| !(music && matches!(SEARCH_CHIPS[i], "Videos" | "Podcasts"))).collect()
}

/// Adds the later pages' rows to the first page's, skipping repeats.
fn append<T, K: std::hash::Hash + Eq>(list: &mut Result<Vec<T>, String>, extra: impl Iterator<Item = T>, key: impl Fn(&T) -> K) {
    let Ok(v) = list else { return };
    let mut seen: std::collections::HashSet<K> = v.iter().map(&key).collect();
    v.extend(extra.filter(|x| seen.insert(key(x))));
}
const TOP_W: f32 = 340.;
const TOP_H: f32 = 196.;
const STRIP_H: f32 = 72.;

/// Detail endpoint and route an item opens; `None` for songs.
pub fn target(it: &Item) -> Option<(&'static str, Route)> {
    // Local artists and albums have no daemon page; `open_item` and `play_item` handle them.
    if it.source.as_deref() == Some(crate::local::SOURCE) {
        return None;
    }
    Some(match it.r#type.as_str() {
        "album" => ("albums", Route::Album),
        "playlist" => ("playlists", Route::Album),
        "artist" => ("artists", Route::Artist),
        "spotify" => ("spotify", Route::Album),
        _ => return None,
    })
}

/// The Liked songs playlist (`LM`) or a source's favourites (`<source>:favorites`).
pub fn is_liked_list(id: &str) -> bool {
    id == "LM" || id.ends_with(":favorites")
}

/// The icon on the cover of the Liked songs / favourites and Offline listening playlists, which have no picture of their own.
pub fn list_badge(id: &str) -> Option<&'static str> {
    if is_liked_list(id) {
        Some(LIKED_COVER)
    } else {
        (id == crate::library::OFFLINE).then_some(OFFLINE_COVER)
    }
}

/// Columns and card width for a grid across `w` pixels whose cards are at least `min` wide, `gap` apart.
pub fn grid(w: f32, min: f32, gap: f32) -> (usize, f32) {
    let cols = (((w + gap) / (min + gap)) as usize).max(1);
    (cols, (w - gap * (cols - 1) as f32) / cols as f32)
}

/// A video's thumbnail is 16:9: its cards keep the height of a square cover and grow wider instead.
const WIDE: f32 = 16. / 9.;

pub(crate) fn art_size(it: &Item, h: f32) -> egui::Vec2 {
    vec2(if is_wide(it.thumbnail.as_deref()) { (h * WIDE).round() } else { h }, h)
}

pub(crate) fn is_wide_item(it: &Item) -> bool {
    is_wide(it.thumbnail.as_deref())
}

/// Video frames come from ytimg's `/vi/`; the `video` flag is not set on every shelf's items, so the picture decides.
fn is_wide(url: Option<&str>) -> bool {
    !crate::gfx::CROP_VIDEOS.load(std::sync::atomic::Ordering::Relaxed) && url.is_some_and(|u| u.contains("ytimg.com/vi/"))
}

/// Rows of cards flowing left to right across `w`: `(item index, x offset, card width)`. A wide card is `cw` tall like the rest.
fn flow(items: &[&Item], w: f32, cw: f32, gap: f32) -> Vec<Vec<(usize, f32, f32)>> {
    let mut rows: Vec<Vec<(usize, f32, f32)>> = vec![];
    let mut x = 0.;
    for (i, it) in items.iter().enumerate() {
        let c = art_size(it, cw - 16.).x + 16.;
        if rows.is_empty() || x > 0. && x + c > w + 0.5 {
            rows.push(vec![]);
            x = 0.;
        }
        rows.last_mut().unwrap().push((i, x, c));
        x += c + gap;
    }
    rows
}

impl App {
    pub fn note(&self, ui: &egui::Ui, card: Rect, top: f32, text: &str) {
        trunc(ui.painter(), pos2(card.min.x + page_x(), top + 20.), card.width() - 2. * page_x(), text, font(13.), self.t.tf);
    }

    /// Thumbnail from a URL (loaded and cached by egui), over a placeholder fill.
    pub fn thumb(&self, ui: &egui::Ui, url: Option<&str>, rect: Rect, r: f32) {
        self.thumb_g(ui, url, rect, r, false);
    }

    /// [`thumb`](Self::thumb), in greyscale when `gray` (an item whose source is off).
    pub fn thumb_g(&self, ui: &egui::Ui, url: Option<&str>, rect: Rect, r: f32, gray: bool) {
        self.thumb_l(ui, url, rect, r, gray, None);
    }

    /// [`thumb_g`](Self::thumb_g); `badge` marks a playlist with a cover of its own (see [`list_badge`]): a gradient with that icon.
    pub fn thumb_l(&self, ui: &egui::Ui, url: Option<&str>, rect: Rect, r: f32, gray: bool, badge: Option<&'static str>) {
        let side = rect.width().min(rect.height());
        // A radio's cover has a plainer drawing for list rows.
        let small = url.filter(|u| side <= 64. && u.starts_with("file://")).and_then(crate::radio_cover::small_of);
        let url = small.as_deref().or(url);
        if let Some(cover) = badge {
            let (from, to, at) = self.theme_anim;
            let k = ((ui.ctx().input(|i| i.time) - at) / 0.5).clamp(0., 1.) as f32;
            // Blends from the colours it left to the ones it is going to, in step with the rest of the theme blend.
            crate::gfx::paint_list_cover(ui, &from, &to, k * k * (3. - 2. * k), cover, rect, rad(r));
            crate::gfx::glint(ui, rect, rad(r), Color32::WHITE);
            let fg = self.t.on_ax;
            let s = side / 256.;
            // One rendering for every size: the cover grows and shrinks on its way in and out of its page.
            let base = 200. / ui.ctx().pixels_per_point();
            let icon = |uri, at, size: f32| icon_scaled(ui, uri, at, base, size / base, fg);
            if cover == LIKED_COVER {
                icon(icon!("starf"), rect.center(), side * 0.5);
            } else if side >= 96. {
                // The title only where it can be read; small slots keep just the broken link.
                let o = rect.min;
                icon(icon!("linkbrk"), o + vec2(45., 58.) * s, 50. * s);
                for (y, line) in [(39., "Offline"), (77., "Music")] {
                    ui.painter().text(o + vec2(80., y) * s, Align2::LEFT_CENTER, line, font_w(34. * s, Weight::Bold), fg);
                }
            } else {
                icon(icon!("linkbrk"), rect.min + vec2(0.27, 0.28) * side, side * 0.36);
            }
        } else {
            return crate::gfx::paint_slot(ui, url, rect, rad(r), gray);
        }
        if let Some(u) = url {
            if gray { paint_cover_gray(ui, u, rect, rad(r), Color32::WHITE) } else { paint_cover(ui, u, rect, rad(r), Color32::WHITE) }
        }
    }

    /// Round profile picture; the name's initial on the accent colour while there is none (or it is still loading).
    pub fn avatar(&self, ui: &egui::Ui, url: Option<&str>, c: egui::Pos2, r: f32, name: Option<&str>) {
        let p = ui.painter();
        p.circle_filled(c, r, self.t.axc);
        // Serafin itself, as the author of its radios.
        if url == Some(icon!("serafin")) {
            return icon(ui, icon!("serafin"), c, r * 1.5, self.t.ax);
        }
        let size = vec2(r * 2., r * 2.);
        // Not under a picture that is there: it would show through one that is fading.
        if url.is_none_or(|u| cover_shown(ui.ctx(), u, size) < 1.) {
            p.text(c, Align2::CENTER_CENTER, name.and_then(|n| n.chars().next()).unwrap_or('?').to_uppercase().to_string(), font_w(r * 0.75, Weight::Semi), self.t.tx);
        }
        if let Some(u) = url {
            paint_cover(ui, u, Rect::from_center_size(c, size), rad(r), Color32::WHITE);
        }
    }

    /// Opens an item's page: albums, playlists and artists their own, a song the album it sits on (or its single).
    pub(crate) fn open_item(&mut self, _ctx: &egui::Context, it: &Item) {
        if it.r#type == "song" {
            return self.open_song(it.track());
        }
        if it.source.as_deref() == Some(crate::local::SOURCE) {
            let kind = if it.r#type == "artist" { "local-artist" } else { "local-album" };
            return self.open(Route::Local, Some((kind, it.id.clone())));
        }
        let Some((kind, route)) = target(it) else { return };
        self.peek = Some(it.clone());
        self.open(route, Some((kind, it.id.clone())));
    }

    /// Plays an item. A song plays from itself through the song items of `queue` (the shelf it is in); the rest play once their page has loaded.
    pub fn play_item(&mut self, ctx: &egui::Context, it: &Item, queue: &[&Item]) {
        if it.r#type == "song" {
            let mut songs: Vec<Track> = queue.iter().filter(|i| i.r#type == "song").map(|i| i.track()).collect();
            if songs.is_empty() {
                songs.push(it.track());
            }
            let start = songs.iter().position(|t| t.id == it.id).unwrap_or(0);
            let here = self.origin_here(ctx);
            return self.pl.play_tracks(ctx, &songs, start, false, here);
        }
        if it.source.as_deref() == Some(crate::local::SOURCE) {
            return crate::local::index().play_all(ctx, &mut self.pl, it);
        }
        if let Some((kind, _)) = target(it) {
            self.touch_lib(&it.id);
            self.data.detail(ctx, kind, &it.id);
            self.want_play = Some((kind, it.id.clone()));
        }
    }

    /// Starts dealing songs from every source included in the shuffle; `resolve_play` plays the first batch as it comes and
    /// keeps the queue stocked from then on.
    pub(crate) fn shuffle_library(&mut self, ctx: &egui::Context) {
        if self.lib_shuffle.is_some() {
            return;
        }
        let (servers, gathered) = self.sources.shuffle_pools();
        let local = self.opts.shuffle_local.then(|| crate::local::list().to_vec());
        let rx = crate::shuffle::start(ctx, servers, gathered, local);
        self.lib_shuffle = Some((self.pl.starts, false, rx));
        crate::toast::info("Gathering your library…");
    }

    /// Round play button centred on `at` that eases in (fade + 6px rise) while the pointer is over `cell`; true when clicked.
    /// Cards open on click, this plays.
    pub fn play_badge(&self, ui: &egui::Ui, cell: Rect, at: egui::Pos2, size: f32, key: impl std::hash::Hash + std::fmt::Debug) -> bool {
        let over = ui.rect_contains_pointer(cell);
        let a = ui.ctx().calm_bool_ease(ui.scope_id().with(("play-badge-a", &key)), over, 0.16, crate::gfx::ease_out);
        if a <= 0. {
            return false;
        }
        let t = self.t;
        let at = at + vec2(0., (1. - a) * 6.);
        let b = Rect::from_center_size(at, vec2(size, size));
        let r = ui.interact(b, ui.scope_id().with(("play-badge", key)), egui::Sense::click());
        let fill = if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.8) } else if r.hovered() { t.ax } else { t.ax.gamma_multiply(0.94) };
        // Hovering the button itself grows it a touch; the triangle is nudged right so it looks optically centred.
        let grow = if r.hovered() { 1.06 } else { 1. };
        let size = size * grow;
        shadow(ui.painter(), Rect::from_center_size(at, vec2(size, size)), size / 2., 4, 12, (70. * a) as u8);
        ui.painter().circle_filled(at, size / 2., fill.gamma_multiply(a));
        // The glyph fills under half of its icon box and sits right of it, so the box is big and nudged left.
        icon(ui, icon!("play"), at - vec2(size * 0.02, 0.), size * 0.8, t.on_ax.gamma_multiply(a));
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        over && r.clicked()
    }

    /// Right-click on a card opens its context menu; a song card's menu acts on the song.
    pub(crate) fn card_menu(&mut self, r: &egui::Response, cell: Rect, it: &Item) {
        if (r.menu_click() || r.menu_hold()) && it.source.as_deref() != Some(crate::local::SOURCE) {
            let target = if it.r#type == "song" { Target::Track(it.track()) } else { Target::Item(it.clone()) };
            if r.menu_hold() {
                crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Heavy);
            }
            self.ctx_menu = Some((r.interact_pointer_pos().unwrap_or(cell.center()), target));
        }
    }

    /// Hovering a card starts loading the page it opens.
    fn prefetch(&self, ctx: &egui::Context, it: &Item) {
        if let Some((kind, _)) = target(it) {
            self.data.detail(ctx, kind, &it.id);
        } else if it.r#type == "song" && matches!(it.source.as_deref(), None | Some("yt" | "youtube")) {
            let album = it.album_id.clone().or_else(|| self.data.song_info(ctx, &it.id).ready()?.album_id.clone());
            if let Some(id) = album {
                self.data.detail(ctx, "albums", &id);
            }
        }
    }

    /// `badge`: the list this card is in mixes sources, so the card names its own.
    fn item_card(&mut self, ui: &mut egui::Ui, cell: Rect, it: &Item, queue: &[&Item], key: (usize, usize), badge: bool) {
        let t = self.t;
        let r = tonal(ui, &t, ("card", key), cell, 10., None);
        if r.hovered() {
            self.prefetch(ui.ctx(), it);
        }
        if r.clicked() {
            self.open_item(ui.ctx(), it);
        }
        let art = Rect::from_min_size(cell.min + vec2(8., 8.), vec2(cell.width() - 16., cell.height() - 56.));
        let ar = if it.r#type == "artist" { art.width() / 2. } else { 10. };
        if !self.card_lift(ui, &r, cell, it, art, rad(ar), 0., |s| s.thumb = true) {
            self.thumb(ui, it.thumbnail.as_deref(), art, ar);
        }
        if self.play_badge(ui, cell, pos2(art.max.x - 10. - 24., art.max.y - 10. - 24.), 48., ("card-play", key)) {
            self.play_item(ui.ctx(), it, queue);
        }
        let dx = self.source_mark_if(ui, (badge || it.unavailable).then_some(it.src()), it.unavailable, art.min.x, art.max.y + 33., t.tm);
        let p = ui.painter();
        title_trunc(ui, p, pos2(art.min.x, art.max.y + 16.), art.width(), &it.title, font_w(13., Weight::Medium), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
        trunc(p, pos2(art.min.x + dx, art.max.y + 33.), art.width() - dx, it.sub(), font(12.), t.tm);
    }

    /// One titled, horizontally scrolling row of cards; arrows and edge fades show when more cards are off-screen.
    /// `more` adds a "Show all" button that opens the shelf as a wrapped page. On the Search page it only returns true,
    /// since the type's own chip is the full list there.
    pub(crate) fn carousel<'a>(&mut self, ui: &mut egui::Ui, dims: (f32, f32, f32), title: &str, items: impl Iterator<Item = &'a Item>, si: usize, more: bool) -> bool {
        self.carousel_from(ui, dims, title, None, items, si, more)
    }

    /// `carousel` whose title is preceded by the logo of the shelf's `src` (when 2+ sources are enabled).
    #[allow(clippy::too_many_arguments)]
    fn carousel_from<'a>(&mut self, ui: &mut egui::Ui, (l, w, full): (f32, f32, f32), title: &str, src: Option<&str>, items: impl Iterator<Item = &'a Item>, si: usize, more: bool) -> bool {
        let t = self.t;
        let mut chip_asked = false;
        let all: Vec<&Item> = items.collect();
        // A mixed shelf badges its cards; otherwise the shelf names its source once, on its title (detail pages say it in their hero).
        let badge = src.is_none() && crate::sources::mixed(all.iter().map(|i| i.src()));
        let one = src.or_else(|| all.first().map(|i| i.src())).filter(|_| !badge && !matches!(self.route, Route::Album | Route::Artist));
        // fixed card width: a narrower window clips cards instead of resizing them
        let cw = 160.;
        let cols = (((w + self.gap()) / (cw + self.gap())) as usize).max(1);
        let gap = self.gap();
        // Each card's x offset and width; a video's is wider.
        let mut end = 0.;
        let pos: Vec<(f32, f32)> = all.iter().map(|it| { let c = art_size(it, cw - 16.).x + 16.; let x = end; end += c + gap; (x, c) }).collect();
        let total = (end - gap).max(0.);
        let max_off = (total - w).max(0.);
        let id = ui.scope_id().with(("carousel", title));
        let off: f32 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0.);
        // Arrow slide (from, to, start time). Clicks while it runs extend its target, so repeated clicks keep moving forward.
        let aid = id.with("slide");
        let now = ui.ctx().input(|i| i.time);
        let mut slide = ui.ctx().data(|d| d.get_temp::<(f32, f32, f64)>(aid)).unwrap_or((0., 0., f64::NEG_INFINITY));
        let k = ((now - slide.2) / CAR_SLIDE) as f32;
        // A wheel or trackpad swipe over the row takes over from the slide.
        if k < 1. && ui.input(|i| i.smooth_scroll_delta.x != 0.) {
            slide.2 = f64::NEG_INFINITY;
        }
        let k = ((now - slide.2) / CAR_SLIDE) as f32;
        let sliding = k < 1.;
        let shown = if sliding { egui::lerp(slide.0..=slide.1, ease_out_soft(k)) } else { off };
        let base = if sliding { slide.1 } else { off };

        let (_, hd) = ui.allocate_space(vec2(full, 44.));
        let (p, cy, head) = (ui.painter().clone(), hd.center().y + 6., crate::gfx::mark(ui));
        let mut rx = l + w - 8.;
        let mut go = None;
        if max_off > 0. {
            for (dir, ic, can) in [(1., icon!("fwd"), base < max_off - 1.), (-1., icon!("back"), base > 1.)] {
                if icon_button(ui, &t, ("car-arrow", title, dir as i32), pos2(rx - 16., cy), 32., ic, 18., if can { t.tx } else { t.tf }).clicked() && can {
                    go = Some(dir);
                }
                rx -= 36.;
            }
        }
        if more && all.len() > cols {
            let f = font_w(13., Weight::Semi);
            let bw = text_w(&p, "Show all", f.clone()) + 16.;
            let b = Rect::from_center_size(pos2(rx - bw / 2., cy), vec2(bw, 28.));
            let r = press(ui, ("show-all", title), b);
            p.text(b.center(), Align2::CENTER_CENTER, "Show all", f, if r.hovered() { t.tx } else { t.tm });
            if r.clicked() && self.route == Route::Search {
                chip_asked = true;
            } else if r.clicked() {
                let sub = match src.or_else(|| all.first().map(|i| i.src())).filter(|_| !badge && self.route == Route::Home) {
                    Some(id) => format!("From {}", self.sources.name(id)),
                    None => String::new(),
                };
                self.shelf = Some((title.to_string(), sub, all.iter().map(|i| (*i).clone()).collect()));
                self.open(Route::Shelf, Some(("shelf", title.to_string())));
            }
            rx -= bw + 4.;
        }
        let dx = self.source_mark(ui, one, l + 8., cy, t.tm);
        trunc(&p, pos2(l + 8. + dx, cy), (rx - l - 16. - dx).max(0.), title, font_w(17., Weight::Bold), t.tx);
        crate::onboarding::settle(ui, head, hd);

        let (_, row) = ui.allocate_space(vec2(full, cw + 8. + 40.));
        let view = Rect::from_min_size(pos2(l, row.min.y), vec2(w, row.height()));
        let mut rui = App::region(ui, view);
        if let Some(dir) = go {
            let at = pos.iter().position(|p| p.0 >= base - 1.).unwrap_or(pos.len().saturating_sub(1));
            let to = pos.get((at as f32 + dir * cols.saturating_sub(1).max(1) as f32).clamp(0., pos.len().saturating_sub(1) as f32) as usize).map_or(0., |p| p.0).clamp(0., max_off);
            slide = (shown, to, now);
            ui.ctx().data_mut(|d| d.insert_temp(aid, slide));
        }
        let sliding = sliding || go.is_some();
        let mut area = ScrollArea::horizontal().id_salt(id).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if sliding {
            area = area.horizontal_scroll_offset(shown);
            ui.ctx().request_repaint();
        }
        let start = crate::gfx::mark(&rui).0;
        let out = area.show(&mut rui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (_, r) = ui.allocate_space(vec2(total.max(w), view.height()));
            let vis = ui.clip_rect();
            for (c, &it) in all.iter().enumerate() {
                let cell = Rect::from_min_size(pos2(r.min.x + pos[c].0, r.min.y), vec2(pos[c].1, cw + 40.));
                if cell.intersects(vis) {
                    let from = crate::gfx::mark(ui);
                    self.item_card(ui, cell, it, &all, (si, c), badge);
                    crate::onboarding::settle(ui, from, cell);
                }
            }
        });
        let off = out.state.clamped_offset().x;
        ui.ctx().data_mut(|d| d.insert_temp(id, off));
        let (left, right) = (ui.ctx().calm_bool(id.with("fade-l"), off > 1., 0.15), ui.ctx().calm_bool(id.with("fade-r"), off < max_off - 1., 0.15));
        let bg = self.page_bg();
        if App::lit_glass(ui.ctx()) {
            crate::gfx::fade_content(&rui, start, view, [0., 0., 48., 48.], [0., 0., left, right]);
            return chip_asked;
        }
        if left > 0. {
            // The fades run a pixel past the row: at a fractional edge the clip keeps a last column of the card, which would show as a line.
            fade_h(&p, Rect::from_min_size(view.min - vec2(1., 0.), vec2(49., view.height())), bg, left, false);
        }
        if right > 0. {
            fade_h(&p, Rect::from_min_max(pos2(view.max.x - 48., view.min.y), view.max + vec2(1., 0.)), bg, right, true);
        }
        chip_asked
    }

    /// Every item of a shelf in a wrapped grid, virtualised by row.
    pub fn wall(&mut self, ui: &mut egui::Ui, card: Rect, top: f32, items: &[&Item], salt: &str) {
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
        let (_, cw) = grid(w, 160., self.gap());
        let rh = cw + 48.;
        let flow = flow(items, w, cw, self.gap());
        let rows = flow.len();
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        let area = Rect::from_min_max(pos2(card.min.x, top), card.max);
        let mut lui = App::region(ui, area);
        let out = ScrollArea::vertical().id_salt(("wall", salt)).auto_shrink(false).show_viewport(&mut lui, |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (first, last) = (((vp.min.y / rh) as usize).min(rows), (((vp.max.y / rh).ceil() as usize) + 1).min(rows));
            // A row of covers either side is loaded ahead of being scrolled to.
            for r in [first.checked_sub(1), (last < rows).then_some(last)].into_iter().flatten() {
                for &(i, _, c) in &flow[r] {
                    if let Some(u) = &items[i].thumbnail {
                        crate::gfx::preload_cover(ui.ctx(), u, vec2(c - 16., cw - 16.));
                    }
                }
            }
            ui.add_space(first as f32 * rh);
            for r in first..last {
                let (_, row) = ui.allocate_space(vec2(area.width(), rh));
                for &(i, x, c) in &flow[r] {
                    let cell = Rect::from_min_size(pos2(l + x, row.min.y), vec2(c, cw + 40.));
                    self.item_card(ui, cell, items[i], items, (0, i), badge);
                }
            }
            ui.add_space((rows - last) as f32 * rh + crate::gfx::MINI_GUTTER);
        });
        scroll_fades(&lui, &out, self.page_bg());
    }

    /// A home shelf listed in full, honouring the home page's type chip.
    pub fn shelf_page(&mut self, ui: &mut egui::Ui, card: Rect, top: f32) {
        let Some((_, title)) = self.sel.clone() else { return };
        if let Some((_, _, items)) = self.shelf.clone().filter(|s| s.0 == title) {
            let items: Vec<&Item> = items.iter().collect();
            return self.wall(ui, card, top, &items, "shelf");
        }
        let d = self.data.clone();
        let g = d.home.lock().clone();
        let State::Ready(secs) = &g else { return self.wall_skeleton(ui, card, top) };
        let kind = CHIPS[self.home_chip].1;
        let items: Vec<&Item> = secs.iter().filter(|s| s.title == title).flat_map(|s| &s.items).filter(|i| kind.is_empty() || i.r#type == kind).collect();
        self.wall(ui, card, top, &items, "shelf");
    }

    /// An artist's page under its header: top songs beside the latest release, what you have played of them, then a shelf
    /// per section. Returns the scroll offset.
    pub fn sections(&mut self, ui: &mut egui::Ui, card: Rect, name: &str, secs: &[Section]) -> f32 {
        let dims = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16., card.width());
        let mut lui = App::region(ui, card);
        let sa = ScrollArea::vertical().id_salt(("sections", &self.sel)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let sa = match crate::gfx::page_bar_set(&lui) {
            Some(o) => sa.vertical_scroll_offset(o),
            None => sa,
        };
        let hero_h = self.hero_box(ui.ctx(), card).0;
        let inset = self.page_top_inset();
        let artist = self.route == Route::Artist;
        let top = secs.iter().position(|s| artist && matches!(s.title.as_str(), "Top songs" | "Songs") && s.items.iter().all(|i| i.r#type == "song"));
        let out = sa.show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            ui.add_space(hero_h + 18.);
            if let Some(i) = top {
                self.top_songs(ui, dims, &secs[i].items, latest_release(secs));
            }
            if artist {
                self.you_and(ui, dims, name);
            }
            for (si, s) in secs.iter().enumerate().filter(|(si, _)| Some(*si) != top) {
                self.carousel_from(ui, dims, &s.title, s.source.as_deref(), s.items.iter(), si, true);
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
        });
        self.page_scroll_fades(&lui, &out);
        let off = out.state.clamped_offset().y;
        crate::gfx::page_bar(&lui, out.id, &out, card.min.y + (hero_h - off).max(inset + HERO_MIN), self.t.tf);
        off
    }

    /// A shelf's title row; `x` is where the title starts.
    fn shelf_head(&self, ui: &mut egui::Ui, x: f32, w: f32, full: f32, title: &str) -> Rect {
        let (_, hd) = ui.allocate_space(vec2(full, 44.));
        trunc(ui.painter(), pos2(x, hd.center().y + 6.), w, title, font_w(17., Weight::Bold), self.t.tx);
        hd
    }

    /// An artist's Top songs as a list, with their latest release beside it, or below where there is no room.
    fn top_songs(&mut self, ui: &mut egui::Ui, (l, w, full): (f32, f32, f32), items: &[Item], latest: Option<(&Item, String)>) {
        let t = self.t;
        let tracks: Vec<Track> = items.iter().map(Item::track).collect();
        let shown = tracks.len().min(5);
        let (x, cw) = (l + 8., w - 16.);
        let pic = (cw * 0.27).clamp(190., 300.);
        let side = latest.is_some() && cw >= 620.;
        let lw = if side { cw - pic - (cw * 0.05).clamp(28., 64.) } else { cw };
        let hd = self.shelf_head(ui, x, lw, full, "Top songs");
        let rh = if self.opts.compact { 34. } else { crate::page::ROW_H };
        let look = Look { cover_w: 0., open: false, album: false };
        let rows_h = shown as f32 * rh;
        let (_, r) = ui.allocate_space(vec2(full, if side { rows_h.max(pic + 58.) } else { rows_h }));
        let mut rui = App::region(ui, Rect::from_min_size(pos2(x - 10., r.min.y), vec2(lw + 32., rows_h)));
        rui.spacing_mut().item_spacing = vec2(0., 0.);
        let acts = self.track_rows(&mut rui, "top-songs", &tracks, 0..shown, (x - 10., x + lw + 10.), rh, look);
        self.apply_acts(ui, &tracks, acts, look);
        ui.add_space(16.);
        let Some((it, line)) = latest else { return };
        let art = if side {
            let x = x + cw - pic;
            trunc(ui.painter(), pos2(x, hd.center().y + 6.), pic, "Latest release", font_w(17., Weight::Bold), t.tx);
            Rect::from_min_size(pos2(x, r.min.y + 4.), vec2(pic, pic))
        } else {
            self.shelf_head(ui, x, cw, full, "Latest release");
            let (_, r) = ui.allocate_space(vec2(full, 104. + 20.));
            Rect::from_min_size(pos2(x, r.min.y + 4.), vec2(104., 104.))
        };
        let text = if side { pos2(art.min.x, art.max.y + 20.) } else { pos2(art.max.x + 18., art.center().y - 10.) };
        let tw = if side { pic } else { x + cw - text.x };
        let cell = art.union(Rect::from_min_size(text - vec2(0., 10.), vec2(if side { pic } else { tw.min(260.) }, 40.)));
        let hit = press(ui, "latest", cell);
        self.thumb(ui, it.thumbnail.as_deref(), art, 12.);
        title_trunc(ui, ui.painter(), text, tw, &it.title, font_w(15., Weight::Semi), t.tx, None);
        trunc(ui.painter(), text + vec2(0., 20.), tw, &line, font(14.), t.tm);
        if self.play_badge(ui, art, art.max - vec2(34., 34.), 48., "latest-play") {
            self.play_item(ui.ctx(), it, &[it]);
        } else if hit.clicked() {
            self.open_item(ui.ctx(), it);
        }
        self.card_menu(&hit, cell, it);
    }

    /// What the play log says about you and the artist `name`; worked out again only when the log has grown.
    pub(crate) fn you(&self, ctx: &egui::Context, name: &str) -> Option<std::sync::Arc<crate::data::You>> {
        self.data.ensure_history(ctx);
        let g = self.data.history.lock();
        let State::Ready(log) = &*g else { return None };
        let key = egui::Id::unique(("you", name));
        if let Some((n, v)) = ctx.data(|d| d.get_temp::<(usize, Option<std::sync::Arc<crate::data::You>>)>(key)) {
            if n == log.0.len() {
                return v;
            }
        }
        let v = log.with_artist(name).map(std::sync::Arc::new);
        ctx.data_mut(|d| d.insert_temp(key, (log.0.len(), v.clone())));
        v
    }

    /// "You and {artist}": the song you play most, your liked songs, how much you have listened, and where they rank. Nothing
    /// for an artist you have neither played nor liked.
    fn you_and(&mut self, ui: &mut egui::Ui, (l, w, full): (f32, f32, f32), name: &str) {
        let Some(("artists", id)) = self.sel.clone() else { return };
        let (you, liked) = (self.you(ui.ctx(), name), self.liked_by(ui.ctx(), &id));
        if you.is_none() && liked.is_empty() {
            return;
        }
        let t = self.t;
        let (x, cw) = (l + 8., w - 16.);
        let pic = self.data.detail(ui.ctx(), "artists", &id).ready().and_then(|d| d.item.thumbnail.clone());
        // (key, picture, round, title, line)
        let mut cells: Vec<(&str, Option<String>, bool, String, String)> = vec![];
        if let Some(y) = &you {
            cells.push(("song", y.top.thumbnail.clone(), false, y.top.title.clone(), format!("Your most played, {}", times(y.top_plays))));
        }
        if !liked.is_empty() {
            cells.push(("liked", pic, true, format!("{} liked song{}", liked.len(), if liked.len() == 1 { "" } else { "s" }), "From your library".into()));
        }
        if let Some(y) = &you {
            cells.push(("", None, false, format!("{} play{}", y.plays, if y.plays == 1 { "" } else { "s" }), y.time_since()));
            cells.push(("", None, false, y.rank(), "Among your artists".into()));
        }
        self.shelf_head(ui, x, cw, full, &format!("You and {name}"));
        const H: f32 = 64.;
        const GAP: f32 = 28.;
        let cols = (((cw + GAP) / (210. + GAP)) as usize).clamp(1, cells.len());
        // Four cells go in one line or two even ones, never three and a straggler.
        let cols = if cells.len() == 4 && cols == 3 { 2 } else { cols };
        let cell_w = (cw - GAP * (cols - 1) as f32) / cols as f32;
        let (_, r) = ui.allocate_space(vec2(full, cells.len().div_ceil(cols) as f32 * (H + 6.) + 10.));
        for (i, (key, pic, round, title, line)) in cells.into_iter().enumerate() {
            let c = Rect::from_min_size(pos2(x + (i % cols) as f32 * (cell_w + GAP), r.min.y + (i / cols) as f32 * (H + 6.)), vec2(cell_w, H));
            let mut tx = c.min.x;
            if !key.is_empty() {
                let hit = tonal(ui, &t, ("you", key), c.expand2(vec2(10., 0.)), 12., None);
                let art = Rect::from_min_size(pos2(c.min.x, c.center().y - 24.), vec2(48., 48.));
                self.thumb(ui, pic.as_deref(), art, if round { 24. } else { 8. });
                tx = art.max.x + 14.;
                if hit.clicked() && key == "song" {
                    if let Some(y) = &you {
                        let here = self.origin_here(ui.ctx());
                        self.pl.play_tracks(ui.ctx(), std::slice::from_ref(&y.top), 0, false, here);
                    }
                } else if hit.clicked() {
                    self.open(Route::LibraryTracks, Some(("library", id.clone())));
                }
            }
            trunc(ui.painter(), pos2(tx, c.center().y - 10.), c.max.x - tx, &title, font_w(15., Weight::Semi), t.tx);
            trunc(ui.painter(), pos2(tx, c.center().y + 11.), c.max.x - tx, &line, font(13.), t.tm);
        }
    }

    /// The artist's songs among the user's Liked songs (empty until that page loads).
    fn liked_by(&mut self, ctx: &egui::Context, artist_id: &str) -> Vec<Track> {
        let name = self.data.detail(ctx, "artists", artist_id).ready().map(|d| d.item.title.clone()).unwrap_or_default();
        match self.data.detail(ctx, "playlists", "LM").ready() {
            Some(d) => d.tracks.iter().filter(|t| t.artist_id.as_deref() == Some(artist_id) || t.artists.contains(&name)).cloned().collect(),
            None => vec![],
        }
    }

    /// The user's liked songs by one artist, as a cover track list.
    /// A header, then every song in one table (rows virtualized, as on playlist pages); the full list of Local Music.
    pub fn songs_page(&mut self, ui: &mut egui::Ui, card: Rect, salt: &'static str, title: &str, sub: &str, tracks: &[Track], empty: &str) {
        let t = self.t;
        let p = ui.painter().clone();
        let inset = self.page_top_inset();
        let y0 = card.min.y + inset;
        trunc(&p, pos2(card.min.x + page_x(), y0 + 38.), card.width() - 2. * page_x(), title, font_w(26., Weight::Bold), t.tx);
        trunc(&p, pos2(card.min.x + page_x(), y0 + 66.), card.width() - 2. * page_x(), sub, font(13.), t.tm);
        if tracks.is_empty() {
            return self.note(ui, card, y0 + 90., empty);
        }
        let list = Rect::from_min_max(pos2(card.min.x, y0 + 90.), card.max);
        let mut lui = App::region(ui, list);
        let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
        let look = Look { cover_w: self.cover_px(), open: false, album: false };
        let (rh, n) = (self.cover_row_h(), tracks.len());
        let out = ScrollArea::vertical().id_salt(("songs-page", salt)).auto_shrink(false).show_viewport(&mut lui, |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (first, last) = (((vp.min.y / rh) as usize).min(n), (((vp.max.y / rh).ceil() as usize) + 1).min(n));
            ui.add_space(first as f32 * rh);
            let acts = self.track_rows(ui, salt, tracks, first..last, (tl, tr), rh, look);
            ui.add_space((n - last) as f32 * rh + crate::gfx::MINI_GUTTER);
            acts
        });
        scroll_fades(&lui, &out, self.page_bg());
        self.apply_acts(ui, tracks, out.inner, look);
    }

    pub fn library_tracks_page(&mut self, ui: &mut egui::Ui, card: Rect, artist_id: &str) {
        let t = self.t;
        let name = self.data.detail(ui.ctx(), "artists", artist_id).ready().map(|d| d.item.title.clone()).unwrap_or_default();
        let p = ui.painter().clone();
        let inset = self.page_top_inset();
        let y0 = card.min.y + inset;
        trunc(&p, pos2(card.min.x + page_x(), y0 + 38.), card.width() - 2. * page_x(), "From your library", font_w(26., Weight::Bold), t.tx);
        trunc(&p, pos2(card.min.x + page_x(), y0 + 66.), card.width() - 2. * page_x(), &name, font(13.), t.tm);
        let tracks = self.liked_by(ui.ctx(), artist_id);
        if tracks.is_empty() {
            return self.note(ui, card, y0 + 90., "No liked songs by this artist.");
        }
        let list = Rect::from_min_max(pos2(card.min.x, y0 + 90.), card.max);
        let mut lui = App::region(ui, list);
        let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
        let look = Look { cover_w: self.cover_px(), open: false, album: false };
        let out = ScrollArea::vertical().id_salt(("library-tracks", artist_id)).auto_shrink(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let acts = self.track_rows(ui, "library-tracks", &tracks, 0..tracks.len(), (tl, tr), self.cover_row_h(), look);
            self.apply_acts(ui, &tracks, acts, look);
            ui.add_space(crate::gfx::MINI_GUTTER);
        });
        scroll_fades(&lui, &out, self.page_bg());
    }

    /// Compact quick-pick tile: cover flush left, title beside it.
    fn quick_tile(&mut self, ui: &mut egui::Ui, cell: Rect, it: &Item, queue: &[&Item], key: usize) {
        let t = self.t;
        let r = tonal(ui, &t, ("quick", key), cell, 8., Some(t.s2));
        if r.hovered() {
            self.prefetch(ui.ctx(), it);
        }
        if r.clicked() {
            self.open_item(ui.ctx(), it);
        }
        self.card_menu(&r, cell, it);
        let art = Rect::from_min_size(cell.min, art_size(it, cell.height()));
        self.thumb(ui, it.thumbnail.as_deref(), art, 8.);
        trunc(ui.painter(), pos2(art.max.x + 12., cell.center().y), cell.width() - art.width() - 24. - 36., &it.title, font_w(13., Weight::Medium), t.tx);
        if self.play_badge(ui, cell, pos2(cell.max.x - 12. - 16., cell.center().y), 32., ("quick-play", key)) {
            self.play_item(ui.ctx(), it, queue);
        }
    }

    /// Text tabs from `x0`; returns the selected index, which a click changes. `key` keeps two rows on one page apart.
    pub(crate) fn chips(&self, ui: &mut egui::Ui, key: &str, x0: f32, top: f32, labels: &[&str], current: usize) -> usize {
        let t = self.t;
        let (mut sel, mut x) = (current, x0);
        for (i, label) in labels.iter().enumerate() {
            // Measured at its heavier weight, so choosing a tab moves nothing.
            let w = text_w(ui.painter(), label, font_w(14., Weight::Semi));
            let b = Rect::from_min_size(pos2(x, top), vec2(w, 32.));
            let on = current == i;
            let r = press(ui, (key, i), b.expand2(vec2(10., 0.)));
            if r.clicked() {
                sel = i;
            }
            ui.painter().text(b.left_center(), Align2::LEFT_CENTER, label, if on { font_w(14., Weight::Semi) } else { font(14.) }, if on || r.hovered() { t.tx } else { t.tm });
            x += w + 20.;
        }
        sel
    }

    /// Spacing between cards and tiles: roomier in Comfortable, tight in Compact.
    pub(crate) fn gap(&self) -> f32 {
        if self.opts.compact { 8. } else { 14. }
    }

    /// "Good morning" etc. from the local hour.
    pub(crate) fn greeting() -> &'static str {
        use chrono::Timelike;
        match chrono::Local::now().hour() {
            5..=11 => "Good morning",
            12..=16 => "Good afternoon",
            17..=21 => "Good evening",
            _ => "Good night",
        }
    }

    /// Height of `home_head`: greeting row, "From …" line, then the chips with room around them.
    fn home_head_h(&self) -> f32 {
        100. + 32. + if self.opts.compact { 12. } else { 20. }
    }

    /// Greeting row, the sources line and the chips, starting at `y`; returns the y below them. Scrolls with the feed.
    fn home_head(&mut self, ui: &mut egui::Ui, card: Rect, y: f32, user: Option<&backend::User>) -> f32 {
        let t = self.t;
        let x = card.min.x + page_x();
        // The right end is left for the feed's shuffle button.
        let (w, f) = (card.width() - 2. * page_x() - 40., font_w(26., Weight::Bold));
        match user {
            Some(u) => {
                let hi = format!("{},", Self::greeting());
                let hw = text_w(ui.painter(), &hi, f.clone());
                trunc(ui.painter(), pos2(x, y + 38.), w, &hi, f.clone(), t.tx);
                let av = Rect::from_center_size(pos2(x + hw + 12. + 16., y + 38.), vec2(32., 32.));
                self.avatar(ui, u.avatar_url.as_deref(), av.center(), 16., Some(&u.name));
                trunc(ui.painter(), pos2(av.max.x + 10., y + 38.), (w - hw - 12. - 32. - 10.).max(0.), &u.name, f, t.tx);
            }
            None => { trunc(ui.painter(), pos2(x, y + 38.), w, Self::greeting(), f, t.tx); }
        }
        let names = self.sources.names_for("home");
        let from = if names.is_empty() { String::new() } else { format!("From {}", names.join(", ")) };
        trunc(ui.painter(), pos2(x, y + 70.), (card.width() - 2. * page_x()).max(0.), &from, font(13.), t.tm);
        let labels: Vec<&str> = CHIPS.iter().map(|c| c.0).collect();
        self.home_chip = self.chips(ui, "chip", x, y + 100., &labels, self.home_chip);
        y + self.home_head_h()
    }

    /// The source's logo just left of a line of subtext, its name on hover. Returns the width taken (0 unless more than one source is enabled).
    pub fn source_mark(&self, ui: &egui::Ui, src: Option<&str>, x: f32, cy: f32, col: Color32) -> f32 {
        self.source_mark_if(ui, src, false, x, cy, col)
    }

    /// `source_mark`, drawn even with a single source enabled when `force` is set (items from a source that is off).
    pub fn source_mark_if(&self, ui: &egui::Ui, src: Option<&str>, force: bool, x: f32, cy: f32, col: Color32) -> f32 {
        let Some(src) = src.filter(|_| force || self.sources.multi()) else { return 0. };
        source_mark_at(ui, &self.t, src, &self.sources.name(src), x, cy, 12., col)
    }

    /// The blocking fetch behind Home.
    pub fn home_loader(&self) -> impl FnOnce() -> Result<Vec<Section>, String> + Send + 'static {
        let path = if self.opts.home_layout == 1 { "/mix/home?layout=separate" } else { "/mix/home?layout=mixed" };
        crate::data::saved(format!("home-{}", self.opts.home_layout), move || backend::get::<Vec<Section>>(path).map(|mut v| {
            crate::data::clean_sections(&mut v);
            crate::data::clean_home(&mut v);
            v
        }))
    }

    /// Starts the home fetches; returns the account the greeting names.
    pub(crate) fn home_prep(&mut self, ui: &egui::Ui) -> Option<backend::User> {
        let d = self.data.clone();
        d.status.ensure(ui.ctx(), backend::status);
        let pname = crate::profile::name();
        let ppic = crate::profile::picture_uri();
        let user = if !pname.is_empty() || ppic.is_some() {
            Some(backend::User {
                name: if !pname.is_empty() { pname } else { self.user_name().unwrap_or_default() },
                subtitle: None,
                avatar_url: ppic,
            })
        } else {
            // The greeting names the account of the topmost enabled source.
            match self.sources.top() {
                Some(s) if !s.builtin => {
                    // Name and picture come from a connection test, which the daemon forgets on restart and on sign-in.
                    if s.secret_set && s.status == "unchecked" && !self.sources.checking(&s.id) {
                        self.sources.test(ui.ctx(), &s.id);
                    }
                    s.detail.as_deref().and_then(|d| d.strip_prefix("Signed in as ")).map(str::to_string).or(s.username.clone().filter(|_| s.secret_set))
                        .map(|name| backend::User { name, subtitle: None, avatar_url: s.avatar_url.clone() })
                }
                _ => match &*d.status.lock() {
                    State::Ready(s) => s.youtube.user.clone().filter(|_| s.youtube.logged_in),
                    _ => None,
                },
            }
        };
        d.home.ensure_cached(ui.ctx(), &format!("home-{}", self.opts.home_layout), self.home_loader());
        user
    }

    pub fn home_page(&mut self, ui: &mut egui::Ui, card: Rect, top: f32) {
        let user = self.home_prep(ui);
        let d = self.data.clone();
        let g = d.home.lock().clone();
        match &g {
            State::Ready(s) => self.home_feed(ui, card, top, s, user.as_ref()),
            State::Failed(e) => {
                let y = self.home_head(ui, card, top + self.page_top_inset(), user.as_ref());
                self.note(ui, card, y, e)
            }
            _ => {
                let y = self.home_head(ui, card, top + self.page_top_inset(), user.as_ref());
                self.home_skeleton(ui, card, y)
            }
        }
    }

    /// What was playing last, to go on with: the list it is from when that is known (else the song itself), and a line with the
    /// song and what is left of it.
    pub(crate) fn resume(&mut self, ctx: &egui::Context) -> Option<(Item, String)> {
        let song = self.pl.song()?.track();
        let left = (self.pl.dur() - self.pl.pos).max(0.) as u32;
        let left = if left > 0 { format!(", {}:{:02} left", left / 60, left % 60) } else { String::new() };
        if self.lib_items.is_empty() {
            self.sync_library(ctx);
        }
        // The last list played from, but only if this song is on it: songs are also played from search and shelves.
        let list = self.lib_played.first().and_then(|id| self.lib_items.iter().find(|i| i.id == *id && i.kind < 3 && i.off.is_none())).map(|i| (i.item(), i.endpoint()));
        if let Some((it, kind)) = list {
            if let Some(d) = self.data.detail(ctx, kind, &it.id).ready().filter(|d| d.tracks.iter().any(|t| t.id == song.id)) {
                let thumbnail = d.item.thumbnail.clone().or(it.thumbnail);
                return Some((Item { thumbnail, ..it }, format!("{}{left}", song.title)));
            }
        }
        let line = format!("{}{left}", song.artists.join(", "));
        Some((song.item(), line))
    }

    /// Top of Home: what was playing last, large, beside the first shelf as a short list. With nothing to resume the shelf is tiles.
    fn home_top(&mut self, ui: &mut egui::Ui, (l, w, full): (f32, f32, f32), lead: Option<(Item, String)>, items: &[Item]) {
        let t = self.t;
        let all: Vec<&Item> = items.iter().collect();
        let (x, cw) = (l + 8., w - 16.);
        let Some((it, line)) = lead else {
            let cols = (((w + self.gap()) / 240.) as usize).clamp(2, 4);
            let tw = (cw - self.gap() * (cols - 1) as f32) / cols as f32;
            let (_, r) = ui.allocate_space(vec2(full, 56. * 2. + self.gap() + 16.));
            for (n, it) in items.iter().take(cols * 2).enumerate() {
                let cell = Rect::from_min_size(pos2(x + (n % cols) as f32 * (tw + self.gap()), r.min.y + (n / cols) as f32 * (56. + self.gap())), vec2(tw, 56.));
                let from = crate::gfx::mark(ui);
                self.quick_tile(ui, cell, it, &all, n);
                crate::onboarding::settle(ui, from, cell);
            }
            return;
        };
        const ROW: f32 = 54.;
        let side = cw > 640.;
        let gap = (cw * 0.05).clamp(28., 64.);
        let left_w = if side { (cw - gap) * 0.574 } else { cw };
        let (qx, qw) = if side { (x + left_w + gap, cw - left_w - gap) } else { (x, cw) };
        let qcols = if (!side && cw >= 440.) || cw >= 1200. { 2 } else { 1 };
        let n = items.len().min(4 * if side { qcols } else { 1 });
        let list_h = n.div_ceil(qcols) as f32 * ROW;
        let pic = (cw * 0.25).clamp(168., 264.);
        let (_, r) = ui.allocate_space(vec2(full, if side { pic.max(list_h) + 28. } else { pic + 24. + list_h + 12. }));
        let mid = r.min.y + 8. + if side { pic.max(list_h) } else { pic } / 2.;

        let art = Rect::from_min_size(pos2(x, mid - pic / 2.), vec2(pic, pic));
        let p = ui.painter().clone();
        let from = mark(ui);
        let own = self.page_theme(ui.ctx(), it.thumbnail.as_deref());
        if let Some(u) = it.thumbnail.as_deref().filter(|_| self.opts.tint) {
            let k = crate::gfx::cover_shown(ui.ctx(), u, art.size());
            if let Some(tex) = self.g.card_backdrop(ui.ctx(), u, Some(!t.dark)) {
                cover_glow(&p, tex, art, k.min(self.g.art_in(ui.ctx(), u)) * if t.dark { 0.9 } else { 0.6 });
            }
        }
        shadow(&p, art, 12., 12, 36, 77);
        self.thumb_l(ui, it.thumbnail.as_deref(), art, 12., false, list_badge(&it.id));
        let tx = art.max.x + (cw * 0.03).clamp(20., 34.);
        let tw = (x + left_w - tx).max(0.);
        let g = wrapped(&p, &it.title, font_w((cw * 0.033).clamp(23., 34.), Weight::Bold), t.tx, tw, 2);
        let mut y = mid - (22. + g.size().y + 26. + 14. + 42.) / 2.;
        trunc(&p, pos2(tx, y + 8.), tw, "Pick up where you left off", font(14.), t.tm);
        y += 22.;
        let gh = g.size().y;
        p.galley(pos2(tx, y), g, t.tx);
        y += gh + 4.;
        trunc(&p, pos2(tx, y + 10.), tw, &line, font(14.), t.tm);
        y += 22. + 14.;
        let (word, ic) = if self.pl.playing { ("Pause", icon!("pause")) } else { ("Play", icon!("play")) };
        let b = Rect::from_min_size(pos2(tx, y), vec2(text_w(&p, word, font_w(14., Weight::Semi)) + 58., 42.));
        let r_play = press(ui, "resume", b);
        p.rect_filled(b, rad(21.), if r_play.is_pointer_button_down_on() { own.ax.gamma_multiply(0.85) } else if r_play.hovered() { own.ax.lerp_to_gamma(t.tx, 0.12) } else { own.ax });
        icon(ui, ic, pos2(b.min.x + 25., b.center().y), 18., own.on_ax);
        p.text(pos2(b.min.x + 39., b.center().y), Align2::LEFT_CENTER, word, font_w(14., Weight::Semi), own.on_ax);
        if r_play.clicked() {
            self.pl.toggle(ui.ctx());
        }
        let open = press(ui, "resume-open", art);
        if open.clicked() {
            self.open_item(ui.ctx(), &it);
        }
        self.card_menu(&open, art, &it);
        crate::onboarding::settle(ui, from, Rect::from_min_max(art.min, pos2(tx + tw, art.max.y)));

        let top = if side { mid - list_h / 2. } else { art.max.y + 24. };
        let cell_w = (qw - 28. * (qcols - 1) as f32) / qcols as f32;
        for (i, it) in items.iter().take(n).enumerate() {
            let c = Rect::from_min_size(pos2(qx + (i % qcols) as f32 * (cell_w + 28.), top + (i / qcols) as f32 * ROW), vec2(cell_w, ROW));
            let from = mark(ui);
            let hit = tonal(ui, &t, ("quick", i), c.expand2(vec2(10., 0.)), 10., None);
            if hit.hovered() {
                self.prefetch(ui.ctx(), it);
            }
            let s = art_size(it, 42.);
            let art = Rect::from_min_size(pos2(c.min.x, c.center().y - s.y / 2.), s);
            self.thumb(ui, it.thumbnail.as_deref(), art, if it.r#type == "artist" { s.y / 2. } else { 8. });
            let tx = art.max.x + 14.;
            trunc(ui.painter(), pos2(tx, c.center().y - 9.), c.max.x - tx - 34., &it.title, font_w(14., Weight::Medium), t.tx);
            trunc(ui.painter(), pos2(tx, c.center().y + 10.), c.max.x - tx - 34., it.sub(), font(13.), t.tm);
            let play = self.play_badge(ui, c, pos2(c.max.x - 16., c.center().y), 32., ("quick-play", i));
            crate::onboarding::settle(ui, from, c);
            if play {
                self.play_item(ui.ctx(), it, &all);
            } else if hit.clicked() {
                self.open_item(ui.ctx(), it);
            }
            self.card_menu(&hit, c, it);
        }
    }

    /// The greeting, what to resume beside the first shelf, then a carousel per remaining shelf.
    /// Light over the top of a page from the cover or banner at `url`; it swells with the music if set to. `top` is where it
    /// starts, so it scrolls away with the page; `area` is what it may cover. Goes in the slot `bed` when what lies over it is already painted.
    pub(crate) fn page_light(&mut self, ui: &egui::Ui, bed: Option<egui::layers::ShapeIdx>, area: Rect, top: f32, url: Option<&str>) {
        let Some(url) = url.filter(|_| self.opts.tint) else { return };
        // Set even once scrolled out of sight, so the edge fades don't change kind halfway down.
        App::mark_lit(ui.ctx());
        let r = Rect::from_min_size(pos2(area.min.x, top), vec2(area.width(), (area.height() * 0.8).min(680.)));
        if r.max.y <= area.min.y {
            return;
        }
        let (tone, dark, phone) = (self.accent_tone(), self.t.dark, crate::phone::is_phone());
        let bg = if phone { self.t.s0 } else { self.page_bg() };
        let Some(tex) = self.g.ambience(ui.ctx(), url, tone, !dark, bg) else { return };
        let uv = Rect::from_min_max(pos2(0., 0.1), pos2(1., 0.9));
        let mut m = crate::gfx::fading(tex, r, uv, Color32::WHITE.gamma_multiply(if dark { 0.75 } else { 0.6 }));
        if self.opts.viz_ambient && !phone {
            let lv = crate::viz::levels(ui.ctx(), &self.pl.engine);
            crate::viz::repaint(ui.ctx(), &lv);
            let g = (lv.gate() * (0.1 + 0.4 * lv.bass + 0.9 * lv.punch + 0.5 * lv.kick)).clamp(0., 0.8);
            // Added light on a dark page; on a bright one that would only wash out to white, so there the colour deepens.
            let v = (g * 255.) as u8;
            m.append(crate::gfx::fading(tex, r, uv, if dark { Color32::from_rgba_premultiplied(v, v, v, 0) } else { Color32::WHITE.gamma_multiply(g) }));
        }
        // Past the page's own edges, so not `with_clip_rect`, which stays inside them.
        let mut p = ui.painter().clone();
        p.set_clip_rect(area);
        match bed {
            Some(i) => p.set(i, m),
            None => drop(p.add(m)),
        }
    }

    fn home_feed(&mut self, ui: &mut egui::Ui, card: Rect, top: f32, secs: &[Section], user: Option<&backend::User>) {
        let kind = CHIPS[self.home_chip].1;
        let ok = move |i: &&Item| kind.is_empty() || i.r#type == kind;
        let mut shelves = secs.iter().filter(|s| s.items.iter().any(|i| ok(&i)));
        let quick = if kind.is_empty() { shelves.next() } else { None };
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
        let area = Rect::from_min_max(pos2(card.min.x, top), card.max);
        let mut lui = App::region(ui, area);
        let inset = self.page_top_inset();
        let lead = self.resume(ui.ctx());
        let lit = lead.as_ref().and_then(|l| l.0.thumbnail.clone()).or_else(|| secs.iter().flat_map(|s| &s.items).find_map(|i| i.thumbnail.clone()));
        // Behind floating glass it runs on under the sidebars, which have nothing to show otherwise.
        let sky = if crate::glass::liquid_on() { ui.ctx().content_rect() } else { card };
        let out = ScrollArea::vertical().id_salt(("home", self.home_chip)).auto_shrink(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            // In the slot beneath the content, so the edge fades never take the light with them.
            let bed = ui.ctx().data(|d| d.get_temp(crate::page::light_bed())).filter(|_| !crate::phone::is_phone());
            self.page_light(ui, bed, sky, sky.min.y + ui.cursor().min.y - area.min.y, lit.as_deref());
            if inset > 0. {
                ui.add_space(inset);
            }
            let (_, hr) = ui.allocate_space(vec2(area.width(), self.home_head_h()));
            let from = crate::gfx::mark(ui);
            self.home_head(ui, card, hr.min.y, user);
            crate::onboarding::settle(ui, from, Rect::from_min_size(pos2(card.min.x + page_x(), hr.min.y), vec2(300., hr.height())));
            if let Some(s) = quick {
                self.home_top(ui, (l, w, area.width()), lead, &s.items);
            }
            for (si, s) in shelves.enumerate() {
                self.carousel_from(ui, (l, w, area.width()), &s.title, s.source.as_deref(), s.items.iter().filter(ok), si, true);
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
        });
        self.page_scroll_fades(&lui, &out);
    }

    /// Album, playlist or artist selected from a card.
    pub fn live_detail(&mut self, ui: &mut egui::Ui, card: Rect, kind: &'static str, id: &str) {
        if kind == "song" {
            return self.single_page(ui, card);
        }
        let d = self.data.detail(ui.ctx(), kind, id);
        // Cloned out so no lock is held while drawing: rows read the Liked songs page, which may be this very one.
        let state = match &*d.lock() {
            State::Ready(p) => Ok(p.clone()),
            State::Failed(e) => Err(Some(e.clone())),
            _ => Err(None),
        };
        match state {
            Ok(p) => {
                if let Some(u) = p.item.thumbnail.as_deref() {
                    self.hand_over(ui.ctx(), u);
                }
                let h = self.detail_head(kind, id, &p);
                let save = h.save.as_ref().map(|(k, i, s)| (*k, i.as_str(), *s));
                let (head, round, album, sub, note) = (h.head, h.round, h.album, h.sub.as_str(), h.note.as_str());
                // The list scrolls under the hero, which shrinks as it does, so the list is drawn first to know the offset.
                // Rows of a playlist the user can edit get "Remove from this playlist" in their menu.
                self.pl_ctx = (kind == "playlists" && p.item.editable).then(|| id.to_string());
                let off = if p.tracks.is_empty() { self.sections(ui, card, &p.item.title, &p.sections) } else { self.tracks_table(ui, card, &p.tracks, album.then(|| (h.by.first().and_then(|c| c.1.as_deref()).unwrap_or(""), p.sections.as_slice(), note))) };
                let own = Self::detail_playable(ui.ctx(), kind, id, &p);
                let playable = own.as_deref().map_or(&p.tracks[..], Vec::as_slice);
                self.hero(ui, card, round, head, &p.item.title, &h.by, sub, p.item.thumbnail.as_deref(), playable, save, off);
            }
            Err(Some(e)) => self.note(ui, card, card.min.y + 40., &e),
            Err(None) => {
                let it = self.peek.clone().filter(|i| i.id == id);
                self.detail_skeleton(ui, card, kind, it.as_ref().map(|i| i.title.as_str()).unwrap_or(""), self.peek_cover().as_deref(), it.as_ref().and_then(|i| i.subtitle.as_deref()).unwrap_or(""));
            }
        }
    }

    /// The Search page before a query: title and the idle shelves, with no requests made.
    fn search_empty(&mut self, ui: &mut egui::Ui, card: Rect) {
        let (t, l, full) = (self.t, card.min.x + page_x(), card.width());
        let inset = self.page_top_inset();
        let mut area = App::region(ui, card);
        let out = ScrollArea::vertical().id_salt("search-idle").auto_shrink(false).show(&mut area, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            if inset > 0. {
                ui.add_space(inset);
            }
            let (_, hr) = ui.allocate_space(vec2(full, 90.));
            let p = ui.painter().clone();
            trunc(&p, pos2(l, hr.min.y + 28.), full - 44., "Search", font_w(26., Weight::Bold), t.tx);
            trunc(&p, pos2(l, hr.min.y + 62.), full - 44., "Type to search, or click the box above for suggestions", font(13.), t.tm);
            self.search_idle(ui, card);
        });
        self.page_scroll_fades(&area, &out);
    }

    /// The whole search page is one scroll area: title, type chips, then a section per kind of result.
    /// All shows the top result beside the first songs and a short run of each kind; a chip shows one kind in full.
    pub fn search_page(&mut self, ui: &mut egui::Ui, card: Rect) {
        let t = self.t;
        let (d, q) = (self.data.clone(), self.submitted.clone());
        let (l, full) = (card.min.x + page_x(), card.width());
        if q.is_empty() {
            return self.search_empty(ui, card);
        }
        let (songs_r, albums_r, artists_r) = (d.search(ui.ctx(), &q), d.search_items(ui.ctx(), &q, "album", 0), d.search_items(ui.ctx(), &q, "artist", 0));
        let kinds = search_kinds();
        let videos_r = kinds.contains(&2).then(|| d.search_items(ui.ctx(), &q, "video", 0));
        let top_r = d.search_items(ui.ctx(), &q, "top", 0);
        // `None` while loading or failed, with the message to show instead.
        fn ready<T: Clone + Send + Sync + 'static>(r: &crate::data::Remote<Vec<T>>, what: &str) -> Result<Vec<T>, String> {
            match &*r.lock() {
                State::Ready(v) if v.is_empty() => Err(format!("No {what} found.")),
                State::Ready(v) => Ok(v.to_vec()),
                State::Failed(e) => Err(e.clone()),
                _ => Err("Searching…".into()),
            }
        }
        let mut songs = ready(&songs_r, "songs");
        let (mut albums, mut artists, mut videos) = (ready(&albums_r, "albums"), ready(&artists_r, "artists"), videos_r.map_or(Err(String::new()), |r| ready(&r, "videos")));
        let top = top_r.ready().and_then(|v| v.first().cloned());

        let chip_id = ui.scope_id().with(("search-chip", &q, self.search_n));
        let mut cur = ui.ctx().data(|m| m.get_temp::<usize>(chip_id)).unwrap_or(0);
        if !kinds.contains(&cur) {
            cur = 0;
            ui.ctx().data_mut(|m| m.insert_temp(chip_id, cur));
        }
        // Playlists and podcasts are only searched once their chip is opened: two more requests per query otherwise.
        let (mut playlists, mut podcasts) = (Err(String::new()), Err(String::new()));
        if cur == 5 {
            playlists = ready(&d.search_items(ui.ctx(), &q, "playlist", 0), "playlists");
        } else if cur == 6 {
            podcasts = ready(&d.search_items(ui.ctx(), &q, "podcast", 0), "podcasts");
        }
        // A single-type chip pages on: every page asked for so far is appended, and reaching the end asks for the next.
        let pages_id = chip_id.with(("pages", cur));
        let pages = ui.ctx().data(|m| m.get_temp::<usize>(pages_id)).unwrap_or(1);
        let mut more = false;
        if cur > 0 && !q.is_empty() {
            let kind = ["song", "video", "album", "artist", "playlist", "podcast"][cur - 1];
            let extra: Vec<_> = (1..pages).map(|n| d.search_items(ui.ctx(), &q, kind, n)).map(|r| r.ready()).collect();
            // Stop at a page that is loading, failed or empty.
            more = extra.last().is_none_or(|p| p.as_ref().is_some_and(|v| !v.is_empty()));
            let extra = extra.iter().flatten().flat_map(|v| v.iter());
            match cur {
                1 => append(&mut songs, extra.map(Item::track), |t| (t.source.clone(), t.id.clone())),
                n => append(match n { 2 => &mut videos, 3 => &mut albums, 4 => &mut artists, 5 => &mut playlists, _ => &mut podcasts }, extra.cloned(), |i| (i.src().to_string(), i.id.clone())),
            }
            // Not before the first page is in: later pages continue from it.
            more &= [songs.is_ok(), videos.is_ok(), albums.is_ok(), artists.is_ok(), playlists.is_ok(), podcasts.is_ok()][cur - 1];
        }
        let inset = self.page_top_inset();
        let mut area = App::region(ui, card);
        let out = ScrollArea::vertical().id_salt(("search", &q, cur, self.search_n)).auto_shrink(false).show(&mut area, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            if inset > 0. {
                ui.add_space(inset);
            }
            let (_, hr) = ui.allocate_space(vec2(full, 100.));
            let p = ui.painter().clone();
            let names = self.sources.names_for("search");
            let sub = if names.is_empty() { String::new() } else { format!("From {}", names.join(", ")) };
            let y = 8.;
            trunc(&p, pos2(l, hr.min.y + 24.), full - 44., "RESULTS FOR", font_w(11., Weight::Semi), t.tm);
            trunc(&p, pos2(l, hr.min.y + 38. + y), full - 44., &q, font_w(26., Weight::Bold), t.tx);
            trunc(&p, pos2(l, hr.min.y + 66. + y + 4.), full - 44., &sub, font(13.), t.tm);

            let (_, cr) = ui.allocate_space(vec2(full, 44.));
            let labels: Vec<&str> = kinds.iter().map(|&i| SEARCH_CHIPS[i]).collect();
            let chip = kinds[self.chips(ui, "chip", l, cr.min.y, &labels, kinds.iter().position(|&i| i == cur).unwrap_or(0))];
            if chip != cur {
                ui.ctx().data_mut(|m| m.insert_temp(chip_id, chip));
            }
            let all = chip == 0;
            let heading = |ui: &mut egui::Ui, x: f32, text: &str, hd: Rect| trunc(ui.painter(), pos2(x, hd.center().y + 6.), full - 44., text, font_w(17., Weight::Bold), t.tx);
            let msg = |ui: &mut egui::Ui, m: &str| {
                let (_, r) = ui.allocate_space(vec2(full, 40.));
                trunc(ui.painter(), pos2(l, r.center().y), full - 44., m, font(13.), t.tf);
            };

            // Songs, with the top result beside them when the card is wide enough and stacked above otherwise.
            if chip <= 1 {
                let first = |r: &Result<Vec<Item>, String>| r.as_ref().ok().and_then(|v| v.first().cloned());
                // The card is the source's own top result when it names one, else the first album.
                let (top_main, top_artist) = if all { (top.clone().or_else(|| first(&albums)), first(&artists)) } else { (None, None) };
                let top_artist = top_artist.filter(|_| top_main.as_ref().is_none_or(|i| i.r#type != "artist"));
                let (top_main, top_artist) = (top_main.as_ref(), top_artist.as_ref());
                let col_h = top_main.map_or(0., |_| TOP_H) + top_main.and(top_artist).map_or(0., |_| 8.) + top_artist.map_or(0., |_| STRIP_H);
                let side = col_h > 0. && full >= 640.;
                if col_h > 0. && !side {
                    let (_, hd) = ui.allocate_space(vec2(full, 44.));
                    heading(ui, l, "Top result", hd);
                    let (_, r) = ui.allocate_space(vec2(full, col_h + 16.));
                    self.top_column(ui, r.min + vec2(22., 0.), full - 44., top_main, top_artist);
                }
                let (_, hd) = ui.allocate_space(vec2(full, 44.));
                let hx = if side { l + TOP_W + 20. } else { l };
                let dx = self.source_mark(ui, songs.as_ref().ok().and_then(|v| shared(v.iter().map(|t| t.source.as_str()))), hx, hd.center().y + 6., t.tm);
                heading(ui, hx + dx, "Songs", hd);
                if side {
                    heading(ui, l, "Top result", hd);
                }
                match &songs {
                    Ok(v) => {
                        let n = if all { v.len().min(5) } else { v.len() };
                        let block = n as f32 * self.cover_row_h();
                        let (_, br) = ui.allocate_space(vec2(full, if side { block.max(col_h) } else { block }));
                        let (tl, tr) = if side { (l + TOP_W + 20. - 6., card.max.x - page_x() + 10.) } else { (card.min.x + page_x() - 10., card.max.x - page_x() + 10.) };
                        if side {
                            self.top_column(ui, pos2(l, br.min.y), TOP_W, top_main, top_artist);
                        }
                        let mut tui = App::region(ui, Rect::from_min_max(pos2(tl - 6., br.min.y), pos2(tr + 6., br.max.y)));
                        tui.spacing_mut().item_spacing = vec2(0., 0.);
                        let look = Look { cover_w: self.cover_px(), open: true, album: false };
                        let acts = self.track_rows(&mut tui, "songs", v, 0..n, (tl, tr), self.cover_row_h(), look);
                        self.apply_acts(ui, v, acts, look);
                    }
                    Err(m) => msg(ui, m),
                }
                ui.add_space(16.);
            }

            // Videos: rows with a 16:9 thumbnail; clicking one plays it.
            if all || chip == 2 {
                if let Ok(v) = &videos {
                    let tracks: Vec<Track> = v.iter().map(Item::track).collect();
                    let n = if all { tracks.len().min(4) } else { tracks.len() };
                    let (_, hd) = ui.allocate_space(vec2(full, 44.));
                    let dx = self.source_mark(ui, shared(tracks.iter().map(|t| t.source.as_str())), l, hd.center().y + 6., t.tm);
                    heading(ui, l + dx, "Videos", hd);
                    let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
                    let look = Look { cover_w: self.cover_px() * 16. / 9., open: false, album: false };
                    let acts = self.track_rows(ui, "videos", &tracks, 0..n, (tl, tr), self.cover_row_h(), look);
                    self.apply_acts(ui, &tracks, acts, look);
                    ui.add_space(16.);
                } else if chip == 2 {
                    msg(ui, videos.as_ref().err().map_or("", String::as_str));
                }
            }

            // Albums and artists: one row of cards under All, the full wrapped grid under their own chip.
            for (title, kind, v, si) in [("Albums", 3, &albums, 0), ("Artists", 4, &artists, 1), ("Playlists", 5, &playlists, 2), ("Podcasts", 6, &podcasts, 3)] {
                if !(all || chip == kind) {
                    continue;
                }
                match v {
                    Ok(v) if all => {
                        if self.carousel(ui, (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16., full), title, v.iter(), si, true) {
                            ui.ctx().data_mut(|m| m.insert_temp(chip_id, kind));
                            ui.ctx().request_repaint();
                        }
                    }
                    Ok(v) => {
                        let items: Vec<&Item> = v.iter().collect();
                        let (_, hd) = ui.allocate_space(vec2(full, 44.));
                        let dx = self.source_mark(ui, shared(items.iter().map(|i| i.src())), l, hd.center().y + 6., t.tm);
                        heading(ui, l + dx, title, hd);
                        self.item_grid(ui, card, &items, si);
                    }
                    Err(m) if chip == kind => msg(ui, m),
                    Err(_) => {}
                }
            }
            // Laid out below everything: once it is nearly in view, ask for the next page.
            let (_, end) = ui.allocate_space(vec2(full, crate::gfx::MINI_GUTTER));
            if !all && more && ui.clip_rect().expand(300.).intersects(end) {
                ui.ctx().data_mut(|m| m.insert_temp(pages_id, pages + 1));
                ui.ctx().request_repaint();
            }
        });
        self.page_scroll_fades(&area, &out);
    }

    /// Every item in a wrapped grid inside the current scroll area.
    fn item_grid(&mut self, ui: &mut egui::Ui, card: Rect, items: &[&Item], si: usize) {
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
        let (_, cw) = grid(w, 160., self.gap());
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        for r in flow(items, w, cw, self.gap()) {
            let (_, row) = ui.allocate_space(vec2(card.width(), cw + 48.));
            for (i, x, c) in r {
                let cell = Rect::from_min_size(pos2(l + x, row.min.y), vec2(c, cw + 40.));
                self.item_card(ui, cell, items[i], items, (si, i), badge);
            }
        }
    }

    /// Fixed mood and genre tiles: covers rendered from the SVGs in `assets/browse` by its gen.py, labelled on their bottom strip. Returns the search term of the
    /// tile picked; `min_w` sets the column count.
    pub(crate) fn browse_tiles(&self, ui: &mut egui::Ui, l: f32, w: f32, min_w: f32) -> Option<&'static str> {
        macro_rules! tile {
            ($q:literal, $f:literal) => {
                ($q, concat!("bytes://browse/", $f, ".webp"), include_bytes!(concat!("../assets/browse/", $f, ".webp")) as &[u8])
            };
        }
        const TILES: [(&str, &str, &[u8]); 12] = [
            tile!("Chill", "chill"), tile!("Focus", "focus"), tile!("Workout", "workout"), tile!("Sleep", "sleep"), tile!("Party", "party"), tile!("Commute", "commute"),
            tile!("Anime", "anime"), tile!("Lo-fi", "lofi"), tile!("Pop", "pop"), tile!("Rock", "rock"), tile!("Hip-hop", "hiphop"), tile!("Jazz", "jazz"),
        ];
        let ctx = ui.ctx().clone();
        let key = egui::Id::NULL.with("browse-art");
        if !ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false) {
            TILES.iter().for_each(|(_, uri, bytes)| ctx.include_bytes(*uri, *bytes));
            ctx.data_mut(|d| d.insert_temp(key, true));
        }
        let gap = self.gap();
        // Twelve tiles fill even rows: the widest count that still gives `min_w`, out of those that divide them.
        let cols = [6usize, 4, 3, 2].into_iter().find(|&c| (w - gap * (c - 1) as f32) / c as f32 >= min_w).unwrap_or(1);
        let tw = (w - gap * (cols - 1) as f32) / cols as f32;
        let th = tw / 1.72;
        let mut picked = None;
        for (r, row) in TILES.chunks(cols).enumerate() {
            let (_, rr) = ui.allocate_space(vec2(w, th + gap));
            for (i, (q, uri, _)) in row.iter().enumerate() {
                let b = Rect::from_min_size(pos2(l + i as f32 * (tw + gap), rr.min.y), vec2(tw, th));
                let hit = press(ui, ("browse", r, i), b);
                Image::new(*uri).fit_to_exact_size(b.size()).corner_radius(rad(14.)).paint_at(ui, b);
                // The art's bottom quarter is the label strip (STRIP in gen.py).
                let strip = th * 0.25;
                let f = font_w((strip * 0.4).clamp(12., 18.), Weight::Bold);
                trunc(ui.painter(), pos2(b.min.x + strip * 0.4, b.max.y - strip / 2.), tw - strip * 0.8, q, f, Color32::WHITE);
                if hit.hovered() {
                    ui.painter().rect_filled(b, rad(14.), Color32::from_white_alpha(16));
                }
                crate::gfx::glint(ui, b, rad(14.), Color32::WHITE);
                if hit.clicked() {
                    picked = Some(*q);
                }
            }
        }
        picked
    }

    /// The search page before anything is typed, one column of sections sharing the title's left edge: recent searches,
    /// then the Browse tiles, then the shelves (most played, then the charts). The phone stacks the same parts.
    fn search_idle(&mut self, ui: &mut egui::Ui, card: Rect) {
        let (l, full) = (card.min.x + page_x(), card.width());
        let w = full - 44.;
        // The carousels inset their titles and art by 8, as on Home; widening the strip puts them on the same edge as the rest.
        let dims = (l - 8., w + 16., full);
        let mut run = None;
        if self.opts.search_recents && !self.recents.is_empty() {
            let (r, gone, clear) = self.recents_list(ui, l, w);
            run = r;
            if clear {
                self.recents.clear();
            } else if let Some(n) = gone {
                self.recents.remove(n);
            }
            ui.add_space(8.);
        }
        if self.opts.search_browse {
            self.idle_head(ui, l, w, "Browse");
            // Small tiles: twelve of them are two rows on a wide card instead of a wall that pushes the shelves off the screen.
            if let Some(m) = self.browse_tiles(ui, l, w, 150.) {
                run = Some(format!("{m} music"));
            }
            ui.add_space(4.);
        }
        // Everything under the tiles is a shelf, in the phone's order: what you play most, then the charts.
        let mut shelves: Vec<(String, Vec<Item>)> = Vec::new();
        if self.opts.search_top_played {
            self.data.ensure_history(ui.ctx());
            if let State::Ready(h) = &*self.data.history.lock() {
                let top: Vec<Item> = crate::palette::top_played(h).into_iter().take(20).collect();
                if !top.is_empty() {
                    shelves.push(("Most played".into(), top));
                }
            }
        }
        if self.opts.search_browse {
            self.data.ensure_explore(ui.ctx());
            if let State::Ready(v) = &*self.data.explore.lock() {
                // The charts run to a hundred a shelf; a screenful of each is plenty on a page that only leads in.
                for s in v.iter().take(4) {
                    let items: Vec<Item> = s.items.iter().take(20).cloned().collect();
                    if !items.is_empty() {
                        shelves.push((s.title.clone(), items));
                    }
                }
            }
        }
        for (i, (title, items)) in shelves.iter().enumerate() {
            self.carousel(ui, dims, title, items.iter(), i, false);
        }
        ui.add_space(crate::gfx::MINI_GUTTER);
        if let Some(s) = run {
            self.run_search(&s);
        }
    }

    /// A section title on the shared 44-high head row, so Browse and the shelves line up with Recent searches.
    fn idle_head(&self, ui: &mut egui::Ui, l: f32, w: f32, title: &str) {
        let t = self.t;
        let (_, hd) = ui.allocate_space(vec2(w, 44.));
        trunc(ui.painter(), pos2(l, hd.center().y + 6.), w, title, font_w(17., Weight::Bold), t.tx);
    }

    /// Recent searches as rows — clock, the query (trimmed to the row), a remove button — under a "Recent searches" head
    /// with Clear. Returns the query picked, the row to remove, or a request to clear the whole list.
    fn recents_list(&self, ui: &mut egui::Ui, l: f32, w: f32) -> (Option<String>, Option<usize>, bool) {
        let t = self.t;
        let (mut run, mut gone, mut clear) = (None, None, false);
        let (_, hd) = ui.allocate_space(vec2(w, 44.));
        let cy = hd.center().y + 6.;
        trunc(ui.painter(), pos2(l, cy), (w - 84.).max(0.), "Recent searches", font_w(17., Weight::Bold), t.tx);
        let cf = font_w(13., Weight::Semi);
        let cw = text_w(ui.painter(), "Clear", cf.clone()) + 16.;
        let cb = Rect::from_center_size(pos2(l + w - cw / 2., cy), vec2(cw, 28.));
        let c = press(ui, "recent-clear", cb);
        ui.painter().text(cb.center(), Align2::CENTER_CENTER, "Clear", cf, if c.hovered() { t.tx } else { t.tm });
        clear |= c.clicked();
        let rh = 44.;
        let items: Vec<&String> = self.recents.iter().take(crate::palette::RECENTS).collect();
        // As many columns as still leave each row usable, so the block fills the width instead of stretching one column.
        let cols = if w >= 1080. { 3 } else if w >= 720. { 2 } else { 1 };
        let cgap = 24.;
        let cw = (w - cgap * (cols - 1) as f32) / cols as f32;
        let rows = items.len().div_ceil(cols);
        let (_, area) = ui.allocate_space(vec2(w, rows as f32 * rh));
        for (n, s) in items.iter().enumerate() {
            let (cx, cy) = ((n % cols) as f32, (n / cols) as f32);
            let row = Rect::from_min_size(pos2(l + cx * (cw + cgap), area.min.y + cy * rh), vec2(cw, rh));
            let hit = press(ui, ("recent", n), row);
            let p = ui.painter().clone();
            if hit.hovered() {
                p.rect_filled(row, rad(10.), t.s2);
            }
            let xr = Rect::from_center_size(pos2(row.max.x - 22., row.center().y), vec2(32., 32.));
            let rm = press(ui, ("recent-x", n), xr);
            icon(ui, icon!("hist"), pos2(row.min.x + 20., row.center().y), 18., t.tm);
            let tx = (xr.min.x - 10.) - (row.min.x + 40.);
            trunc(&p, pos2(row.min.x + 40., row.center().y), tx.max(0.), s, font(14.), t.tx);
            icon(ui, icon!("x"), xr.center(), 15., if rm.hovered() { t.tx } else { t.tm });
            if rm.clicked() {
                gone = Some(n);
            } else if hit.clicked() {
                run = Some(s.to_string());
            }
        }
        (run, gone, clear)
    }

    /// The top album card with the top artist's strip under it, from `at` down, `w` wide.
    fn top_column(&mut self, ui: &mut egui::Ui, at: egui::Pos2, w: f32, album: Option<&Item>, artist: Option<&Item>) {
        let mut y = at.y;
        if let Some(it) = album {
            self.top_card(ui, Rect::from_min_size(pos2(at.x, y), vec2(w, TOP_H)), it);
            y += TOP_H + 8.;
        }
        if let Some(it) = artist {
            self.artist_strip(ui, Rect::from_min_size(pos2(at.x, y), vec2(w, STRIP_H)), it);
        }
    }

    /// Top result: cover above kind and title; the card opens it.
    fn top_card(&mut self, ui: &mut egui::Ui, rect: Rect, it: &Item) {
        let t = self.t;
        let r = tonal(ui, &t, "top-result", rect, 14., Some(t.s2));
        if r.hovered() {
            self.prefetch(ui.ctx(), it);
        }
        if r.clicked() {
            self.open_item(ui.ctx(), it);
        }
        self.card_menu(&r, rect, it);
        let art = Rect::from_min_size(rect.min + vec2(18., 18.), art_size(it, 96.));
        let p = ui.painter().clone();
        shadow(&p, art, 6., 6, 18, 66);
        self.thumb(ui, it.thumbnail.as_deref(), art, 6.);
        let tw = rect.width() - 36. - 56.;
        trunc(&p, pos2(rect.min.x + 18., art.max.y + 26.), tw, &it.title, font_w(24., Weight::Bold), t.tx);
        let kind = match it.r#type.as_str() { "album" => "Album", "playlist" => "Playlist", "artist" => "Artist", _ => "Song" };
        let dx = self.source_mark(ui, Some(it.src()), rect.min.x + 18., art.max.y + 50., t.tm);
        trunc(&p, pos2(rect.min.x + 18. + dx, art.max.y + 50.), tw - dx, &kind_line(kind, it.sub()), font(13.), t.tm);
        if self.play_badge(ui, rect, pos2(rect.max.x - 18. - 22., rect.max.y - 18. - 22.), 44., "top-play") {
            self.play_item(ui.ctx(), it, &[]);
        }
    }

    /// Horizontal artist row: round photo, name and kind, play button at the end; the strip opens the artist.
    fn artist_strip(&mut self, ui: &mut egui::Ui, rect: Rect, it: &Item) {
        let t = self.t;
        let r = tonal(ui, &t, "top-artist", rect, 14., Some(t.s2));
        if r.hovered() {
            self.prefetch(ui.ctx(), it);
        }
        if r.clicked() {
            self.open_item(ui.ctx(), it);
        }
        self.card_menu(&r, rect, it);
        let photo = Rect::from_center_size(pos2(rect.min.x + 12. + 24., rect.center().y), vec2(48., 48.));
        self.thumb(ui, it.thumbnail.as_deref(), photo, 24.);
        let (p, tx) = (ui.painter().clone(), photo.max.x + 12.);
        let tw = rect.max.x - 12. - 40. - 8. - tx;
        trunc(&p, pos2(tx, rect.center().y - 9.), tw, &it.title, font_w(15., Weight::Semi), t.tx);
        let dx = self.source_mark(ui, Some(it.src()), tx, rect.center().y + 10., t.tm);
        trunc(&p, pos2(tx + dx, rect.center().y + 10.), tw - dx, "Artist", font(12.), t.tm);
        if self.play_badge(ui, rect, pos2(rect.max.x - 12. - 20., rect.center().y), 40., "top-artist-play") {
            self.play_item(ui.ctx(), it, &[]);
        }
    }

    fn spotify_state(&self, ctx: &egui::Context) -> Result<Vec<Item>, Option<String>> {
        let d = self.data.clone();
        d.load_spotify(ctx);
        let g = d.spotify.lock();
        match &*g {
            State::Ready(v) => Ok(v.to_vec()),
            State::Failed(e) => Err(Some(e.clone())),
            _ => Err(None),
        }
    }

    pub fn import_page(&mut self, ui: &mut egui::Ui, card: Rect, top: f32) {
        match self.spotify_state(ui.ctx()) {
            Ok(v) if v.is_empty() => self.note(ui, card, top, "No Spotify playlists."),
            Ok(v) => self.wall(ui, card, top, &v.iter().collect::<Vec<_>>(), "import"),
            Err(Some(e)) => self.note(ui, card, top, &format!("{e} — sign in to Spotify under Settings.")),
            Err(None) => self.wall_skeleton(ui, card, top),
        }
    }

    /// Phone Import Playlists body inside `(x0..x1)` starting at `y`; returns the height used.
    pub(crate) fn import_phone_body(&mut self, ui: &mut egui::Ui, (x0, x1): (f32, f32), y: f32) -> f32 {
        let (t, w, gap) = (self.t, x1 - x0, self.gap());
        let note = |msg: String| {
            let g = ui.painter().layout(msg, font(14.), t.tm, (w - 32.).max(40.));
            let h = (g.size().y + 32.).max(56.);
            ui.painter().rect_filled(Rect::from_min_size(pos2(x0, y), vec2(w, h)), rad(20.), t.s1);
            ui.painter().galley(pos2(x0 + 16., y + 16.), g, t.tm);
            h
        };
        match self.spotify_state(ui.ctx()) {
            Ok(v) if v.is_empty() => note("No Spotify playlists.".into()),
            Ok(v) => {
                let items: Vec<&Item> = v.iter().collect();
                let (_, cw) = grid(w, 150., gap);
                let rh = cw + 48.;
                let rows = flow(&items, w, cw, gap);
                let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
                let vis = ui.clip_rect();
                let preload = vis.expand(rh);
                for (r, row) in rows.iter().enumerate() {
                    let ry = y + r as f32 * rh;
                    for &(i, x, c) in row {
                        let cell = Rect::from_min_size(pos2(x0 + x, ry), vec2(c, cw + 40.));
                        if cell.intersects(preload) {
                            if let Some(u) = &items[i].thumbnail {
                                crate::gfx::preload_cover(ui.ctx(), u, vec2(c - 16., cw - 16.));
                            }
                        }
                        if cell.intersects(vis) {
                            self.item_card(ui, cell, items[i], &items, (0, i), badge);
                        }
                    }
                }
                rows.len() as f32 * rh
            }
            Err(Some(e)) => note(format!("{e} — sign in to Spotify under Accounts.")),
            Err(None) => {
                let (_, cw) = grid(w, 150., gap);
                let rh = cw + 48.;
                for r in 0..3 {
                    let ry = y + r as f32 * rh;
                    for col in 0..2 {
                        let cx = x0 + col as f32 * (cw + gap);
                        ui.painter().rect_filled(Rect::from_min_size(pos2(cx + 8., ry + 8.), vec2(cw - 16., cw - 16.)), rad(6.), t.s2);
                        ui.painter().rect_filled(Rect::from_min_size(pos2(cx + 8., ry + cw + 4.), vec2((cw - 16.) * 0.7, 12.)), rad(6.), t.s2);
                        ui.painter().rect_filled(Rect::from_min_size(pos2(cx + 8., ry + cw + 22.), vec2((cw - 16.) * 0.45, 10.)), rad(5.), t.s2);
                    }
                }
                3. * rh
            }
        }
    }

    /// Sign-in rows for each service, drawn inside the Settings page's Accounts panel (`card`).
    /// Returns the height it used.
    pub fn accounts_panel(&mut self, ui: &mut egui::Ui, card: Rect, top: f32) -> f32 {
        let (t, d) = (self.t, self.data.clone());
        if d.account_changed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.sources.refetch();
        }
        d.status.ensure(ui.ctx(), backend::status);
        let g = d.status.lock();
        let st = match &*g {
            State::Ready(s) => s.clone(),
            State::Failed(e) => return self.note_h(ui, card, top, e),
            _ => return self.note_h(ui, card, top, "Connecting to the daemon…"),
        };
        drop(g);
        let (busy, err) = d.busy.lock().unwrap().clone();
        for (i, (svc, label, s)) in [("youtube", "YouTube Music", &st.youtube), ("spotify", "Spotify", &st.spotify)].into_iter().enumerate() {
            let row = Rect::from_min_size(pos2(card.min.x + 16., top + 16. + i as f32 * 84.), vec2(card.width() - 32., 72.));
            let p = ui.painter().clone();
            p.rect_filled(row, crate::settings::round(14., 26.), if crate::phone::is_phone() { t.s1 } else { t.s2 });
            let cy = row.center().y;
            let who = s.user.as_ref().map(|u| u.name.as_str());
            let pic = s.logged_in.then(|| backend::avatar_for(svc, s.user.as_ref().and_then(|u| u.avatar_url.as_deref()))).flatten();
            self.avatar(ui, pic.as_deref(), pos2(row.min.x + 36., cy), 20., who);
            let import = svc == "spotify" && s.logged_in;
            let tx = row.min.x + 68.;
            // A phone has no room for the long label beside the account's name.
            let import_text = if row.width() < 480. { "Import" } else { "Import playlists" };
            let import_w = text_w(&p, import_text, font_w(13., Weight::Semi)) + 32.;
            let tw = row.width() - if import { 136. + import_w + 52. } else { 220. };
            trunc(&p, pos2(tx, cy - 9.), tw, label, font_w(14., Weight::Semi), t.tx);
            let line = match (who, &s.error) {
                (Some(n), _) if s.logged_in => format!("Signed in as {n}{}", if s.premium == Some(false) { " · Free account" } else { "" }),
                (_, Some(e)) => e.clone(),
                _ => "Not signed in".into(),
            };
            trunc(&p, pos2(tx, cy + 10.), tw, &line, font(12.), t.tm);
            let working = busy == Some(svc);
            let text = if working { "Waiting…" } else if s.logged_in { "Sign out" } else { "Sign in" };
            let bw = text_w(&p, text, font_w(13., Weight::Semi)) + 32.;
            let b = Rect::from_center_size(pos2(row.max.x - 16. - bw / 2., cy), vec2(bw, 36.));
            let r = ui.interact(b, ui.scope_id().with(("acct", svc)), egui::Sense::click());
            if import {
                let ib = Rect::from_center_size(pos2(b.min.x - 8. - import_w / 2., cy), vec2(import_w, 36.));
                let ir = ui.interact(ib, ui.scope_id().with("import"), egui::Sense::click());
                p.rect_filled(ib, rad(18.), if ir.hovered() { t.s3.lerp_to_gamma(t.tx, 0.1) } else { t.s3 });
                p.text(ib.center(), Align2::CENTER_CENTER, import_text, font_w(13., Weight::Semi), t.tx);
                if ir.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if ir.clicked() {
                    if crate::phone::is_phone() {
                        crate::phone::settings::push(crate::settings::Tab::Import);
                    } else {
                        self.go(Route::Import);
                    }
                }
            }
            let primary = !s.logged_in;
            p.rect_filled(b, rad(18.), if primary { if r.hovered() { t.ax.gamma_multiply(0.9) } else { t.ax } } else if r.hovered() { t.s3.lerp_to_gamma(t.tx, 0.1) } else { t.s3 });
            p.text(b.center(), Align2::CENTER_CENTER, text, font_w(13., Weight::Semi), if primary { t.on_ax } else { t.tx });
            if r.hovered() && !working {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() && busy.is_none() {
                d.account(ui.ctx(), svc, !s.logged_in);
            }
        }
        self.soundcloud_card(ui, Rect::from_min_size(pos2(card.min.x + 16., top + 16. + 2. * 84.), vec2(card.width() - 32., 72.)));
        if let Some(e) = err {
            self.note(ui, card, top + 16. + 3. * 84. - 20., &e);
        }
        3. * 84. + 12.
    }

    /// `note` for an offline panel; returns the height used.
    fn note_h(&self, ui: &egui::Ui, card: Rect, top: f32, text: &str) -> f32 {
        self.note(ui, card, top, text);
        44.
    }

    /// SoundCloud's browser sign-in (its `oauth_token` cookie); turning the source on or off is in Sources.
    fn soundcloud_card(&mut self, ui: &mut egui::Ui, row: Rect) {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        p.rect_filled(row, crate::settings::round(14., 26.), if crate::phone::is_phone() { t.s1 } else { t.s2 });
        let cy = row.center().y;
        let src = self.sources.list(&ctx).and_then(|l| l.ok()).and_then(|l| l.into_iter().find(|s| s.r#type == "soundcloud"));
        let signed = src.as_ref().is_some_and(|s| s.secret_set);
        // The name and picture come from a connection test, which the daemon forgets on restart and on sign-in.
        if let Some(s) = src.as_ref().filter(|s| signed && s.status == "unchecked" && !self.sources.checking(&s.id)) {
            self.sources.test(&ctx, &s.id);
        }
        let who = src.as_ref().filter(|_| signed).and_then(|s| s.detail.as_deref()?.strip_prefix("Signed in as ")).map(str::to_string);
        let pic = if signed { backend::avatar_for("soundcloud", src.as_ref().and_then(|s| s.avatar_url.as_deref())) } else { None };
        if signed {
            self.avatar(ui, pic.as_deref(), pos2(row.min.x + 36., cy), 20., who.as_deref());
        } else {
            p.circle_filled(pos2(row.min.x + 36., cy), 20., t.s2);
            crate::gfx::icon(ui, icon!("src-soundcloud"), pos2(row.min.x + 36., cy), 22., t.tx);
        }
        let (tx, tw) = (row.min.x + 68., row.width() - 220.);
        trunc(&p, pos2(tx, cy - 9.), tw, "SoundCloud", font_w(14., Weight::Semi), t.tx);
        let line = match &src {
            None => "Connecting to the daemon…".to_string(),
            Some(s) if signed => s.detail.clone().filter(|d| d.starts_with("Signed in")).unwrap_or_else(|| "Signed in".into()),
            Some(_) => "Not signed in. Sign in to use your likes and library".into(),
        };
        trunc(&p, pos2(tx, cy + 10.), tw, &line, font(12.), t.tm);
        let working = self.sources.signing();
        let text = if working { "Waiting…" } else if signed { "Sign out" } else { "Sign in" };
        let bw = text_w(&p, text, font_w(13., Weight::Semi)) + 32.;
        let b = Rect::from_center_size(pos2(row.max.x - 16. - bw / 2., cy), vec2(bw, 36.));
        let r = ui.interact(b, ui.scope_id().with("acct-soundcloud"), egui::Sense::click());
        let primary = !signed;
        p.rect_filled(b, rad(18.), if primary { if r.hovered() { t.ax.gamma_multiply(0.9) } else { t.ax } } else if r.hovered() { t.s3.lerp_to_gamma(t.tx, 0.1) } else { t.s3 });
        p.text(b.center(), Align2::CENTER_CENTER, text, font_w(13., Weight::Semi), if primary { t.on_ax } else { t.tx });
        if r.hovered() && !working {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() && !working && src.is_some() {
            self.sources.soundcloud_auth(&ctx, !signed);
        }
    }
}

/// The one source all of `ids` name, if they do not mix.
fn shared<'a>(ids: impl Iterator<Item = &'a str> + Clone) -> Option<&'a str> {
    ids.clone().next().filter(|_| !crate::sources::mixed(ids))
}

/// "Album · Artist", or just the kind when there is nothing after it.
fn kind_line(kind: &str, sub: &str) -> String {
    if sub.is_empty() { kind.into() } else { format!("{kind} · {sub}") }
}

pub(crate) fn is_year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Spotify's rule of thumb: up to 3 songs under 30 minutes is a single, up to 6 an EP.
fn release_kind(tracks: &[Track]) -> &'static str {
    let mins = tracks.iter().filter_map(|t| t.duration_sec).sum::<u32>() / 60;
    match tracks.len() {
        n if n <= 3 && mins < 30 => "Single",
        n if n <= 6 && mins < 30 => "EP",
        _ => "Album",
    }
}

/// Display label for a release: prefers the source's own classification (so chips don't jump as tracks load),
/// upgrading generic "Single" to "EP" once track counts say so.
fn release_label(item: &Item, tracks: &[Track]) -> &'static str {
    match item.release_kind.as_deref() {
        Some("Album") => "Album",
        Some("Compilation") => "Compilation",
        Some("EP") => "EP",
        Some("Single") => if !tracks.is_empty() && release_kind(tracks) == "EP" { "EP" } else { "Single" },
        _ if !tracks.is_empty() => release_kind(tracks),
        _ => "Album",
    }
}

fn is_album_release(item: &Item, tracks: &[Track]) -> bool {
    matches!(release_label(item, tracks), "Album" | "Compilation")
}

const DISCO_CHIPS: [&str; 3] = ["All", "Albums", "Singles and EPs"];
/// A release's header row: cover, title, details and play button.
const DISCO_HEAD: f32 = 124.;
/// Max album tracklist fetches in flight at once while scrolling Discography.
const DISCO_IN_FLIGHT: usize = 4;

impl App {
    /// Every release of an artist, newest first, lazy-loading each release's track list as it nears the viewport.
    pub fn discography_page(&mut self, ui: &mut egui::Ui, card: Rect, artist_id: &str) {
        let t = self.t;
        let name = self.data.detail(ui.ctx(), "artists", artist_id).ready().map(|d| d.item.title.clone()).unwrap_or_default();
        let p = ui.painter().clone();
        let inset = self.page_top_inset();
        let y0 = card.min.y + inset;
        trunc(&p, pos2(card.min.x + page_x(), y0 + 38.), card.width() - 2. * page_x(), "Discography", font_w(26., Weight::Bold), t.tx);
        trunc(&p, pos2(card.min.x + page_x(), y0 + 66.), card.width() - 2. * page_x(), &name, font(13.), t.tm);
        let top = y0 + 90.;
        let all = match &*self.data.discography(ui.ctx(), artist_id).lock() {
            State::Ready(v) => v.clone(),
            State::Failed(e) => return self.note(ui, card, top, e),
            _ => return self.note(ui, card, top, "Loading releases…"),
        };
        let chip_id = ui.scope_id().with(("disco-chip", artist_id));
        let cur = ui.ctx().data(|m| m.get_temp::<usize>(chip_id)).unwrap_or(0);
        let chip = self.chips(ui, "chip", card.min.x + page_x(), top, &DISCO_CHIPS, cur);
        if chip != cur {
            ui.ctx().data_mut(|m| m.insert_temp(chip_id, chip));
        }

        // Snapshot already-loaded album details without starting new requests, so heights & chip filters stay stable.
        enum TracksState {
            Ready(Arc<[Track]>),
            Loading,
            Failed(String),
            Pending,
        }
        let mut in_flight = 0usize;
        let mut known = self.disco.take().filter(|(v, _)| Arc::ptr_eq(v, &all)).map(|(_, m)| m).unwrap_or_default();
        let resolved: Vec<(&crate::data::Detail, TracksState)> = all
            .iter()
            .map(|d| {
                let st = if let Some(tracks) = known.get(&d.item.id) {
                    TracksState::Ready(tracks.clone())
                } else if !d.tracks.is_empty() {
                    TracksState::Ready(known.entry(d.item.id.clone()).or_insert_with(|| d.tracks.as_slice().into()).clone())
                } else if let Some(r) = self.data.peek_detail("albums", &d.item.id) {
                    match &*r.lock() {
                        State::Ready(loaded) => TracksState::Ready(known.entry(d.item.id.clone()).or_insert_with(|| loaded.tracks.as_slice().into()).clone()),
                        State::Loading => {
                            in_flight += 1;
                            TracksState::Loading
                        }
                        State::Failed(e) => TracksState::Failed(e.clone()),
                        State::Idle => TracksState::Pending,
                    }
                } else {
                    TracksState::Pending
                };
                (d, st)
            })
            .collect();
        self.disco = Some((all.clone(), known));

        let shown: Vec<_> = resolved
            .into_iter()
            .filter(|(d, st)| {
                let tracks: &[Track] = match st {
                    TracksState::Ready(t) => t,
                    _ => &[],
                };
                match chip {
                    1 => is_album_release(&d.item, tracks),
                    2 => !is_album_release(&d.item, tracks),
                    _ => true,
                }
            })
            .collect();
        if shown.is_empty() {
            return self.note(ui, card, top + 44., "No releases here.");
        }
        let list = Rect::from_min_max(pos2(card.min.x, top + 48.), card.max);
        let mut lui = App::region(ui, list);
        let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
        let rh = if self.opts.compact { 34. } else { crate::page::ROW_H };
        let look = Look { cover_w: 0., open: false, album: false };
        let mut to_load: Vec<String> = vec![];
        let out = ScrollArea::vertical().id_salt(("disco", artist_id, chip)).auto_shrink(false).show_viewport(&mut lui, |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let mut y = 0.;
            for (d, st) in &shown {
                let rows_h = match st {
                    TracksState::Ready(tracks) if !tracks.is_empty() => tracks.len() as f32 * rh,
                    _ => rh,
                };
                let h = DISCO_HEAD + rows_h + 28.;
                let near = y + h >= vp.min.y - 200. && y <= vp.max.y + 600.;
                let visible = y + h >= vp.min.y && y <= vp.max.y;
                y += h;
                if near && matches!(st, TracksState::Pending) && in_flight + to_load.len() < DISCO_IN_FLIGHT {
                    to_load.push(d.item.id.clone());
                }
                if !visible {
                    ui.add_space(h);
                    continue;
                }
                ui.push_id(("disco-release", &d.item.id), |ui| {
                    let (_, hr) = ui.allocate_space(vec2(list.width(), DISCO_HEAD));
                    let p = ui.painter().clone();
                    let art = Rect::from_min_size(pos2(card.min.x + page_x(), hr.min.y + 14.), vec2(96., 96.));
                    shadow(&p, art, 6., 4, 14, 50);
                    self.thumb(ui, d.item.thumbnail.as_deref(), art, 6.);
                    let tx = art.max.x + 18.;
                    let title_r = trunc(&p, pos2(tx, art.min.y + 26.), (card.max.x - page_x() - tx).max(0.), &d.item.title, font_w(20., Weight::Bold), t.tx);
                    let open = ui.interact(art.union(title_r), ui.scope_id().with("open"), egui::Sense::click());
                    if open.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        p.line_segment([title_r.left_bottom() + vec2(0., 1.), title_r.right_bottom() + vec2(0., 1.)], (1., t.tx));
                    }
                    if open.clicked() {
                        self.open_album(&d.item.id);
                    }
                    let tracks: &[Track] = match st {
                        TracksState::Ready(ts) => ts,
                        _ => &[],
                    };
                    let year = d.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()).filter(|y| is_year(y));
                    let mut meta_parts: Vec<String> = [Some(release_label(&d.item, tracks)), year].into_iter().flatten().map(String::from).collect();
                    if !tracks.is_empty() {
                        meta_parts.push(summary(tracks));
                    }
                    let meta = meta_parts.join(" · ");
                    trunc(&p, pos2(tx, art.min.y + 54.), (card.max.x - page_x() - tx).max(0.), &meta, font(13.), t.tm);
                    let pb = Rect::from_center_size(pos2(tx + 16., art.max.y - 16.), vec2(32., 32.));
                    let ready = !tracks.is_empty();
                    let pr = ui.interact(pb, ui.scope_id().with("play"), if ready { egui::Sense::click() } else { egui::Sense::hover() });
                    let fill = if !ready { t.s2 } else if pr.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax };
                    p.circle_filled(pb.center(), 16., fill);
                    icon(ui, icon!("play"), pb.center(), 18., if ready { t.on_ax } else { t.tf });
                    if ready && pr.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ready && pr.clicked() {
                        self.touch_page();
                        let here = self.origin_here(ui.ctx());
                        self.pl.play_tracks(ui.ctx(), tracks, 0, false, here);
                    }
                    match st {
                        TracksState::Ready(ts) if !ts.is_empty() => {
                            let acts = self.track_rows(ui, "disco", ts, 0..ts.len(), (tl, tr), rh, look);
                            self.apply_acts(ui, ts, acts, look);
                        }
                        TracksState::Ready(_) => {
                            let (_, r) = ui.allocate_space(vec2(list.width(), rh));
                            trunc(ui.painter(), pos2(tl + 10., r.center().y), tr - tl - 20., "No playable tracks.", font(13.), t.tf);
                        }
                        TracksState::Failed(err) => {
                            let (_, r) = ui.allocate_space(vec2(list.width(), rh));
                            trunc(ui.painter(), pos2(tl + 10., r.center().y), tr - tl - 20., err, font(13.), t.tf);
                            if ui.interact(r, ui.scope_id().with("retry"), egui::Sense::click()).clicked() {
                                to_load.push(d.item.id.clone());
                            }
                        }
                        TracksState::Loading | TracksState::Pending => {
                            let (_, r) = ui.allocate_space(vec2(list.width(), rh));
                            trunc(ui.painter(), pos2(tl + 10., r.center().y), tr - tl - 20., "Loading tracks…", font(13.), t.tf);
                        }
                    }
                    ui.add_space(28.);
                });
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
        });
        for id in to_load {
            let _ = self.data.detail(ui.ctx(), "albums", &id);
        }
        scroll_fades(&lui, &out, self.page_bg());
    }
}

pub(crate) fn times(n: usize) -> String {
    if n == 1 { "once".into() } else { format!("{n} times") }
}

/// An artist's newest release and a line like "Album, 2026", from the shelves of their page; the first listed wins a tie.
/// `None` when no release says its year.
pub(crate) fn latest_release(secs: &[Section]) -> Option<(&Item, String)> {
    let year = |i: &Item| i.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()).filter(|y| is_year(y)).map(String::from);
    let all = secs.iter().filter(|s| !s.title.eq_ignore_ascii_case("Appears on")).flat_map(|s| s.items.iter().map(move |i| (s, i)));
    let mut best: Option<(&Section, &Item, String)> = None;
    for (s, i) in all.filter(|(_, i)| i.r#type == "album") {
        if let Some(y) = year(i).filter(|y| best.as_ref().is_none_or(|b| *y > b.2)) {
            best = Some((s, i, y));
        }
    }
    best.map(|(s, i, y)| (i, format!("{}, {y}", if s.title.to_lowercase().contains("single") { "Single" } else { "Album" })))
}

/// "12 songs, 41 min 5 sec" over the tracks' durations.
pub(crate) fn summary(tracks: &[Track]) -> String {
    let secs: u32 = tracks.iter().filter_map(|t| t.duration_sec).sum();
    let n = tracks.len();
    let songs = format!("{n} song{}", if n == 1 { "" } else { "s" });
    match secs {
        0 => songs,
        s if s >= 3600 => format!("{songs}, {} hr {} min", s / 3600, s % 3600 / 60),
        s if s >= 600 => format!("{songs}, {} min", s / 60),
        s => format!("{songs}, {} min {} sec", s / 60, s % 60),
    }
}

impl App {
    /// A song with no album, shown as a one-track playlist.
    fn single_page(&mut self, ui: &mut egui::Ui, card: Rect) {
        let Some(track) = self.song.clone() else {
            return self.note(ui, card, card.min.y + 40., "Pick a song");
        };
        // Until its album has been looked up (see `song_to_album`).
        if matches!(track.source.as_str(), "yt" | "youtube") && !track.id.is_empty() {
            let info = self.data.song_info(ui.ctx(), &track.id);
            let g = info.lock();
            match &*g {
                State::Ready(_) | State::Failed(_) => {}
                _ => return self.detail_skeleton(ui, card, "albums", &track.title, track.thumbnail.as_deref(), &track.artists.join(", ")),
            }
        }
        let one = std::slice::from_ref(&track);
        let by = Some(track.credits()).filter(|c| !c.is_empty()).unwrap_or_else(|| vec![(crate::data::UNKNOWN_ARTIST.into(), None)]);
        let off = self.tracks_table(ui, card, one, Some((track.artist_id.as_deref().unwrap_or(""), &[], "")));
        self.hero(ui, card, false, "Single", &track.title, &by, &summary(one), track.thumbnail.as_deref(), one, None, off);
    }
}

/// The logo for a source id (`yt`/`youtube`, or a configured source's id whose prefix is its type).
pub fn source_icon(src: &str) -> Option<&'static str> {
    match src.split('-').next()? {
        "yt" | "youtube" => Some(icon!("src-youtube")),
        "" => None,
        "spotify" => Some(icon!("mspot")),
        "jellyfin" => Some(icon!("src-jellyfin")),
        "navidrome" => Some(icon!("src-navidrome")),
        "soundcloud" => Some(icon!("src-soundcloud")),
        "bandcamp" => Some(icon!("src-bandcamp")),
        _ => Some(icon!("src-generic")),
    }
}

/// Draws `src`'s logo at `x` (left edge) centred on `cy` with `name` as its tooltip; returns the width it takes.
pub fn source_mark_at(ui: &egui::Ui, t: &crate::theme::Theme, src: &str, name: &str, x: f32, cy: f32, size: f32, col: Color32) -> f32 {
    let Some(uri) = source_icon(src) else { return 0. };
    let c = pos2(x + size / 2., cy);
    icon(ui, uri, c, size, col);
    let hit = ui.interact(Rect::from_center_size(c, vec2(size + 4., size + 4.)), ui.scope_id().with(("src-mark", x as i32, cy as i32)), egui::Sense::hover());
    crate::tip::tip(&hit, t, name, false);
    size * 1.5
}

/// What a detail page shows above its songs; the desktop hero and the phone's both draw it.
pub(crate) struct Head {
    pub head: &'static str,
    pub round: bool,
    pub album: bool,
    pub sub: String,
    /// The album artists or playlist author, each with their page.
    pub by: Vec<Credit>,
    /// Kind, id and whether it is in the library, when it can be saved.
    pub save: Option<(&'static str, String, bool)>,
    pub note: String,
}

impl App {
    pub(crate) fn detail_head(&self, kind: &'static str, id: &str, p: &crate::data::Detail) -> Head {
        let (head, round) = match kind { "artists" => ("Artist", true), "playlists" | "spotify" => ("Playlist", false), _ => ("Album", false) };
        let album = kind == "albums" && !p.tracks.is_empty();
        // Albums read "Artist · 2026 · 12 songs, 41 min"; the artist is a link, so it leaves the subtitle.
        let year = p.item.subtitle.as_deref().and_then(|s| s.rsplit(" · ").next()).filter(|y| is_year(y)).map(String::from);
        let note = year.as_deref().map(|y| format!("Released {y}")).unwrap_or_default();
        // An artist's line is their monthly audience, or their subscribers when that is unknown.
        let monthly = p.monthly_listeners.clone().filter(|_| kind == "artists" && self.opts.show_monthly);
        let sub = if album {
            [year, Some(summary(&p.tracks))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        } else {
            [p.item.subtitle.clone().filter(|_| p.item.author.is_none() && (kind != "artists" || self.opts.show_subs)).filter(|_| monthly.is_none()), monthly, (!p.tracks.is_empty()).then(|| summary(&p.tracks))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        };
        let first = p.tracks.first();
        // The album's own artist (its subtitle before the year), not the first track's, which may be a featured guest.
        let album_artist = p.item.subtitle.as_deref().map(|s| match s.rsplit_once(" · ") {
            Some((a, y)) if is_year(y) => a,
            _ if is_year(s) => "",
            _ => s,
        }).filter(|a| !a.is_empty());
        let by: Vec<Credit> = match album_artist {
            Some(a) if album => {
                // The header only has a line of names: their pages are the ones the songs credit.
                let known: Vec<Credit> = p.tracks.iter().flat_map(Track::credits).collect();
                let names: Vec<&str> = if known.iter().any(|c| c.0 == a) { vec![a] } else { a.split(", ").collect() };
                let own = p.item.artist_id.clone().or_else(|| first.and_then(|t| t.artist_id.clone()));
                names.iter().enumerate().map(|(i, n)| (n.to_string(), known.iter().find(|c| c.0 == *n && c.1.is_some()).and_then(|c| c.1.clone()).or_else(|| own.clone().filter(|_| i == 0)))).collect()
            }
            _ if p.item.author.is_some() => p.item.author.iter().map(|a| (a.clone(), p.item.artist_id.clone())).collect(),
            _ => first.filter(|_| album).map(|t| Some(t.credits()).filter(|c| !c.is_empty()).unwrap_or_else(|| vec![(crate::data::UNKNOWN_ARTIST.into(), None)])).unwrap_or_default(),
        };
        // Non-editable, non-owned albums and playlists that the source allows saving; library-backed sources report `saved`,
        // SoundCloud virtual single albums reflect their track's like state, and catalog sources fall back to the sidebar list.
        let save = match kind {
            "albums" | "playlists" if p.item.savable && !p.item.editable && !p.item.mine && !(kind == "playlists" && self.data.library_item(id).is_some_and(|i| i.editable || i.mine)) => {
                let on = if let Some(v) = p.item.saved {
                    v
                } else if kind == "albums" && id.contains(":t-") && p.tracks.len() == 1 {
                    self.data.is_liked(&p.tracks[0])
                } else {
                    let lib = if kind == "albums" { 2 } else { 1 };
                    self.lib_items.iter().any(|i| i.kind == lib && i.id == id)
                };
                Some((kind, id, on))
            }
            _ => None,
        };
        Head { head, round, album, sub, by, save: save.map(|(k, i, s)| (k, i.to_string(), s)), note }
    }

    /// The songs Play and Shuffle take on a detail page; none when they are its own `tracks`. Built once per loaded page.
    pub(crate) fn detail_playable(ctx: &egui::Context, kind: &str, id: &str, p: &Arc<crate::data::Detail>) -> Option<Arc<Vec<Track>>> {
        let cache_id = egui::Id::unique("detail-playable");
        // The weak pointer keeps the page's address from being reused while it is the key.
        if let Some((w, v)) = ctx.data(|d| d.get_temp::<(Weak<crate::data::Detail>, Option<Arc<Vec<Track>>>)>(cache_id)) {
            if std::ptr::eq(w.as_ptr(), Arc::as_ptr(p)) {
                return v;
            }
        }
        // While a Spotify import resolves, only its matched rows can play (they are YouTube songs by then).
        let v = if kind == "spotify" {
            Some(p.tracks.iter().filter(|t| !t.resolving && !t.unavailable).cloned().collect())
        } else if id.starts_with("spotify:") {
            // The whole list queues; songs are matched as they come up.
            Some(p.tracks.iter().filter(|t| !t.unavailable).cloned().collect())
        } else if p.tracks.is_empty() {
            // Artist pages are shelves only; Play and Shuffle take their songs, like a card's play button.
            Some(p.songs())
        } else {
            None
        }
        .map(Arc::new);
        ctx.data_mut(|d| d.insert_temp(cache_id, (Arc::downgrade(p), v.clone())));
        v
    }
}
