//! Centre panel: album page (header wash, actions, virtualized track list).

use crate::gfx::Hold as _;
use crate::app::{App, Route};
use crate::data::{credit_line, Credit, Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Painter, Rect, ScrollArea};
use std::sync::Arc;
use std::time::Duration;

pub const ROW_H: f32 = 46.;
const COVER_ROW_H: f32 = 56.;
const COVER_ROW_COMPACT: f32 = 48.;
/// Cover rows are 14px taller than their cover.
const COVER_PAD: f32 = 14.;
const PRELOAD_ROWS: usize = 8;
/// Height of the floating sticky bar once the header has scrolled away.
pub const HERO_MIN: f32 = 60.;
/// The sort and search strip between a page's header and its songs.
pub const HEAD: f32 = 72.;
/// Content width from which an album's songs are set in two columns, and from which playlist rows get an album column.
const TWO_COLS: f32 = 820.;
const ALBUM_COL: f32 = 700.;
/// What the sort menu offers, by `view`'s column numbers; 0 is the list's own order.
pub const SORTS: [&str; 5] = ["In order", "Title", "Artist", "Album", "Length"];
const SORT_ICONS: [&str; 5] = [icon!("sorder"), icon!("stitle"), icon!("martist"), icon!("alb"), icon!("slength")];

/// Distance of a page's text and covers from its edges. Song rows reach 10 further out, so what is in them lines up with the rest.
pub(crate) fn page_x() -> f32 {
    if crate::phone::is_phone() { 22. } else { 32. }
}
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
    /// Adds an album column where there is room (playlists, whose songs come from many albums).
    pub album: bool,
}

/// How much further than its row the band behind it reaches at the right, so that a round button at the row's end has as much
/// of it on that side as above and below. The icons stay in line with those over the list.
pub(crate) const BAND_OUT: f32 = 7.;
/// What editing moves the songs aside by, for the grip.
pub(crate) const GRIP_W: f32 = 24.;

/// Where things sit in a song row: title and album (x, width), then the right-hand controls (centres, but the time's right edge).
pub(crate) struct Cells {
    pub title: (f32, f32),
    pub album: Option<(f32, f32)>,
    pub star: f32,
    pub dur: f32,
    pub more: f32,
}

pub(crate) fn cells(row: Rect, look: Look) -> Cells {
    let more = row.max.x - 20.;
    let dur = more - 26.;
    let star = dur - 72.;
    let x = row.min.x + 10. + if look.cover_w > 0. { look.cover_w + 12. } else { 34. };
    let w = (star - 28. - x).max(0.);
    if look.album && row.width() >= ALBUM_COL + 20. {
        let tw = (w - 20.) * 0.56;
        return Cells { title: (x, tw), album: Some((x + tw + 20., w - 20. - tw)), star, dur, more };
    }
    Cells { title: (x, w), album: None, star, dur, more }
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
    /// The services among the rows' that are off here.
    off: Vec<String>,
    clicked: Option<usize>,
    play: Option<usize>,
    menu: Option<(egui::Pos2, usize)>,
    artist: Option<String>,
    playing: bool,
    like: Option<usize>,
    /// The row a drag began on.
    drag: Option<usize>,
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
        self.drag = self.drag.or(o.drag);
        self.playing |= o.playing;
        self.table |= o.table;
    }
}

/// Centre of the number slot from the column's left edge; the number, play icon and equaliser all sit on it.
const NUM_X: f32 = 17.;
/// Height of the "Disc N" divider above the first song of each disc.
pub(crate) const DISC_H: f32 = 34.;

/// Indices where a new disc starts, when the list spans more than one; none otherwise.
pub(crate) fn disc_breaks(tracks: &[Track]) -> Vec<usize> {
    let multi = tracks.iter().filter_map(|t| t.disc).any(|d| tracks.iter().any(|t| t.disc.is_some_and(|e| e != d)));
    if !multi {
        return vec![];
    }
    (0..tracks.len()).filter(|&i| tracks[i].disc.is_some() && (i == 0 || tracks[i - 1].disc != tracks[i].disc)).collect()
}

/// Three bars with their left edge at `x`, bottoms at `cy + 6`; bouncing while `playing`, otherwise static.
pub(crate) fn equaliser(p: &Painter, x: f32, cy: f32, time: f32, playing: bool, col: Color32) {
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

/// A turning icon `dt` seconds on, as (turns, speed, where it stops): it winds up to an even pace while `busy`, then rolls
/// out to the end of a turn, a hair past it and back.
fn turned((at, v, to): (f32, f32, f32), busy: bool, dt: f32) -> (f32, f32, f32) {
    const PACE: f32 = 1.15;
    if busy {
        let v = v + (PACE - v) * (1. - (-dt / 0.18).exp());
        return ((at + v * dt).fract(), v, 0.);
    }
    if at == 0. && v == 0. {
        return (0., 0., 0.);
    }
    // Chosen once, as it starts to stop: the end of this turn, or of the next with too little left to lose its speed in.
    let to = if to > 0. { to } else if at + v * 0.16 > 1. { 2. } else { 1. };
    let (k, c) = (70., 13.);
    let (mut x, mut s) = (at, v);
    for _ in 0..4 {
        s += (k * (to - x) - c * s) * dt / 4.;
        x += s * dt / 4.;
    }
    if (to - x).abs() < 0.002 && s.abs() < 0.03 { (0., 0., 0.) } else { (x, s, to) }
}

/// An icon that turns while `busy` (dimmed instead with reduced motion). `key` tells one page's from another's; `base` and
/// `scale` as in `icon_scaled`.
pub(crate) fn turning_icon(ui: &egui::Ui, key: &str, uri: &'static str, center: egui::Pos2, base: f32, scale: f32, color: Color32, busy: bool) {
    let load = egui::Vec2::splat(base);
    let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(uri).fit_to_exact_size(load).load_for_size(ui.ctx(), load) else { return };
    let id = egui::Id::unique(("turn", key));
    let still = crate::gfx::reduced_motion();
    let was: (f32, f32, f32) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let now = if still { (0., 0., 0.) } else { turned(was, busy, ui.input(|i| i.stable_dt).min(0.05)) };
    let at = now.0;
    ui.data_mut(|d| d.insert_temp(id, now));
    if now != (0., 0., 0.) || (busy && !still) {
        ui.ctx().request_repaint();
    }
    let mut mesh = egui::Mesh::with_texture(texture.id);
    mesh.add_rect_with_uv(Rect::from_center_size(center, load * scale), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), color.gamma_multiply(if busy && still { 0.4 } else { 1. }));
    mesh.rotate(egui::emath::Rot2::from_angle(at * std::f32::consts::TAU), center);
    ui.painter().add(mesh);
}

/// Indices into `tracks` of the rows to show: those matching every word of `query` (in the title, artists or album),
/// ordered by `sort` = (column: 1 title, 2 artist, 3 album, 4 time; ascending), case-insensitively; blanks first when ascending.
pub(crate) fn view(tracks: &[Track], query: &str, sort: Option<(usize, bool)>) -> Vec<usize> {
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

/// Where a page keeps the slot for its light, painted beneath a list that is drawn before the header knows how far it has scrolled.
pub(crate) fn light_bed() -> egui::Id {
    egui::Id::NULL.with("page-light")
}

fn lit_id() -> egui::Id {
    egui::Id::NULL.with("page-lit")
}

/// Height of the artist's banner, from the top of the page.
fn banner_h(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() * 0.46).clamp(270., 420.)
}

impl App {
    /// Background colour of the desktop page canvas (`s0` dark / `s1` light full-bleed when liquid glass is on, `s1` card otherwise).
    pub(crate) fn page_bg(&self) -> Color32 {
        if crate::glass::liquid_on() && self.t.dark { self.t.s0 } else { self.t.s1 }
    }

    /// Top inset reserved for the floating glass toolbar over full-bleed desktop pages.
    pub(crate) fn page_top_inset(&self) -> f32 {
        if crate::glass::liquid_on() && !crate::phone::is_phone() { crate::app::TB_H + 4. } else { 0. }
    }

    /// A detail page's header: its height, the size of its picture, and the artist's banner when there is one to show.
    pub(crate) fn hero_box(&self, ctx: &egui::Context, card: Rect) -> (f32, f32, Option<String>) {
        let w = card.width() - 2. * page_x();
        let kind = self.sel.as_ref().map_or("", |s| s.0);
        if let (Route::Artist, true, Some((kind, id))) = (self.route, self.opts.artist_banner, &self.sel) {
            if let Some(b) = self.data.detail(ctx, kind, id).ready().and_then(|d| d.item.banner.clone()).filter(|b| !crate::gfx::banner_broken(ctx, b, vec2(card.width(), banner_h(ctx)))) {
                let side = (w * 0.17).clamp(112., 148.);
                return (banner_h(ctx) - 96. + side, side, Some(b));
            }
        }
        let side = if matches!(kind, "artists" | "local-artist") { (w * 0.24).clamp(140., 216.) } else { (w * 0.29).clamp(160., crate::gfx::PAGE_COVER) };
        (self.page_top_inset() + 32. + side, side, None)
    }

    /// The cover of the card the open page came from, or a radio's first one.
    pub(crate) fn peek_cover(&self) -> Option<String> {
        let (kind, id) = self.sel.as_ref()?;
        let card = self.peek.as_ref().filter(|i| i.id == *id && !(*kind == "artists" && id.starts_with("UC"))).and_then(|i| i.thumbnail.clone());
        card.or_else(|| self.data.radio_cover(id))
    }

    /// The open page's cover is the one at `url` from here on. It carries on from the one its slot had: an earlier one of the
    /// page itself, the card's (whether or not there was time for a skeleton), or a skeleton's stand-in.
    pub(crate) fn hand_over(&mut self, ctx: &egui::Context, url: &str) {
        let of = self.shown_cover.take().filter(|s| s.0 == self.sel);
        if of.as_ref().is_none_or(|s| s.1 != url) {
            let had = of.map(|s| s.1).or_else(|| self.peek_cover());
            let bare = self.loading.as_ref().is_some_and(|l| l.0 == self.sel && l.1 + 1 >= ctx.cumulative_pass_nr());
            if had.is_some() || bare {
                crate::gfx::continue_as(ctx, had.as_deref().filter(|h| !h.is_empty()), url);
            }
        }
        self.shown_cover = Some((self.sel.clone(), url.to_owned()));
    }

    /// A radio's cover comes while its page is open, so every change of it is handed over, from the loading slot too (noted
    /// as an empty address).
    pub(crate) fn radio_hand_over(&mut self, ctx: &egui::Context, url: Option<&str>) {
        match url {
            Some(u) => self.hand_over(ctx, u),
            None => self.shown_cover = Some((self.sel.clone(), String::new())),
        }
    }

    /// The app's theme with the accent taken from the open page's cover.
    fn page_accent(&mut self, ctx: &egui::Context) -> crate::theme::Theme {
        let url = match &self.sel {
            Some(("song", _)) => self.song.as_ref().and_then(|s| s.thumbnail.clone()),
            Some((kind, id)) => {
                let (ready, radio) = (self.data.detail(ctx, kind, id).ready(), crate::data::is_radio(id));
                let url = ready.as_ref().map_or_else(|| self.peek_cover(), |d| d.item.thumbnail.clone());
                if radio {
                    self.radio_hand_over(ctx, url.as_deref());
                } else if let Some(u) = url.as_deref().filter(|_| ready.is_some()) {
                    self.hand_over(ctx, u);
                }
                url
            }
            None => None,
        };
        let p = self.page_theme(ctx, url.as_deref());
        crate::theme::Theme { ax: p.ax, on_ax: p.on_ax, ..self.t }
    }

    /// Notes that the page has light (or a banner) behind its content this frame.
    pub(crate) fn mark_lit(ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(lit_id(), pass));
    }

    /// Desktop glass with light behind the content: edges must fade the content itself, as a strip of page colour would
    /// show as a dark band. Last frame's counts, since album and artist pages draw their list before their light.
    pub(crate) fn lit_glass(ctx: &egui::Context) -> bool {
        crate::glass::liquid_on() && !crate::phone::is_phone() && ctx.data(|d| d.get_temp::<u64>(lit_id())).is_some_and(|p| p + 1 >= ctx.cumulative_pass_nr())
    }

    /// Depth of the fade under the floating toolbar, over a view `h` tall.
    fn top_fade_h(&self, h: f32) -> f32 {
        (self.page_top_inset() + 20.).min(h * 0.45)
    }

    /// Scroll edge fades for desktop pages: a softer, deeper top feather when content scrolls behind the floating glass toolbar.
    pub(crate) fn page_scroll_fades<R>(&self, ui: &egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
        let bg = self.page_bg();
        if !crate::glass::liquid_on() || crate::phone::is_phone() {
            return scroll_fades(ui, out, bg);
        }
        let (r, y) = (out.inner_rect, out.state.clamped_offset().y);
        let ctx = ui.ctx();
        let top = ctx.calm_bool(out.id.with("fade-top"), y > 2.0, 0.16);
        let bottom = ctx.calm_bool(out.id.with("fade-bottom"), y + r.height() < out.content_size.y - 0.5, 0.15);
        let h = self.top_fade_h(r.height());
        if let Some(bed) = ctx.data(|d| d.get_temp::<egui::layers::ShapeIdx>(light_bed())).filter(|_| Self::lit_glass(ctx)) {
            // Past the light's, the mark's, the banner's and the fade's own two slots everything is content.
            if crate::fade_gl::strips(ui, egui::layers::ShapeIdx(bed.0 + 3), r, [h, 44.], [top, bottom]) {
                return;
            }
            return crate::gfx::fade_content(ui, bed.0 + 5, r, [h, 44., 0., 0.], [top, bottom, 0., 0.]);
        }
        let p = ui.painter();
        if top > 0. {
            let strip = Rect::from_min_size(r.min, egui::vec2(r.width(), h));
            crate::finish::paint_bg(p, fade_v(strip, bg.gamma_multiply(top * 0.92), Color32::TRANSPARENT), bg);
        }
        if bottom > 0. {
            let strip = Rect::from_min_max(egui::pos2(r.min.x, r.max.y - 44.), r.max);
            crate::finish::paint_bg(p, fade_v(strip, Color32::TRANSPARENT, bg.gamma_multiply(bottom)), bg);
        }
    }

    /// Shared page shell for every route: full-bleed edge-to-edge canvas when liquid glass is on, or rounded tonal card otherwise.
    pub fn page(&mut self, ui: &mut egui::Ui, card: Rect) {
        self.pl_ctx = None; // set again below by a playlist page the user can edit
        self.song_to_album(ui.ctx());
        if crate::phone::is_phone() && self.phone_page(ui, card) {
            return;
        }
        let t = self.t;
        let liquid = crate::glass::liquid_on();
        let mut owned = App::region(ui, if liquid { card } else { card.expand(40.) });
        let ui = &mut owned;
        let p = ui.painter().clone();

        if !liquid {
            // Card: shadow outside, panel fill and rounded clip inside.
            shadow(&p, card, 18., 10, 32, 61);
            p.rect_filled(card, rad(18.), t.s1);
        }
        let mut ui = App::region(ui, card);
        let ui = &mut ui;
        let p = ui.painter().clone();

        // Slots beneath the content: the page's light, the window-opacity mark (over the light, under the picture), then an artist's banner.
        let bed = p.add(egui::Shape::Noop);
        let mark = p.add(egui::Shape::Noop);
        if crate::finish::alpha() < 1. {
            let win = ui.ctx().content_rect();
            let mut wp = p.clone();
            wp.set_clip_rect(win);
            wp.set(mark, crate::finish::mark_background(&wp, win));
        }
        p.add(egui::Shape::Noop);
        // Two more for `fade_gl`, over all of those.
        p.add(egui::Shape::Noop);
        p.add(egui::Shape::Noop);
        ui.ctx().data_mut(|d| d.insert_temp(light_bed(), bed));
        match self.route {
            Route::Album | Route::Artist if self.sel.is_some() => {
                let (kind, id) = self.sel.clone().unwrap();
                self.t = self.page_accent(ui.ctx());
                self.live_detail(ui, card, kind, &id);
                self.t = t;
            }
            Route::Discography if self.sel.is_some() => {
                let id = self.sel.clone().unwrap().1;
                self.discography_page(ui, card, &id);
            }
            Route::LibraryTracks if self.sel.is_some() => {
                let id = self.sel.clone().unwrap().1;
                self.library_tracks_page(ui, card, &id);
            }
            Route::History => {
                let from = crate::gfx::mark(ui);
                self.stats_page(ui, card);
                crate::onboarding::settle(ui, from, card);
            }
            Route::Downloads => self.offline_page(ui, card),
            Route::Local => self.local_page(ui, card),
            r => self.plain(ui, card, r),
        }
        if !liquid {
            round_corners_shadowed(&p, card, 18., t.s0, 10, 32, 61);
        }
    }

    /// Plain header (title + subtitle) over a track table, a card grid, or a placeholder.
    fn plain(&mut self, ui: &mut egui::Ui, card: Rect, r: Route) {
        if r == Route::Search {
            return self.search_page(ui, card);
        }
        let t = self.t;
        let p = ui.painter().clone();
        let inset = self.page_top_inset();
        let shelf = self.sel.as_ref().map(|s| s.1.clone()).unwrap_or_default();
        let (title, sub) = match r {
            Route::Home => ("Home", ""),
            Route::Shelf => (shelf.as_str(), ""),
            Route::Local => ("Local Music", ""),
            Route::Album => ("Album", ""),
            Route::Artist => ("Artist", ""),
            Route::Settings => ("Settings", ""),
            _ => ("Spotify import", "Your Spotify playlists"),
        };
        // Home draws its own header inside its scroll area so it scrolls with the feed.
        let home = r == Route::Home;
        let y0 = card.min.y + inset;
        if !home {
            trunc(&p, pos2(card.min.x + page_x(), y0 + 30. + if inset > 0. { 0. } else { 8. }), card.width() - 2. * page_x(), title, font_w(26., Weight::Bold), t.tx);
            trunc(&p, pos2(card.min.x + page_x(), y0 + 58. + if inset > 0. { 0. } else { 8. }), card.width() - 2. * page_x(), sub, font(13.), t.tm);
        }
        let top = if home { card.min.y } else { y0 + if inset > 0. { 82. } else { 90. } };
        match r {
            Route::Import => self.import_page(ui, card, top),
            Route::Local => {}
            Route::Album => self.note(ui, card, top, "Pick an album from Home, Search or your library."),
            Route::Artist => self.note(ui, card, top, "Pick an artist from Home, Search or your library."),
            Route::Home => self.home_page(ui, card, top),
            Route::Shelf => self.shelf_page(ui, card, top),
            // A window of its own on a computer, see `settings_window`.
            Route::Settings => {}
            _ => {}
        }
    }

    fn bone(&self, ui: &egui::Ui, x: f32, y: f32, w: f32, h: f32) {
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, h)), rad(h / 2.), self.t.s2);
    }

    /// Track-row placeholders from `y` to the bottom of the card, laid out like the real rows.
    fn row_bones(&self, ui: &egui::Ui, card: Rect, y: f32) {
        let rh = if self.opts.compact { 34. } else { ROW_H };
        let (mut y, mut i) = (y, 0);
        while y + rh <= card.max.y {
            let k = [0.4, 0.28, 0.45, 0.32, 0.22][i % 5];
            let row = Rect::from_min_max(pos2(card.min.x + page_x() - 10., y), pos2(card.max.x - page_x() + 10., y + rh));
            let (c, cy) = (cells(row, Look { cover_w: 0., open: false, album: false }), row.center().y);
            self.bone(ui, row.min.x + NUM_X - 5., cy - 3., 10., 6.);
            self.bone(ui, c.title.0, cy - 5., c.title.1 * k, 10.);
            self.bone(ui, c.dur - 28., cy - 5., 28., 10.);
            y += rh;
            i += 1;
        }
    }

    /// An album, playlist or artist page while it loads: the real hero from what the opened card already told us, then placeholder rows.
    pub fn detail_skeleton(&mut self, ui: &mut egui::Ui, card: Rect, kind: &str, title: &str, cover: Option<&str>, sub: &str) {
        let (head, round) = match kind { "artists" => ("Artist", true), "playlists" | "spotify" => ("Playlist", false), _ => ("Album", false) };
        let hero_h = self.hero_box(ui.ctx(), card).0;
        self.loading = Some((self.sel.clone(), ui.ctx().cumulative_pass_nr()));
        self.hero(ui, card, round, head, title, &[], sub, cover, &[], None, 0.);
        if kind == "artists" {
            return self.cards_skeleton(ui, card, card.min.y + hero_h, 1);
        }
        self.row_bones(ui, card, card.min.y + hero_h + HEAD);
    }

    /// `rows` rows of cover-and-two-lines cards on the full-shelf grid; 0 for as many as fit.
    fn cards_skeleton(&self, ui: &egui::Ui, card: Rect, top: f32, rows: usize) {
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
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
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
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
        self.bone(ui, card.min.x + page_x(), top + 50., 280., 36.);
        self.row_bones(ui, card, top + 110.);
    }

    /// Scroll-away full hero with seamless wash/banner, plus a floating frosted sticky bar once scrolled past it.
    /// `save` is (kind, id, saved) when the page can be added to the library. `off` is how far the page below has scrolled.
    pub fn hero(&mut self, ui: &mut egui::Ui, card: Rect, round: bool, _kicker: &str, title: &str, by: &[Credit], sub: &str, cover_url: Option<&str>, tracks: &[Track], save: Option<(&'static str, &str, bool)>, off: f32) {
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
        let (hero_h, side, banner) = self.hero_box(ui.ctx(), card);
        let badge = match page_item.as_ref() {
            Some(i) if i.r#type == "playlist" => crate::live::list_badge(&i.id),
            None if self.route == Route::Downloads => crate::live::list_badge(crate::library::OFFLINE),
            _ => None,
        };
        let searchable = matches!(self.route, Route::Downloads | Route::Album | Route::Local) && tracks.len() > 1;
        let inset = self.page_top_inset();
        let bar_a = tween(ui.ctx(), ui.scope_id().with("hero-bar"), if off > hero_h - 72. - inset { 1. } else { 0. }, if reduced_motion() { 0. } else { 0.22 }, |t| bezier(0.22, 1., 0.36, 1., t));

        // The page's light, under the list too. A banner has it come up from where the picture starts to dissolve.
        let liquid_bleed = crate::glass::liquid_on() && !crate::phone::is_phone();
        if let Some(bed) = ui.ctx().data(|d| d.get_temp(light_bed())).filter(|_| liquid_bleed || self.opts.viz_ambient) {
            let top = card.min.y - off + banner.as_ref().map_or(0., |_| banner_h(ui.ctx()) * 0.42);
            let url = banner.as_deref().or(cover_url).or_else(|| tracks.first().and_then(|t| t.thumbnail.as_deref()));
            // The last page's light stays until a page still loading knows what lights it.
            let last = self.loading.as_ref().is_some_and(|l| l.1 == ui.ctx().cumulative_pass_nr()).then(|| self.g.lit_by()).flatten();
            let area = if liquid_bleed { ui.ctx().content_rect() } else { card };
            self.page_light(ui, Some(bed), area, top, url.or(last.as_deref()));
        }

        // A banner would be banded by painted fades just as the light is.
        if banner.is_some() && liquid_bleed {
            Self::mark_lit(ui.ctx());
        }
        // Scrolled under the toolbar, the header fades like the list (which `page_scroll_fades` did).
        let lit = Self::lit_glass(ui.ctx());
        let scrolled = ui.ctx().calm_bool(ui.scope_id().with("hero-fade"), off > 2., 0.16);
        let fade_h = self.top_fade_h(card.height());

        // 1. Full hero scrolling away with the page.
        if off < hero_h + 16. {
            let y0 = card.min.y - off;
            let full = Rect::from_min_size(pos2(card.min.x, y0), vec2(card.width(), hero_h));
            let win = ui.ctx().content_rect();
            let wash_rect = if liquid_bleed {
                Rect::from_min_size(pos2(win.min.x, y0), vec2(win.width(), hero_h))
            } else {
                full
            };
            let mut wui = ui.new_child(egui::UiBuilder::new().id_salt("hero-wash").max_rect(wash_rect));
            wui.set_clip_rect(if liquid_bleed { win } else { card.intersect(ui.clip_rect()) });
            if let Some(url) = &banner {
                let r = wash_rect.with_max_y(y0 + banner_h(ui.ctx()));
                let (cover, up) = crate::gfx::cover_layers(wui.ctx(), url, r.size());
                // Solid to 42% down, then it dissolves into the page's light instead of ending on it.
                let dissolving = |l: crate::gfx::Layer, uv: Rect, ink: Color32| {
                    let (y, v) = (egui::lerp(r.y_range(), 0.42), egui::lerp(uv.y_range(), 0.42));
                    let ink = |m: f32| ink.gamma_multiply(m * l.share(m));
                    let mut m = crate::gfx::faded(l.tex, r.with_min_y(y), uv.with_min_y(v), ink);
                    m.add_rect_with_uv(r.with_max_y(y), uv.with_max_y(v), ink(1.));
                    egui::Shape::from(m)
                };
                // The page's own colour underneath hides where the light starts.
                let page = egui::TextureId::default();
                let blobs = crate::gfx::blobs(&wui, 0).id();
                let (aspect, layers) = cover.unwrap_or((1., vec![]));
                let shapes = crate::gfx::stack([(page, 1.), (blobs, 0.7 * up)].into_iter().chain(layers)).into_iter().map(|l| match l.tex {
                    tex if tex == page => dissolving(l, Rect::from_min_max(egui::epaint::WHITE_UV, egui::epaint::WHITE_UV), self.page_bg()),
                    tex if tex == blobs => dissolving(l, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE),
                    _ => dissolving(l, crate::gfx::crop_uv(aspect, r.width() / r.height()), Color32::WHITE),
                });
                let shapes = egui::Shape::Vec(shapes.collect());
                // Under the content on glass, so the list's fades leave it be.
                match ui.ctx().data(|d| d.get_temp::<egui::layers::ShapeIdx>(light_bed())).filter(|_| liquid_bleed) {
                    Some(bed) => wui.painter().set(egui::layers::ShapeIdx(bed.0 + 2), shapes),
                    None => drop(wui.painter().add(shapes)),
                }
            }

            // When the sticky bar is active, clip the hero child UI below it so clicks on the bar never hit the hero underneath.
            let hero_clip = if bar_a > 0.5 {
                Rect::from_min_max(pos2(card.min.x, card.min.y + inset + HERO_MIN), card.max)
            } else {
                card
            }
            .intersect(ui.clip_rect());
            let mut hui = ui.new_child(egui::UiBuilder::new().id_salt("hero-full").max_rect(full));
            hui.set_clip_rect(hero_clip);
            let start = crate::gfx::mark(&hui).0;
            self.hero_full(&mut hui, card, full, (round, side, banner.is_none()), title, by, sub, cover_url, badge, tracks, save, &page_item);
            if lit {
                crate::gfx::fade_content(&hui, start, card, [fade_h, 0., 0., 0.], [scrolled, 0., 0., 0.]);
            }
        }

        // 2. Solid sticky bar (or floating rounded glass bar below the floating top toolbar when liquid glass is on).
        if bar_a > 0.01 {
            let dy = -6. * (1. - bar_a);
            let liquid = crate::glass::liquid_on();
            let bar = if liquid {
                Rect::from_min_size(pos2(card.min.x + 16., card.min.y + inset + 4. + dy), vec2((card.width() - 32.).max(80.), HERO_MIN - 8.))
            } else {
                Rect::from_min_size(pos2(card.min.x, card.min.y + dy), vec2(card.width(), HERO_MIN))
            };
            let saved_t = self.t;
            if liquid {
                crate::glass::new_layer(ui.ctx());
                let bd = crate::liquid::surface_adaptive(
                    ui.painter(),
                    &t,
                    ui.scope_id().with("hero-sticky"),
                    bar,
                    crate::glass::rounded((bar.width(), bar.height()), 20.),
                    20.,
                    crate::liquid::MaterialKind::Regular,
                    bar_a,
                    None,
                    None,
                    true,
                );
                self.t = bd.ink_theme(&t);
            } else {
                let [r, g, b, _] = t.s1.to_array();
                ui.painter().rect_filled(bar, rad(0.), Color32::from_rgba_unmultiplied(r, g, b, (255. * bar_a).round() as u8));
                ui.painter().line_segment(
                    [pos2(bar.min.x, bar.max.y - 0.5), pos2(bar.max.x, bar.max.y - 0.5)],
                    egui::Stroke::new(1., t.edge().gamma_multiply(bar_a)),
                );
            }
            let mut bui = ui.new_child(egui::UiBuilder::new().id_salt("hero-bar").max_rect(bar));
            bui.set_clip_rect(bar.intersect(card).intersect(ui.clip_rect()));
            bui.set_opacity(bar_a);
            if liquid {
                bui.interact(bar, bui.scope_id().with("hero-sticky-block"), egui::Sense::click_and_drag());
                crate::liquid::with_on_glass(true, || {
                    self.hero_bar(&mut bui, bar, round, title, by, sub, cover_url, badge, tracks, &page_item, searchable && off > hero_h - inset);
                });
                self.t = saved_t;
            } else {
                self.hero_bar(&mut bui, bar, round, title, by, sub, cover_url, badge, tracks, &page_item, searchable && off > hero_h - inset);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hero_full(&mut self, ui: &mut egui::Ui, card: Rect, full: Rect, (round, side, lit): (bool, f32, bool), title: &str, by: &[Credit], sub: &str, cover_url: Option<&str>, badge: Option<&'static str>, tracks: &[Track], save: Option<(&'static str, &str, bool)>, page_item: &Option<Item>) {
        let t = self.t;
        let p = ui.painter().clone();
        let wash_hit = ui.interact(full, ui.scope_id().with("wash"), egui::Sense::click());
        if let (true, Some(it), Some(pos)) = (wash_hit.menu_click(), page_item, wash_hit.interact_pointer_pos()) {
            self.ctx_menu = Some((pos, Target::Item(it.clone())));
        }

        // A video's wide thumbnail keeps its shape instead of being cropped square.
        let wide = cover_url.filter(|_| !round).and_then(|u| wide_aspect(ui.ctx(), u, vec2(side, side))).filter(|a| *a > 1.3);
        let art = Rect::from_min_size(pos2(card.min.x + page_x(), full.max.y - side), vec2((side * wide.unwrap_or(1.)).min(card.width() * 0.45), side));
        let ar = if round { side / 2. } else { 12. };
        // The cover lights the page around it; over a banner the banner does that.
        if let Some(u) = cover_url.filter(|_| lit && self.opts.tint) {
            let k = crate::gfx::cover_shown(ui.ctx(), u, art.size());
            if let Some(tex) = self.g.card_backdrop(ui.ctx(), u, Some(!t.dark)) {
                cover_glow(&p, tex, art, k.min(self.g.art_in(ui.ctx(), u)) * if t.dark { 0.9 } else { 0.6 });
            }
        }
        // While the picture is enlarged it has left its slot; the viewer flies back to wherever the slot is now.
        match self.viewer.as_mut().filter(|v| Some(v.url.as_str()) == cover_url) {
            Some(v) => (v.from, v.radius) = (art, ar),
            None => {
                if let Some(it) = page_item.as_ref().filter(|i| cover_url.is_none() && badge.is_none() && i.r#type == "playlist" && self.can_image(i)) {
                    self.no_cover(ui, art, ar, &it.id);
                } else {
                    shadow(&p, art, ar, 12, 36, 77);
                    self.thumb_l(ui, cover_url, art, ar, false, badge);
                }
            }
        }
        let edit = page_item.as_ref().is_some_and(|i| self.editing(&i.id));
        let ek = page_item.as_ref().filter(|i| i.r#type == "playlist").map_or(0., |i| self.edit_k(ui.ctx(), &i.id));
        if edit && cover_url.is_some() {
            self.edit_cover(ui, art, ar);
        } else if let Some(url) = cover_url.filter(|u| matches!(self.route, Route::Album | Route::Artist) && cover_aspect(ui.ctx(), u, art.size()).is_some()) {
            let hit = press(ui, "hero-art", art);
            if hit.clicked() {
                self.open_viewer(ui.ctx(), url, title, art, ar);
            }
            if let (true, Some(it), Some(pos)) = (hit.menu_click(), page_item, hit.interact_pointer_pos()) {
                self.ctx_menu = Some((pos, Target::Item(it.clone())));
            }
        }
        let cw = card.width() - 2. * page_x();
        let mx = art.max.x + (cw * 0.034).clamp(22., 40.);
        let right = card.max.x - page_x();
        let mw = (right - mx).max(0.);
        const PLAY_H: f32 = 42.;
        let ay = art.max.y - PLAY_H;
        let by_y = ay - 20. - 12.;
        let title_f = font_w((cw * 0.048).clamp(28., 46.), Weight::Bold);
        let g = if edit { p.layout(self.draft(false).to_owned(), title_f.clone(), t.tx, mw) } else { wrapped(&p, title, title_f.clone(), t.tx, mw, 2) };
        let title_b = if by.is_empty() && sub.is_empty() { ay - 16. } else { by_y - 19. };
        // The user's own words about a playlist, where they fit beside the cover.
        let about = page_item.as_ref().filter(|i| i.r#type == "playlist").and_then(|i| self.data.detail(ui.ctx(), "playlists", &i.id).ready()?.about());
        let describe = edit && page_item.as_ref().is_some_and(|i| self.sources.can(i.source.as_deref().unwrap_or("yt"), "playlist_describe"));
        // Editing, the title makes room for the description's field under it, and goes back after.
        let can_about = page_item.as_ref().is_some_and(|i| i.r#type == "playlist" && self.owns(i) && self.sources.can(i.source.as_deref().unwrap_or("yt"), "playlist_describe"));
        let about = about.filter(|_| title_b - 26. - g.size().y > art.min.y - 12.);
        let words = if edit { self.draft(true).to_owned() } else { about.clone().unwrap_or_default() };
        let about_h = p.layout(if words.is_empty() { "A".into() } else { words }, font(14.), t.tm, mw).size().y;
        let up = egui::lerp(if about.is_some() { 28. } else { 0. }..=if can_about { 23. + about_h } else if about.is_some() { 28. } else { 0. }, ek);
        if describe {
            self.edit_text(ui, true, Rect::from_min_size(pos2(mx, title_b - egui::lerp(1.5..=4., ek) - about_h), vec2(mw, about_h)), font(14.), t.tm);
        } else {
            if can_about {
                crate::playlist::field_left(ui, &t, Rect::from_min_size(pos2(mx, title_b - egui::lerp(1.5..=4., ek) - about_h), vec2(mw, about_h)), true, ek);
            }
            if let Some(a) = &about {
                trunc(&p, pos2(mx, title_b - 10.), mw, a, font(14.), t.tm);
            }
        }
        let title_b = title_b - up;
        let at = pos2(mx, title_b - g.size().y);
        if edit {
            self.edit_text(ui, false, Rect::from_min_size(at, vec2(mw, g.size().y)), title_f, t.tx);
        } else {
            crate::playlist::field_left(ui, &t, Rect::from_min_size(at, vec2(mw, g.size().y)), false, ek);
            p.galley(at, g, t.tx);
        }

        // Metadata row: artist avatar + clickable artist link + · + sub.
        let line = credit_line(by);
        let name = Some(line.as_str()).filter(|_| !by.is_empty());
        let aid = by.first().and_then(|c| c.1.as_deref());
        let mut x = mx;
        if let Some(n) = name {
            let nf = font_w(14., Weight::Semi);
            let ax0 = x;
            let own = page_item.as_ref().and_then(|i| i.author_avatar.clone());
            if own.is_some() || aid.is_some() || page_item.as_ref().is_some_and(|i| i.author.is_some()) {
                let pic = own.or_else(|| self.data.detail(ui.ctx(), "artists", aid?).ready().and_then(|d| d.item.thumbnail.clone()));
                self.avatar(ui, pic.as_deref(), pos2(x + 12., by_y), 12., Some(n));
                x += 33.;
            }
            let r = trunc(&p, pos2(x, by_y), (right - x).max(0.), n, nf.clone(), t.tx);
            for (link, i, id) in crate::player::artist_spans(&p, r, nf, by) {
                // The avatar is part of the first name's link.
                let area = if i == 0 { Rect::from_min_max(pos2(ax0, link.min.y), link.max) } else { link };
                let hit = ui.interact(area.expand2(vec2(2., 4.)), ui.scope_id().with(("hero-artist", i)), egui::Sense::click());
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    p.line_segment([link.left_bottom() + vec2(0., 1.), link.right_bottom() + vec2(0., 1.)], (1., t.tx));
                }
                if hit.clicked() {
                    self.open_artist(&id);
                }
            }
            x = r.max.x + 9.;
        }
        trunc(&p, pos2(x, by_y), (right - x).max(0.), sub, font(13.5), t.tm);

        if edit {
            return self.edit_actions(ui, mx, ay, PLAY_H);
        }
        // Coming back in after editing.
        if ek > 0. {
            ui.set_opacity(1. - ek);
        }
        let p = ui.painter().clone();
        // Play is the one filled button; everything else is an icon that says what it does when pointed at.
        let ours = self.page_playing(ui.ctx(), tracks);
        let own = page_item.as_ref().filter(|i| i.r#type == "playlist" && self.owns(i)).map(|i| i.id.clone());
        // An empty one has nothing to play, only songs to be found.
        let fill = own.as_ref().filter(|_| tracks.is_empty());
        let (word, ic) = if fill.is_some() { ("Add songs", icon!("plus")) } else if ours && self.pl.playing { ("Pause", icon!("pause")) } else { ("Play", icon!("play")) };
        let play = Rect::from_min_size(pos2(mx, ay), vec2(text_w(&p, word, font_w(14., Weight::Semi)) + 58., PLAY_H));
        let r = press(ui, "play", play);
        p.rect_filled(play, rad(PLAY_H / 2.), if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else if r.hovered() { t.ax.lerp_to_gamma(t.tx, 0.12) } else { t.ax });
        icon(ui, ic, pos2(play.min.x + 25., play.center().y), 18., t.on_ax);
        p.text(pos2(play.min.x + 39., play.center().y), Align2::LEFT_CENTER, word, font_w(14., Weight::Semi), t.on_ax);
        if let (true, Some(id)) = (r.clicked(), fill) {
            self.find_songs(id, play);
        } else if r.clicked() {
            self.play_page(ui.ctx(), tracks, ours);
        }
        let is = |k: &[&str]| page_item.as_ref().is_some_and(|i| k.contains(&i.r#type.as_str()));
        let mut acts: Vec<(&str, &'static str, &str, bool)> = if fill.is_some() { vec![] } else { vec![("shuffle", icon!("shuf"), "Shuffle", false)] };
        // A radio page's own buttons, once it has songs.
        let radio = page_item.as_ref().map(|i| i.id.as_str()).filter(|id| crate::data::is_radio(id));
        let refreshing = radio.is_some_and(|id| self.data.refreshing_radio(id));
        let saving = radio.is_some_and(|id| self.data.saving_radio(id));
        if radio.is_some() && !tracks.is_empty() {
            acts.push(("keep", icon!("msave"), "Save as a playlist", false));
            acts.push(("refresh", icon!("refresh"), if refreshing { "Refreshing…" } else { "Refresh" }, false));
        }
        if radio.is_none() && fill.is_none() && is(&["album", "artist", "playlist"]) && !self.sources.with_cap("radio").is_empty() {
            acts.push(("radio", icon!("radio"), "Go to radio", false));
        }
        if self.route == Route::Artist {
            acts.push(("disco", icon!("alb"), "Discography", false));
        }
        if let Some((kind, id, saved)) = save {
            let owned = page_item.as_ref().is_some_and(|i| i.editable || i.mine) || (kind == "playlists" && self.data.library_item(id).is_some_and(|i| i.editable || i.mine));
            if !owned {
                let fav = page_item.as_ref().is_some_and(|i| i.saved.is_some());
                let tip = match (fav, saved) { (true, true) => "Remove from favourites", (true, false) => "Add to favourites", (_, true) => "Remove from library", _ => "Save to library" };
                acts.push(("save", if saved { icon!("starf") } else { icon!("star") }, tip, saved));
            }
        }
        if matches!(self.sel.as_ref().map(|s| s.0), Some("spotify")) {
            acts.push(("export", icon!("mopen"), "Export", false));
        }
        // ponytail: checks every song against the downloads each frame; cache if a huge playlist's header lags.
        if is(&["album", "playlist", "spotify"]) && tracks.iter().any(crate::downloads::can) {
            let all = tracks.iter().filter(|t| crate::downloads::can(t)).all(crate::downloads::has);
            acts.push(("download", if all { icon!("check") } else { icon!("imp") }, if all { "Remove downloads" } else { "Download" }, all));
        }
        if own.is_some() {
            acts.push(("edit", icon!("pencil"), "Edit", false));
        }
        const B: f32 = 38.;
        let mut x = play.max.x + 8.;
        let more_w = if page_item.is_some() { B + 2. } else { 0. };
        for (key, ic, tip, on) in acts {
            // What has no room is in the page's menu too.
            if x + B + more_w > right + 8. {
                break;
            }
            let c = pos2(x + B / 2., ay + PLAY_H / 2.);
            let ink = if on { t.ax } else { t.tm };
            // These two draw their own picture, for while they are busy.
            let busy = key == "refresh" || (key == "keep" && saving);
            let hit = icon_button(ui, &t, ("page", key), c, B, ic, 19., if busy { Color32::TRANSPARENT } else { ink });
            match key {
                "refresh" => turning_icon(ui, radio.unwrap_or(""), ic, c, 19., 1., ink, refreshing),
                "keep" if saving => spinner(ui.painter(), c, 9., ui.input(|i| i.time) as f32, ink),
                _ => {}
            }
            crate::tip::tip(&hit, &t, tip, false);
            x += B + 2.;
            if !hit.clicked() {
                continue;
            }
            match (key, save) {
                ("shuffle", _) => {
                    self.touch_page();
                    let here = self.origin_here(ui.ctx());
                    self.pl.play_tracks(ui.ctx(), tracks, 0, true, here);
                }
                ("radio", _) => {
                    if let Some(it) = page_item {
                        self.item_radio(ui.ctx(), it);
                    }
                }
                ("keep", _) if !saving => {
                    if let Some(id) = radio {
                        self.data.save_radio(ui.ctx(), id);
                    }
                }
                ("refresh", _) => {
                    if let Some(id) = radio {
                        self.data.refresh_radio(ui.ctx(), id);
                    }
                }
                ("disco", _) => {
                    if let Some((_, id)) = self.sel.clone() {
                        self.open(Route::Discography, Some(("discography", id)));
                    }
                }
                ("save", Some((kind, id, saved))) => self.data.save(ui.ctx(), kind, id, !saved),
                ("edit", _) => {
                    if let Some(it) = page_item {
                        self.edit_page(&it.id);
                    }
                }
                ("export", _) => self.data.export_spotify(ui.ctx(), title, tracks),
                _ => crate::downloads::toggle_all(tracks),
            }
        }
        if let Some(it) = page_item {
            let more = Rect::from_min_size(pos2(x, ay + 2.), vec2(B, B));
            let hit = icon_button(ui, &t, "page-more", more.center(), B, icon!("more"), 19., t.tm);
            crate::tip::tip(&hit, &t, "More", false);
            if hit.clicked() {
                self.toggle_menu(Some(more), (pos2(more.min.x, more.max.y + 6.), Target::Item(it.clone())));
            }
        }
    }

    /// The page's Play button: plays its songs, or pauses and resumes while one of them is up.
    fn play_page(&mut self, ctx: &egui::Context, tracks: &[Track], ours: bool) {
        if ours {
            return self.pl.toggle(ctx);
        }
        self.touch_page();
        let here = self.origin_here(ctx);
        self.pl.play_tracks(ctx, tracks, 0, false, here);
    }

    #[allow(clippy::too_many_arguments)]
    fn hero_bar(&mut self, ui: &mut egui::Ui, bar: Rect, round: bool, title: &str, by: &[Credit], sub: &str, cover_url: Option<&str>, badge: Option<&'static str>, tracks: &[Track], page_item: &Option<Item>, searchable: bool) {
        let t = self.t;
        let p = ui.painter().clone();
        let cy = bar.center().y;
        let ay = cy - 16.;

        if page_item.as_ref().is_some_and(|i| self.editing(&i.id)) {
            let l = bar.max.x - 22. - 76. - 94.;
            trunc(&p, pos2(bar.min.x + 22., cy), l - bar.min.x - 40., self.draft(false), font_w(14.5, Weight::Bold), t.tx);
            return self.edit_bar(ui, l, bar.max.x - 22., cy);
        }
        // Right-side compact controls (32px tall): Play pill, Shuffle, More, and playlist find_box.
        let ours = self.page_playing(ui.ctx(), tracks);
        let (word, ic) = if ours && self.pl.playing { ("Pause", icon!("pause")) } else { ("Play", icon!("play")) };
        let play_w = 12. + 14. + 6. + text_w(&p, word, font_w(12.5, Weight::Semi)) + 16.;
        let bar_find_w = if !searchable { 0. } else { egui::lerp(32.0..=FIND_W.min((bar.width() * 0.35).max(120.)), self.find_k(ui.ctx())) };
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
        let line = credit_line(by);
        let secondary = match Some(line.as_str()).filter(|_| !by.is_empty()) {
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
        if crate::liquid::is_on_glass() {
            let pe = crate::liquid::PressEffect::update(ui, &r, 1.0);
            let body = pe.rect;
            p.rect_filled(body, rad(body.height() * 0.5), if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax });
            icon(ui, ic, pos2(body.min.x + 19., body.center().y), 14. * pe.scale, t.on_ax);
            p.text(pos2(body.min.x + 12. + 14. + 6., body.center().y), Align2::LEFT_CENTER, word, font_w(12.5 * pe.scale, Weight::Semi), t.on_ax);
        } else {
            p.rect_filled(play, rad(16.), if r.is_pointer_button_down_on() { t.ax.gamma_multiply(0.85) } else { t.ax });
            icon(ui, ic, pos2(play.min.x + 19., cy), 14., t.on_ax);
            p.text(pos2(play.min.x + 12. + 14. + 6., cy), Align2::LEFT_CENTER, word, font_w(12.5, Weight::Semi), t.on_ax);
        }
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            self.play_page(ui.ctx(), tracks, ours);
        }
        let mut x = play.max.x + 8.;
        let shuf_hit = if crate::liquid::is_on_glass() {
            crate::liquid::desktop_icon_button(ui, &t, "bar-shuffle", Rect::from_center_size(pos2(x + 16., cy), vec2(32., 32.)), icon!("shuf"), 16., crate::liquid::MaterialKind::Regular, None, t.tm, false)
        } else {
            icon_button(ui, &t, "bar-shuffle", pos2(x + 16., cy), 32., icon!("shuf"), 16., t.tm)
        };
        if shuf_hit.clicked() {
            self.touch_page();
            let here = self.origin_here(ui.ctx());
            self.pl.play_tracks(ui.ctx(), tracks, 0, true, here);
        }
        x += 40.;
        if let Some(it) = page_item {
            let more = Rect::from_min_size(pos2(x, ay), vec2(32., 32.));
            let more_hit = if crate::liquid::is_on_glass() {
                crate::liquid::desktop_icon_button(ui, &t, "bar-more", more, icon!("more"), 16., crate::liquid::MaterialKind::Regular, None, t.tm, false)
            } else {
                icon_button(ui, &t, "bar-more", more.center(), 32., icon!("more"), 16., t.tm)
            };
            if more_hit.clicked() {
                self.toggle_menu(Some(more), (pos2(more.min.x, more.max.y + 6.), Target::Item(it.clone())));
            }
            x += 40.;
        }
        if searchable {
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
        let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
        let list = card;
        let mut lui = App::region(ui, list);
        lui.spacing_mut().item_spacing = vec2(0., 0.);
        // How the list is sorted: (column, ascending), set by the sort menu; kept per page so it survives a visit elsewhere.
        let sort_id = ui.scope_id().with(("sort", self.route, &self.sel));
        let sort: Option<(usize, bool)> = ui.ctx().data(|d| d.get_temp(sort_id)).flatten();
        if self.pick_scope != Some(sort_id) {
            self.picked.clear();
            self.pick_scope = Some(sort_id);
        }
        let find_id = self.find_id();
        let find: Find = ui.ctx().data(|d| d.get_temp(find_id)).unwrap_or_default();
        // A playlist being edited shows all its songs in its own order.
        let edit = self.sel.as_ref().is_some_and(|s| self.editing(&s.1));
        let (sort, find) = if edit { (None, Find::default()) } else { (sort, find) };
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
        let (all, n) = (order.map_or(tracks.len(), |_| usize::MAX), tracks.len());
        let breaks = if order.is_none() && self.on_album() { disc_breaks(tracks) } else { vec![] };
        // Offline listening: one chip per source (with "All" first) once the downloads come from more than one.
        let chips_id = egui::Id::unique("offline-chips");
        let (labels, cur_chip): (Vec<String>, usize) = if offline { ui.ctx().data(|d| d.get_temp(chips_id)).unwrap_or_default() } else { Default::default() };
        let chips_h = if labels.len() > 2 { CHIPS_H } else { 0. };
        let needs = if matches!(self.sel.as_ref(), Some(s) if s.0 == "playlists" && self.route == Route::Album) { self.sources.missing(tracks) } else { vec![] };
        let strip = if offline { STRIP_H + chips_h } else { needs.len() as f32 * crate::playlist::NEEDS_H };
        // An album's songs fill a wide page in two columns, read down the first and then the second; discs keep to one.
        let cols = if !covers && breaks.is_empty() && n > 3 && tr - tl >= TWO_COLS + 20. { 2 } else { 1 };
        let lines = n.div_ceil(cols);
        let hero_h = self.hero_box(ui.ctx(), card).0;
        let inset = self.page_top_inset();
        // The user's own playlist has the way to add to it beside its search; an empty one has that as its big button.
        let own = self.sel.as_ref().filter(|s| s.0 == "playlists" && self.route == Route::Album).map(|s| s.1.clone());
        let ek = own.as_ref().map_or(0., |id| self.edit_k(ui.ctx(), id));
        self.row_in = GRIP_W * ek;
        let own = own.filter(|_| all > 0).filter(|id| self.data.detail(ui.ctx(), "playlists", id).ready().is_some_and(|d| self.owns(&d.item)));
        // A lone song has nothing to sort or search.
        let head_h = if all > 1 || own.is_some() { HEAD } else { 28. };
        let base = hero_h + strip + head_h;
        let sa = ScrollArea::vertical().id_salt(("tracks", self.route, &self.sel)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let sa = match crate::gfx::page_bar_set(&lui).or_else(|| if edit { self.edit_scroll(ui.ctx(), Rect::from_min_max(pos2(card.min.x, card.min.y + inset + HERO_MIN), pos2(card.max.x, card.max.y - if self.player_open { 0. } else { 70. }))) } else { None }) {
            Some(o) => sa.vertical_scroll_offset(o),
            None => sa,
        };
        let out = sa.show_viewport(&mut lui, |ui, vp| {
            ui.add_space(hero_h);
            if offline {
                let (_, r) = ui.allocate_space(vec2(list.width(), STRIP_H));
                self.storage_strip(ui, Rect::from_min_max(pos2(tl + 10., r.min.y + 6.), pos2(tr - 10., r.max.y - 12.)));
                if chips_h > 0. {
                    let (_, r) = ui.allocate_space(vec2(list.width(), chips_h));
                    let names: Vec<&str> = labels.iter().map(String::as_str).collect();
                    let sel = self.chips(ui, "offline-src", tl + 10., r.min.y, &names, cur_chip);
                    if sel != cur_chip {
                        ui.ctx().data_mut(|d| d.insert_temp(chips_id, (labels.clone(), sel)));
                        ui.ctx().request_repaint();
                    }
                }
            }
            let (_, head) = ui.allocate_space(vec2(list.width(), head_h));
            let bar = Rect::from_min_size(pos2(tl + 10., head.min.y + 28.), vec2(tr - tl - 20., 36.));
            let mut right = bar.max.x + 8.;
            if all > 1 && !edit {
                right = self.sort_strip(ui, bar, sort_id, sort, vp.min.y <= hero_h - inset) - 4.;
            }
            if let Some(id) = own.as_ref().filter(|_| !edit) {
                let r = Rect::from_center_size(pos2(right - 18., bar.center().y), vec2(36., 36.));
                let hit = icon_button(ui, &self.t, "pl-add", r.center(), 36., icon!("plus"), 19., if self.finding(id) { self.t.tx } else { self.t.tm });
                if !self.finding(id) {
                    crate::tip::tip(&hit, &self.t, "Add songs", false);
                }
                if hit.clicked() {
                    self.find_songs(id, r);
                }
            }
            self.needs(ui, (tl + 10., tr - 10.), &needs);
            if edit {
                if n > 1 {
                    trunc(ui.painter(), pos2(tl + 10., head.min.y + 46.), tr - tl - 20., "Drag songs to reorder, click to select", font(13.5), self.t.tm.gamma_multiply(ek));
                }
                self.edit_rows(ui, (tl, tr), rh);
                if ek < 1. {
                    if let Some((kind, id)) = self.sel.clone() {
                        if let Some(p) = self.data.detail(ui.ctx(), kind, &id).ready() {
                            self.suggested(ui, (tl, tr), self.cover_row_h(), kind, &id, &p);
                        }
                    }
                }
                ui.add_space(crate::gfx::MINI_GUTTER);
                return Acts::default();
            }
            // Rows are virtualized by hand (not `show_rows`) so the footer can follow the last one.
            // Dividers make rows later than the first disc sit lower, so the range errs wide: starting as if all of them were above, ending as if none were.
            let pad = DISC_H * breaks.len() as f32;
            let (first, last) = ((((vp.min.y - base - pad).max(0.) / rh) as usize).min(lines), ((((vp.max.y - base).max(0.) / rh).ceil() as usize) + 1).min(lines));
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
                acts.merge(self.track_grid(ui, "table", tracks, w[0]..w[1], (tl, tr), rh, look, cols));
            }
            ui.add_space((lines - last) as f32 * rh + DISC_H * (breaks.len() - breaks.partition_point(|&b| b < last)) as f32);
            if n == 0 && !query.is_empty() {
                let (_, r) = ui.allocate_space(vec2(list.width(), ROW_H));
                trunc(ui.painter(), pos2(tl + 10., r.center().y), tr - tl - 20., "No songs match your search.", font(13.), self.t.tm);
            }
            if self.route == Route::Album && query.trim().is_empty() {
                if let Some((kind, id)) = self.sel.clone() {
                    if let Some(p) = self.data.detail(ui.ctx(), kind, &id).ready() {
                        self.suggested(ui, (tl, tr), self.cover_row_h(), kind, &id, &p);
                    }
                }
            }
            if let Some((artist_id, own, note)) = footer {
                self.track_footer(ui, (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16., list.width()), tracks, artist_id, own, note);
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
            acts
        });
        if edit {
            self.edit_scrolled(out.state.clamped_offset().y);
        }
        self.page_scroll_fades(&lui, &out);
        crate::gfx::page_bar(&lui, out.id, &out, card.min.y + (hero_h - out.state.clamped_offset().y).max(inset + HERO_MIN), self.t.tf);
        self.apply_acts(ui, tracks, out.inner, look);
        self.table_keys(ui, tracks);
        // A new query starts from the first match, not from wherever the full list was scrolled to.
        if !edit && find.query != find.seen {
            if out.state.clamped_offset().y > hero_h - inset - HERO_MIN {
                ui.ctx().data_mut(|d| d.insert_temp(lui.scope_id().with("page-bar-set"), hero_h - inset - HERO_MIN));
                ui.ctx().request_repaint();
            }
            ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Find>(find_id).seen = find.query.clone());
        }
        out.state.clamped_offset().y
    }

    /// Under the songs of a playlist the user can edit: songs that would fit it, each with a button that adds it. They are
    /// only asked for once the end of the list is near, and are never part of what the page plays.
    pub(crate) fn suggested(&mut self, ui: &mut egui::Ui, (l, r): (f32, f32), rh: f32, kind: &str, id: &str, page: &crate::data::Detail) {
        const AHEAD: f32 = 600.;
        if kind != "playlists" || page.tracks.is_empty() || !self.owns(&page.item) || ui.cursor().min.y > ui.clip_rect().max.y + AHEAD {
            return;
        }
        let pool = self.data.suggestions(ui.ctx(), id, &page.tracks);
        let shows = egui::Id::unique(("suggest-in", id));
        let Some(found) = pool.ready() else {
            ui.ctx().calm_bool_ease(shows, false, 0., ease_out);
            return;
        };
        // Only what the playlist's own provider holds, so that adding is instant.
        let src = page.item.source.as_deref().unwrap_or("yt");
        // Side by side where there is room, read down the first column and then the next, as an album is.
        const GAP: f32 = 44.;
        let cols = if crate::phone::is_phone() { ((r - l + GAP) / (340. + GAP)) as usize } else { ((r - l + GAP) / (380. + GAP)) as usize }.clamp(1, 3);
        let shown: Vec<Track> = crate::data::fit(&found, &page.tracks).into_iter().filter(|t| !self.sources.fits(src, std::slice::from_ref(t)).is_empty()).take(if cols == 3 { crate::data::SUGGESTED + 2 } else { crate::data::SUGGESTED }).collect();
        if shown.is_empty() {
            return;
        }
        let t = self.t;
        // In as they arrive, out while the playlist is edited, and faint while others are fetched.
        let ek = self.edit_k(ui.ctx(), id);
        let (was, seen) = (ui.opacity(), ui.ctx().calm_bool_ease(shows, true, 0.3, ease_out) * (1. - ek));
        let same = ui.ctx().calm_bool_ease(shows.with("same"), !pool.is_refreshing(), 0.25, ease_out);
        ui.set_opacity(was * seen);
        let (_, head) = ui.allocate_space(vec2(r - l, 56.));
        trunc(ui.painter(), pos2(l + 10., head.center().y + 8.), r - l - 60., "Suggested songs", font_w(17., Weight::Bold), t.tx);
        let at = pos2(r - 20., head.center().y + 8.);
        let again = press(ui, "suggest-refresh", Rect::from_center_size(at, vec2(40., 40.)));
        turning_icon(ui, "suggest-turn", icon!("refresh"), at, 18., 1., if again.hovered() { t.tx } else { t.tm }, pool.is_refreshing());
        ui.set_opacity(was * seen * egui::lerp(0.3..=1., same));
        let (mut add, mut play) = (None, None);
        let (per, cw) = (shown.len().div_ceil(cols), (r - l - GAP * (cols - 1) as f32) / cols as f32);
        let (_, grid) = ui.allocate_space(vec2(r - l, per as f32 * rh));
        for (ix, tk) in shown.iter().enumerate() {
            let row = Rect::from_min_size(pos2(l + (ix / per) as f32 * (cw + GAP), grid.min.y + (ix % per) as f32 * rh), vec2(cw, rh));
            let r = row.max.x;
            let hit = ui.interact(row, ui.scope_id().with(("suggest", ix)), egui::Sense::click());
            if ui.rect_contains_pointer(row) {
                hover_fill(ui, row.with_max_x(row.max.x + BAND_OUT), 10., &t, t.tx.gamma_multiply(0.09));
            }
            let art = Rect::from_min_size(pos2(row.min.x + 10., row.center().y - (rh - COVER_PAD) / 2.), vec2(rh - COVER_PAD, rh - COVER_PAD));
            self.thumb(ui, tk.thumbnail.as_deref(), art, 7.);
            let (x, w) = (art.max.x + 12., (r - 52. - art.max.x - 12.).max(0.));
            let col = if self.pl.is_current(tk) { t.ax } else { t.tx };
            icon(ui, icon!("sparkle"), pos2(x + 6., row.center().y - 9.), 12., t.ax);
            title_trunc(ui, ui.painter(), pos2(x + 17., row.center().y - 9.), (w - 17.).max(0.), &tk.title, font_w(14.5, Weight::Medium), col, tk.explicit.then_some((15., t.tm)));
            trunc(ui.painter(), pos2(x, row.center().y + 10.), w, &tk.artists.join(", "), font(13.), t.tm);
            let plus = icon_button(ui, &t, ("suggest-add", ix), pos2(r - 20., row.center().y), 36., icon!("plus"), 17., t.tm);
            crate::tip::tip(&plus, &t, "Add to this playlist", false);
            if plus.clicked() {
                add = Some(tk.clone());
            } else if hit.clicked() {
                play = Some(tk.clone());
            }
            if let (true, Some(pos)) = (hit.menu_click(), hit.interact_pointer_pos()) {
                self.ctx_menu = Some((pos, Target::Track(tk.clone())));
            }
        }
        ui.set_opacity(was);
        if again.clicked() {
            self.data.refresh_suggestions(ui.ctx(), id, &page.tracks, shown);
        }
        if let Some(tk) = add {
            self.data.add_to_playlist(ui.ctx(), id, &page.item.title, tk);
        }
        if let Some(tk) = play {
            self.pl.play_tracks(ui.ctx(), std::slice::from_ref(&tk), 0, false, None);
        }
    }

    /// Above a song list: how it is sorted, which opens a menu, an arrow that turns the order around, and its search at the right end (`find`: while the pinned bar has none). Returns where that starts.
    fn sort_strip(&mut self, ui: &mut egui::Ui, r: Rect, id: egui::Id, sort: Option<(usize, bool)>, find: bool) -> f32 {
        let t = self.t;
        let (col, asc) = sort.unwrap_or((0, true));
        let lw = text_w(ui.painter(), SORTS[col], font(14.));
        let mut b = Rect::from_min_size(r.min, vec2(24. + lw, r.height()));
        let hit = press(ui, "sort", Rect::from_min_max(b.min - vec2(8., 0.), b.max + vec2(4., 0.)));
        if self.ctx_menu.is_none() {
            crate::tip::tip(&hit, &t, "Sort songs", false);
        }
        let c = if hit.hovered() { t.tx } else { t.tm };
        icon(ui, SORT_ICONS[col], pos2(b.min.x + 8., b.center().y), 16., c);
        ui.painter().text(pos2(b.min.x + 24., b.center().y), Align2::LEFT_CENTER, SORTS[col], font(14.), c);
        if hit.clicked() {
            self.toggle_menu(Some(b), (b.left_bottom(), Target::Sort(id)));
        }
        if col > 0 {
            let (uri, tip) = if asc { (icon!("aup"), "Ascending") } else { (icon!("adown"), "Descending") };
            let flip = icon_button(ui, &t, "sort-dir", pos2(b.max.x + 18., b.center().y), 28., uri, 14., t.tm);
            crate::tip::tip(&flip, &t, tip, false);
            if flip.clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(id, Some((col, !asc))));
                ui.ctx().request_repaint();
            }
            b.max.x += 32.;
        }
        if find {
            let k = self.find_k(ui.ctx());
            let w = egui::lerp(36.0..=FIND_W.min(r.width() - b.width() - 24.), k);
            let right = r.max.x + 8. * (1. - k);
            self.find_box(ui, Rect::from_min_max(pos2(right - w, r.min.y), pos2(right, r.max.y)));
            return right - w;
        }
        r.max.x - 28.
    }

    pub(crate) fn disc_divider(&self, ui: &mut egui::Ui, disc: u32, (tl, tr): (f32, f32)) {
        let (_, r) = ui.allocate_space(vec2(tr - tl + 12., DISC_H));
        let (x, y) = (tl + NUM_X, r.center().y + 4.);
        icon(ui, icon!("alb"), pos2(x, y), 14., self.t.tf);
        ui.painter().text(pos2(x + 14., y), Align2::LEFT_CENTER, format!("Disc {disc}"), font_w(11.5, Weight::Semi), self.t.tf);
    }

    fn find_id(&self) -> egui::Id {
        egui::Id::unique(("find", self.route, &self.sel))
    }

    /// How far the song search has grown from its icon into its field.
    fn find_k(&self, ctx: &egui::Context) -> f32 {
        let open = ctx.data(|d| d.get_temp::<Find>(self.find_id())).is_some_and(|f| f.open);
        ctx.calm_bool_ease(self.find_id().with("grow"), open, 0.18, ease_out)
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
            // Still shrinking: keep the field's fill behind the icon.
            if r.width() > s + 0.5 {
                let bg = if crate::liquid::is_on_glass() { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 };
                ui.painter().rect_filled(r, rad(s * 0.5), bg);
            }
            let hit = if crate::liquid::is_on_glass() {
                crate::liquid::desktop_icon_button(ui, &t, "find", Rect::from_center_size(pos2(r.min.x + s / 2., r.center().y), vec2(s, s)), icon!("search"), if s <= 32. { 16. } else { 18. }, crate::liquid::MaterialKind::Regular, None, t.tm, false)
            } else {
                icon_button(ui, &t, "find", pos2(r.min.x + s / 2., r.center().y), s, icon!("search"), if s <= 32. { 16. } else { 18. }, t.tm)
            };
            if hit.clicked() {
                (f.open, f.grab) = (true, true);
            }
        } else {
            if std::mem::take(&mut f.grab) {
                ui.memory_mut(|m| m.request_focus(id));
            }
            let on_glass = crate::liquid::is_on_glass();
            let fr = r.height() * 0.5;
            let bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s2 };
            ui.painter().rect_filled(r, rad(fr), bg);
            if ui.memory(|m| m.has_focus(id)) {
                focus_edge(ui.painter(), r, rad(fr), &t);
            }
            icon(ui, icon!("search"), pos2(r.min.x + 18., r.center().y), 16., t.tm);
            let edit = Rect::from_min_max(pos2(r.min.x + 34., r.min.y), pos2((r.max.x - 12.).max(r.min.x + 35.), r.max.y));
            // A child ui: `put` on the page's own would move its cursor and pull the list up.
            let mut field = ui.new_child(egui::UiBuilder::new().max_rect(edit));
            field.set_clip_rect(r.intersect(ui.clip_rect()));
            let te = field.put(edit, egui::TextEdit::singleline(&mut f.query).id(id).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER)
                .font(font(12.5)).hint_text(egui::RichText::new("Find a song").color(t.tm)).desired_width(edit.width()));
            crate::phone::ime::bind(ui.ctx(), &te, &mut f.query);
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
            self.note(ui, card, card.min.y + self.hero_box(ui.ctx(), card).0, "Nothing saved yet. Right-click a song and pick Download.");
            0.
        } else {
            self.tracks_table(ui, card, songs, None)
        };
        self.hero(ui, card, false, "Offline", "Offline listening", &[], sub, None, ready, None, off);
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

    /// Row height of lists with covers (search songs, playlists), following the density setting.
    pub fn cover_row_h(&self) -> f32 {
        if self.opts.compact { COVER_ROW_COMPACT } else { COVER_ROW_H }
    }

    /// Whether the rows drawn are an album's own, so tag disc and track numbers mean something; elsewhere rows count from 1.
    fn on_album(&self) -> bool {
        self.route == Route::Discography || matches!(self.sel.as_ref().map(|s| s.0), Some("albums" | "local-album" | "song"))
    }

    pub fn cover_px(&self) -> f32 {
        self.cover_row_h() - COVER_PAD
    }

    /// Starts loading what is liked, once, so the stars know.
    pub fn load_likes(&mut self, ctx: &egui::Context) {
        self.data.detail(ctx, "playlists", "LM");
        self.data.load_likes(ctx);
        let ids: Vec<String> = self.sources.list(ctx).and_then(|l| l.ok()).unwrap_or_default().into_iter().filter(|s| s.enabled && s.r#type != "youtube" && s.caps.iter().any(|c| c == "like")).map(|s| s.id).collect();
        if !ids.is_empty() {
            self.data.load_source_likes(ctx, ids);
        }
    }

    /// Rows `range` of `tracks`, stacked down `ui` between x `tl..tr`; `sid` keeps two tables on a page apart.
    pub fn track_rows(&mut self, ui: &mut egui::Ui, sid: &'static str, tracks: &[Track], range: std::ops::Range<usize>, x: (f32, f32), rh: f32, look: Look) -> Acts {
        self.track_grid(ui, sid, tracks, range, x, rh, look, 1)
    }

    /// `track_rows` in `cols` columns, each read top to bottom; `lines` are the lines across them all.
    #[allow(clippy::too_many_arguments)]
    pub fn track_grid(&mut self, ui: &mut egui::Ui, sid: &'static str, tracks: &[Track], lines: std::ops::Range<usize>, (tl, tr): (f32, f32), rh: f32, look: Look, cols: usize) -> Acts {
        const GAP: f32 = 44.;
        let off = self.sources.missing(&tracks[lines.start.min(tracks.len())..]);
        let mut a = Acts { table: sid == "table", off: off.into_iter().map(|o| o.0).collect(), ..Default::default() };
        let (per, w) = (tracks.len().div_ceil(cols), (tr - tl - GAP * (cols - 1) as f32) / cols as f32);
        for line in lines {
            let (_, r) = ui.allocate_space(vec2(tr - tl + 12., rh));
            for c in 0..cols {
                let ix = line + c * per;
                if ix < tracks.len() {
                    let row = Rect::from_min_size(pos2(tl + c as f32 * (w + GAP), r.min.y), vec2(w, r.height()));
                    self.track_row(ui, sid, tracks, ix, row, look, self.opts.stripes && line % 2 == 1, &mut a);
                }
            }
        }
        a
    }

    #[allow(clippy::too_many_arguments)]
    fn track_row(&mut self, ui: &mut egui::Ui, sid: &'static str, tracks: &[Track], ix: usize, row: Rect, look: Look, stripe: bool, a: &mut Acts) {
        let band_r = row.with_max_x(row.max.x + BAND_OUT);
        // Making room for the grip, or closing up over it again after editing.
        let ek = if a.table { self.row_in / GRIP_W } else { 0. };
        let row = row.with_min_x(row.min.x + if a.table { self.row_in } else { 0. });
        let (t, rh, c) = (self.t, row.height(), cells(row, look));
        let tk = &tracks[ix];
        // Hover is read off the pointer position, not the row's own response, so the row stays lit while the pointer is
        // over a button or link inside it.
        let hot = ui.rect_contains_pointer(row);
        let chosen = a.table && self.picked.contains(&tk.id);
        // A song can be dragged onto a playlist in the sidebar; a finger scrolls.
        let sense = if ui.input(|i| i.any_touches()) { egui::Sense::click() } else { egui::Sense::click_and_drag() };
        let hit = ui.interact(row, ui.scope_id().with((sid, "row", ix)), sense);
        if hit.drag_started() && !tk.resolving {
            a.drag = Some(ix);
        }
        let band = if chosen { t.ax.gamma_multiply(if hot { 0.34 } else { 0.26 }) } else { t.tx.gamma_multiply(if hit.is_pointer_button_down_on() { 0.13 } else if hot { 0.09 } else if stripe { 0.04 } else { 0. }) };
        if hot && !chosen && crate::glass::liquid_on() {
            hover_fill(ui, band_r, 10., &t, band);
        } else {
            ui.painter().rect_filled(band_r, rad(10.), band);
        }
        if ek > 0. {
            crate::playlist::grip_under(ui, band_r, ek, t.tf);
            icon(ui, icon!("x"), pos2(c.more, row.center().y), 16., t.tf.gamma_multiply(ek));
        }
        if hit.clicked() {
            let m = ui.input(|i| i.modifiers);
            if a.table && (m.command || m.shift) {
                self.pick(tracks, ix, m);
            } else {
                a.clicked = Some(ix);
                if a.table {
                    self.picked.clear();
                    self.pick_anchor = ix;
                }
            }
        }
        if let (true, Some(pos)) = (hit.menu_click(), hit.interact_pointer_pos()) {
            a.menu = Some((pos, ix));
        }
        let pending = tk.resolving;
        // Offline listening: a song still downloading shows its progress on the cover and can't be played yet.
        let dl = if self.route == Route::Downloads { crate::downloads::live(tk) } else { None };
        let dim = pending || tk.unavailable || dl.is_some_and(|d| d.done.is_none());
        let cur = self.pl.is_current(tk);
        let playing = cur && self.pl.playing;
        // The equaliser is the only continuous animation, repainted at ~30fps.
        a.playing |= playing;
        let time = ui.input(|i| i.time) as f32;
        let cy = row.center().y;
        let p = &ui.painter().clone();
        // From a service that is off: grey, but it still plays where another one has it.
        let gray = dim || a.off.iter().any(|o| *o == tk.source);
        let faint = if gray { t.tf } else { t.tm };
        if look.cover_w > 0. {
            let mut cover = Rect::from_min_size(pos2(row.min.x + 10., cy - (rh - COVER_PAD) / 2.), vec2(look.cover_w, rh - COVER_PAD));
            // A wide thumbnail (a video) is shown whole, letterboxed in its slot, instead of cropped to fill it.
            let wide = tk.thumbnail.as_deref().and_then(|u| wide_aspect(ui.ctx(), u, cover.size())).filter(|a| *a > 1.3 && look.cover_w <= rh - COVER_PAD);
            if let Some(a) = wide {
                cover = Rect::from_center_size(cover.center(), vec2(cover.width(), cover.width() / a));
            }
            if let Some(d) = dl {
                self.download_cover(ui, tk.thumbnail.as_deref(), cover, d);
            } else {
                self.thumb(ui, tk.thumbnail.as_deref(), cover, 7.);
                if dim {
                    p.rect_filled(cover, rad(7.), Color32::from_black_alpha(150));
                    if pending {
                        spinner(p, cover.center(), (rh - COVER_PAD) * 0.22, time, Color32::WHITE);
                    }
                } else if cur {
                    p.rect_filled(cover, rad(7.), Color32::from_black_alpha(120));
                    equaliser(p, cover.center().x - 5., cy, time, playing, Color32::WHITE);
                } else if hot {
                    p.rect_filled(cover, rad(7.), Color32::from_black_alpha(120));
                    icon(ui, icon!("play"), cover.center(), 18., Color32::WHITE);
                }
            }
            // Rows with their own cover open the song's album; the cover plays it.
            if hot && !dim && press(ui, (sid, "row-play", ix), cover).clicked() {
                a.play = Some(ix);
            }
        } else {
            let at = pos2(row.min.x + NUM_X, cy);
            if cur {
                equaliser(p, at.x - 5., cy, time, playing, t.ax);
            } else if pending {
                spinner(p, at, 7., time, Color32::WHITE);
            } else if hot {
                icon(ui, icon!("play"), at, 14., t.tx);
            } else {
                p.text(at, Align2::CENTER_CENTER, tk.track_no.filter(|_| self.on_album()).map_or(ix + 1, |n| n as usize), font(13.5), t.tm);
            }
        }

        // Under the title: the artist, whose page it links to. An album's rows name one only when it is not the album's own,
        // and an artist's top songs name their album instead.
        let (x, mut w) = c.title;
        // Saved for offline listening (from this or another source); the list that is the downloads says so already.
        if self.route != Route::Downloads && tk.source != crate::local::SOURCE && crate::downloads::has(tk) {
            downloaded_badge(ui, &t, pos2(c.star - 26., cy));
            if c.album.is_none() {
                w -= 24.;
            }
        }
        let album = tk.album.as_deref().unwrap_or("");
        let under_album = sid == "top-songs";
        let named = if under_album { !album.is_empty() } else { look.cover_w > 0. || tk.artists.len() > 1 || tk.artists.first() != tracks[0].artists.first() };
        let two = named && rh >= 40.;
        let title_col = if gray { t.tf } else if cur { t.ax } else { t.tx };
        title_trunc(ui, p, pos2(x, if two { cy - 9. } else { cy }), w, &tk.title, font_w(14.5, if cur && !dim { Weight::Semi } else { Weight::Medium }), title_col, tk.explicit.then_some((15., faint)));
        if two && under_album {
            trunc(p, pos2(x, cy + 10.), w, album, font(13.), faint);
        } else if two {
            let sy = cy + 10.;
            let all = tk.credits();
            let line = if all.is_empty() { crate::data::UNKNOWN_ARTIST.to_string() } else { crate::data::credit_line(&all) };
            let ar = trunc(p, pos2(x, sy), w, &line, font(13.), faint);
            let links = if dim { vec![] } else { crate::player::artist_spans(p, ar, font(13.), &all) };
            for (r, i, id) in links {
                if ui.rect_contains_pointer(r) {
                    trunc(p, pos2(r.min.x, sy), r.width() + 0.5, &all[i].0, font(13.), t.tx);
                    p.line_segment([r.left_bottom() + vec2(0., -1.), r.right_bottom() + vec2(0., -1.)], (1., t.tx));
                }
                if press(ui, (sid, "row-artist", ix, i), r).clicked() {
                    a.artist = Some(id);
                }
            }
        }
        if let Some((x, w)) = c.album {
            trunc(p, pos2(x, cy), w - 24., album, font(13.5), faint);
        }
        p.text(pos2(c.dur, cy), Align2::RIGHT_CENTER, tk.dur(), font(13.5), faint);
        // Fav and more: shown on hover (the fav star stays while liked).
        let likable = tk.source != "local";
        let liked = likable && self.data.is_liked(tk);
        if (hot || liked) && likable && icon_button(ui, &t, (sid, "row-fav", ix), pos2(c.star, cy), 32., if liked { icon!("starf") } else { icon!("star") }, 17., if liked { t.ax } else { t.tm }).clicked() {
            a.like = Some(ix);
        }
        if hot && icon_button(ui, &t, (sid, "row-more", ix), pos2(c.more, cy), 32., icon!("more"), 17., t.tm).clicked() {
            a.menu = Some((pos2(c.more - 14., cy + 16.), ix));
        }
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
        if let (false, Some(id)) = (self.picked.is_empty(), self.pl_ctx.clone()) {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
                self.data.remove_from_playlist(ctx, &id, &self.chosen(tracks));
                self.picked.clear();
            }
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

    pub(crate) fn paste_tracks(&mut self, ctx: &egui::Context) {
        let Some(item) = self.pl_ctx.as_deref().and_then(|id| self.data.library_item(id)) else {
            return crate::toast::info("Open one of your playlists to paste songs into it");
        };
        let src = item.source.as_deref().unwrap_or("yt");
        self.file(ctx, (&item.id, &item.title, src), &self.clip.0.clone(), false);
    }

    pub fn apply_acts(&mut self, ui: &egui::Ui, tracks: &[Track], a: Acts, look: Look) {
        if let Some(id) = a.artist {
            return self.open_artist(&id);
        }
        if let Some(ix) = a.drag {
            let own = std::slice::from_ref(&tracks[ix]);
            let tracks = if a.table && self.picked.contains(&tracks[ix].id) { self.chosen(tracks) } else { own.to_vec() };
            if self.can_file(&tracks) {
                self.pl_carry = Some(crate::playlist::Carry { tracks, over: None });
            }
        }
        // Rows still resolving or with no YouTube counterpart have nothing to play yet.
        let usable = |ix: usize| !tracks[ix].resolving && !tracks[ix].unavailable;
        if a.play.is_some_and(usable) || (!look.open && a.clicked.is_some_and(usable)) {
            self.touch_page();
        }
        let here = self.origin_here(ui.ctx());
        match (a.clicked, a.play) {
            (_, Some(ix)) if usable(ix) => self.pl.play_tracks(ui.ctx(), tracks, ix, false, here),
            (Some(ix), _) if usable(ix) && look.open => self.open_song(tracks[ix].clone()),
            (Some(ix), _) if usable(ix) => self.pl.play_tracks(ui.ctx(), tracks, ix, false, here),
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
    fn a_busy_icon_finishes_its_turn() {
        let rest = (0., 0., 0.);
        assert_eq!(turned(rest, false, 0.1), rest);
        let mut at = rest;
        for _ in 0..60 {
            at = turned(at, true, 0.016);
        }
        assert!(at.1 > 1.);
        // Rolls out to rest from anywhere in a turn, without ever running backwards by more than its small overshoot.
        for from in [0.1, 0.5, 0.97] {
            let mut now = (from, at.1, 0.);
            let n = (0..200).take_while(|_| { now = turned(now, false, 0.016); now != rest }).count();
            assert!(n > 5 && n < 120, "{from}: {n}");
        }
    }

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
