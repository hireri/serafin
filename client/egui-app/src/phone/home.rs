//! Phone Home: tiles, shelves, the endless mosaic of mixes and "Jump back in" rows, on the desktop's home feed (`App::home_prep`).
//! Also the touch building blocks the other phone pages share: free horizontal strips, swipe-to-queue song rows, chip rows.

use crate::app::{App, Route};
use crate::backend;
use crate::data::{Item, Section, State};
use super::gesture::{swipe_actions, swipe_row, Dir};
use crate::gfx::*;
use crate::live::source_mark_at;
use crate::live::CHIPS;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Id, Rect, ScrollArea, Sense, Ui};

/// Room the shell's top bar takes at the top of every page.
pub const TOP: f32 = 52.;
/// Room under the content for the floating dock and mini player.
pub const BOTTOM: f32 = 170.;
pub const PAD: f32 = 16.;
const CARD: f32 = 148.;
pub const CHIP_H: f32 = 38.;

/// Track ids whose queueing was undone from a toast (that runs off the app thread); `phone_page` removes them.
static UNDO: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Rows of height `rh` inside `body` (a block allocated in the scroll content) that `vp` shows, with one spare each side.
pub(crate) fn visible_rows(ui: &Ui, vp: Rect, body: Rect, rh: f32, n: usize) -> std::ops::Range<usize> {
    let top = body.min.y - ui.min_rect().min.y;
    let first = (((vp.min.y - top) / rh).floor().max(0.) as usize).saturating_sub(1).min(n);
    let last = (((vp.max.y - top) / rh).ceil().max(0.) as usize + 1).min(n);
    first..last.max(first)
}

/// Dev: `SERAFIN_PHONE_SCROLL=<px>` pins the page's scroll offset, for screenshots of the lower parts.
pub(crate) fn dev_scroll(a: ScrollArea) -> ScrollArea {
    static S: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    match S.get_or_init(|| std::env::var("SERAFIN_PHONE_SCROLL").ok().and_then(|s| s.parse().ok())) {
        Some(y) => a.vertical_scroll_offset(*y),
        None => a,
    }
}

/// How far a strip gives past its ends, as a share of the finger's travel there.
const GIVE: f32 = 0.35;

/// The offset shown for a finger that has moved the strip to `raw`, and (`back`) the finger's offset for one shown. Mapping
/// positions rather than scaling each step keeps the content under the finger on the way back.
pub(crate) fn band(raw: f32, max: f32, back: bool) -> f32 {
    let end = raw.clamp(0., max);
    end + (raw - end) * if back { 1. / GIVE } else { GIVE }
}

/// Scroll state of a [`hscroll`] strip.
#[derive(Clone, Copy, Default)]
struct Strip {
    off: f32,
    fling: super::scroll::Spline,
}

/// A free horizontally scrolling strip over `row`: drag with a fling, no snapping. A drag that starts vertical scrolls
/// the page behind it instead (egui gives the whole drag to the innermost area). `wrap` makes the strip endless: the
/// offset stays in `0..content_w`. Returns the offset; draw the content shifted left by it, clipped to `row`.
pub(crate) fn hscroll(ui: &Ui, id: Id, row: Rect, content_w: f32, wrap: bool) -> f32 {
    let ctx = ui.ctx();
    let mut s: Strip = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let sp = super::scroll::strip(ctx, id, row);
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let max = (content_w - row.width()).max(0.);
    if sp.touched {
        s.fling = Default::default();
    }
    if sp.dragging {
        s.off = if wrap { s.off - sp.dx } else { band(band(s.off, max, true) - sp.dx, max, false) };
    } else {
        if sp.up {
            s.fling = super::scroll::Spline::new(-sp.vx);
        }
        if s.fling.v != 0. {
            s.off += s.fling.step(dt);
            ctx.request_repaint();
        }
        if !wrap {
            let to = s.off.clamp(0., max);
            if (s.off - to).abs() > 0.2 {
                s.off += (to - s.off) * (1. - (-14. * dt).exp());
                s.fling = Default::default();
                ctx.request_repaint();
            } else {
                s.off = to;
            }
        }
    }
    if wrap && content_w > 0. {
        s.off = s.off.rem_euclid(content_w);
    }
    ctx.data_mut(|d| d.insert_temp(id, s));
    s.off
}

/// Cover with a placeholder under it; `r` as for `CornerRadius`.
pub(crate) fn cover_at(ui: &Ui, t: &Theme, url: Option<&str>, rect: Rect, r: CornerRadius) {
    ui.painter().rect_filled(rect, r, t.s3);
    if let Some(u) = url {
        paint_cover(ui, u, rect, r, Color32::WHITE);
    }
}

impl App {
    /// Starts a shelf's full list on its own page.
    pub(crate) fn open_shelf(&mut self, title: &str, items: &[Item]) {
        self.shelf = Some((title.to_string(), String::new(), items.to_vec()));
        self.open(Route::Shelf, Some(("shelf", title.to_string())));
    }

    /// A pill chip row that scrolls freely; returns the selected index. `y` is the row's top, the chips are 38 high.
    pub(crate) fn chip_row(&self, ui: &mut Ui, key: &str, rect: Rect, y: f32, labels: &[&str], current: usize) -> usize {
        let t = self.t;
        let row = Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), 38.));
        let ws: Vec<f32> = labels.iter().map(|l| text_w(ui.painter(), l, font(14.)) + 36.).collect();
        let total = ws.iter().sum::<f32>() + 8. * labels.len().saturating_sub(1) as f32 + 2. * PAD;
        let off = hscroll(ui, ui.scope_id().with(("chips", key)), row, total, false);
        let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
        let (mut x, mut sel) = (row.min.x + PAD - off, current);
        for (i, l) in labels.iter().enumerate() {
            let b = Rect::from_min_size(pos2(x, y), vec2(ws[i], 38.));
            x += ws[i] + 8.;
            if !b.intersects(row) {
                continue;
            }
            let on = i == current;
            let r = ui.interact(b.intersect(row), ui.scope_id().with((key, "chip", i)), Sense::click());
            if r.clicked() {
                sel = i;
            }
            let fill = if on { t.tx } else if r.is_pointer_button_down_on() { t.s3 } else { t.s2 };
            p.rect_filled(b, rad(19.), fill);
            p.text(b.center(), Align2::CENTER_CENTER, l, if on { font_w(14., Weight::Semi) } else { font(14.) }, if on { t.s0 } else { t.tx });
        }
        sel
    }

    /// Section title (h2, 21px) with "Show all" on the right; true when that was tapped. `src` puts the source's logo before the title.
    pub(crate) fn section_head(&mut self, ui: &mut Ui, rect: Rect, title: &str, src: Option<&str>, all: bool) -> bool {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), 26. + 28. + 12.));
        let cy = r.min.y + 26. + 14.;
        let mut x = rect.min.x + PAD;
        let mut hit = false;
        let mut right = rect.max.x - PAD;
        if all {
            let f = font(13.);
            let w = text_w(ui.painter(), "Show all", f.clone());
            let b = Rect::from_center_size(pos2(right - w / 2., cy), vec2(w + 24., 44.));
            hit = ui.interact(b, ui.scope_id().with(("show-all", title)), Sense::click()).clicked();
            ui.painter().text(pos2(right, cy), Align2::RIGHT_CENTER, "Show all", f, t.tm);
            right -= w + 12.;
        }
        if let Some(s) = src.filter(|_| self.sources.multi()) {
            x += source_mark_at(ui, &t, s, &self.sources.name(s), x, cy, 18., t.tm) + 2.;
        }
        trunc(ui.painter(), pos2(x, cy), (right - x).max(0.), title, font_w(21., Weight::Bold), t.tx);
        hit
    }

    /// A shelf of covers that scrolls freely. Tapping a card opens it, a long press opens its menu.
    pub(crate) fn card_shelf(&mut self, ui: &mut Ui, rect: Rect, title: &str, src: Option<&str>, items: &[&Item]) {
        if self.section_head(ui, rect, title, src, true) {
            let all: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
            return self.open_shelf(title, &all);
        }
        let t = self.t;
        let (_, row) = ui.allocate_space(vec2(rect.width(), CARD + 8. + 20. + 20.));
        let row = Rect::from_min_size(pos2(rect.min.x, row.min.y), row.size());
        let ws: Vec<f32> = items.iter().map(|it| crate::live::art_size(it, CARD).x).collect();
        let total = ws.iter().sum::<f32>() + 12. * items.len().saturating_sub(1) as f32 + 2. * PAD;
        let off = hscroll(ui, ui.scope_id().with(("shelf", title)), row, total, false);
        let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        let mut x = row.min.x + PAD - off;
        for (n, it) in items.iter().enumerate() {
            let w = ws[n];
            let cell = Rect::from_min_size(pos2(x, row.min.y), vec2(w, row.height()));
            x += w + 12.;
            if !cell.intersects(row) {
                continue;
            }
            let r = ui.interact(cell.intersect(row), ui.scope_id().with(("card", title, n)), Sense::click());
            let art = Rect::from_min_size(cell.min, vec2(w, CARD));
            let (k, from) = (held(ui, &r), mark(ui));
            let corners = rad(if it.r#type == "artist" { w / 2. } else { 14. });
            super::morph::card(ui, title, &it.id, art, corners, || cover_at(ui, &t, it.thumbnail.as_deref(), art, corners));
            let ty = cell.min.y + CARD + 8. + 10.;
            title_trunc(ui, &p, pos2(cell.min.x, ty), w, &it.title, font_w(14., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
            let dx = self.source_mark_if(ui, (badge || it.unavailable).then_some(it.src()), it.unavailable, cell.min.x, ty + 20., t.tm);
            trunc(&p, pos2(cell.min.x + dx, ty + 20.), w - dx, it.sub(), font(13.), t.tm);
            squish(ui, from, cell.center(), 1. - 0.04 * k);
            if r.clicked() {
                self.morph_from(title, &it.id, it.thumbnail.as_deref(), None);
                self.open_item(ui.ctx(), it);
            }
            self.card_menu(&r, cell, it);
        }
    }

    /// A song row 60 high: cover, title over `sub` (the artist), a ⋯ button. Swipe right = Play next, left = Add to queue.
    /// True when the row was tapped; playing is up to the caller, which knows the queue.
    pub(crate) fn song_row(&mut self, ui: &mut Ui, row: Rect, it: &Item, sub: Option<&str>, key: impl std::hash::Hash + std::fmt::Debug, stripe: bool) -> bool {
        self.song_row_as(ui, row, it, sub, key, stripe, None)
    }

    /// `song_row`, or with `number` the album layout: the track number where the cover goes, the length before the ⋯.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn song_row_as(&mut self, ui: &mut Ui, row: Rect, it: &Item, sub: Option<&str>, key: impl std::hash::Hash + std::fmt::Debug, stripe: bool, number: Option<u32>) -> bool {
        let t = self.t;
        let id = ui.scope_id().with(("song-row", &key));
        let sw = swipe_row(ui, &key, row, true, true);
        swipe_actions(ui, &t, row, &sw, ["Play next", "Add to queue"], [icon!("ff"), icon!("que")]);
        let p = ui.painter().clone();
        let body = row.translate(vec2(sw.dx, 0.));
        let tap = ui.interact(body, id.with("tap"), Sense::click());
        let k = held(ui, &tap);
        let (from, center) = (mark(ui), body.center());
        // Even-numbered rows sit on a brighter band, as the desktop's tables do.
        let base = if stripe { t.s1 } else { t.s0 };
        if stripe || k > 0. {
            p.rect_filled(body.expand2(vec2(8., 0.)), rad(12.), base.lerp_to_gamma(t.s3, k));
        }
        let art = Rect::from_min_size(pos2(body.min.x, body.center().y - 24.), vec2(48., 48.));
        let (tx, mut tw) = match number {
            Some(n) => {
                p.text(pos2(body.min.x + 16., body.center().y), Align2::CENTER_CENTER, n.to_string(), font_w(15., Weight::Medium), t.tm);
                (body.min.x + 44., body.max.x - 44. - body.min.x - 44.)
            }
            None => {
                cover_at(ui, &t, it.thumbnail.as_deref(), art, rad(10.));
                (art.max.x + 12., body.max.x - 44. - art.max.x - 12.)
            }
        };
        if let Some(secs) = it.duration_sec.filter(|_| number.is_some()) {
            let d = format!("{}:{:02}", secs / 60, secs % 60);
            let dw = text_w(&p, &d, font(13.));
            p.text(pos2(body.max.x - 44., body.center().y), Align2::RIGHT_CENTER, d, font(13.), t.tm);
            tw -= dw + 8.;
        }
        if number.is_some() && sub == Some("") {
            title_trunc(ui, &p, pos2(tx, body.center().y), tw, &it.title, font_w(15., Weight::Semi), t.tx, it.explicit.then_some((14., t.tm)));
        } else {
            title_trunc(ui, &p, pos2(tx, body.center().y - 10.), tw, &it.title, font_w(15., Weight::Semi), t.tx, it.explicit.then_some((14., t.tm)));
            let dx = self.source_mark_if(ui, self.sources.multi().then_some(it.src()), false, tx, body.center().y + 11., t.tm);
            trunc(&p, pos2(tx + dx + if dx > 0. { 2. } else { 0. }, body.center().y + 11.), tw - dx, sub.unwrap_or(it.sub()), font(13.), t.tm);
        }
        let more = Rect::from_center_size(pos2(body.max.x - 22., body.center().y), vec2(44., 44.));
        let m = ui.interact(more, id.with("more"), Sense::click());
        if m.is_pointer_button_down_on() {
            p.circle_filled(more.center(), 22., Color32::from_white_alpha(20));
        }
        icon(ui, icon!("more"), more.center(), 24., t.tm);
        squish(ui, from, center, 1. - 0.02 * k);
        // Holding the row is the same as its ⋯ (egui reports a long press as a secondary click).
        if tap.long_touched() {
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Heavy);
        }
        if m.clicked() || tap.secondary_clicked() {
            self.ctx_menu = Some((more.center(), crate::menu::Target::Track(it.track())));
        }
        if let Some(d) = sw.fired {
            let ts = [it.track()];
            let next = d == Dir::Right;
            self.pl.enqueue(ui.ctx(), &ts, next);
            let id = it.id.clone();
            let ctx = ui.ctx().clone();
            crate::toast::undo(if next { format!("Playing next · {}", it.title) } else { "Added to queue".into() }, move || {
                UNDO.lock().unwrap().push(id);
                ctx.request_repaint();
            });
        }
        tap.clicked()
    }

    /// The infinite two-row mosaic of square covers: no labels, free scrolling, wraps around.
    fn mosaic(&mut self, ui: &mut Ui, rect: Rect, items: &[&Item]) {
        const S: f32 = 132.;
        const G: f32 = 8.;
        let t = self.t;
        let n = items.len() & !1;
        let (_, row) = ui.allocate_space(vec2(rect.width(), 2. * S + G));
        let row = Rect::from_min_size(pos2(rect.min.x, row.min.y), row.size());
        let cols = n / 2;
        let period = cols as f32 * (S + G);
        let off = hscroll(ui, ui.scope_id().with("mosaic"), row, period, true);
        let first = (off / (S + G)).floor() as i32;
        let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
        let mut c = first;
        loop {
            let x = row.min.x + PAD + c as f32 * (S + G) - off;
            if x > row.max.x {
                break;
            }
            for r in 0..2 {
                let it = items[c.rem_euclid(cols as i32) as usize * 2 + r];
                let cell = Rect::from_min_size(pos2(x, row.min.y + r as f32 * (S + G)), vec2(S, S));
                let hit = ui.interact(cell.intersect(row), ui.scope_id().with(("mc", c, r)), Sense::click());
                let (k, from, draw) = (held(ui, &hit), mark(ui), cell);
                p.rect_filled(draw, rad(14.), t.s2);
                if let Some(u) = &it.thumbnail {
                    paint_cover(ui, u, draw, rad(14.), Color32::WHITE);
                }
                squish(ui, from, cell.center(), 1. - 0.04 * k);
                if hit.clicked() {
                    self.play_item(ui.ctx(), it, &[]);
                }
                self.card_menu(&hit, cell, it);
            }
            c += 1;
        }
    }

    /// Greeting, sources line and chips; `avatar` is the account's picture.
    fn phone_home_head(&mut self, ui: &mut Ui, rect: Rect, user: Option<&backend::User>) {
        let t = self.t;
        let x = rect.min.x + PAD;
        let f = font_w(30., Weight::Bold);
        let (_, r) = ui.allocate_space(vec2(rect.width(), TOP + 6. + 34.5 + 38. + 6. + 20.));
        let mut y = r.min.y + TOP + 6.;
        let w = rect.width() - 2. * PAD;
        match user {
            Some(u) => {
                trunc(ui.painter(), pos2(x, y + 17.), w, &format!("{},", Self::greeting()), f.clone(), t.tx);
                y += 34.5;
                let av = pos2(x + 18., y + 19.);
                self.avatar(ui, u.avatar_url.as_deref(), av, 18., Some(&u.name));
                trunc(ui.painter(), pos2(x + 46., y + 19.), w - 46., &u.name, f, t.tx);
            }
            None => {
                trunc(ui.painter(), pos2(x, y + 17.), w, Self::greeting(), f, t.tx);
                y += 34.5 - 38.;
            }
        }
        y += 38. + 6.;
        let names = self.sources.names_for("home");
        if !names.is_empty() {
            trunc(ui.painter(), pos2(x, y + 10.), w, &format!("From {}", names.join(", ")), font(14.), t.tm);
        }
        ui.add_space(14.);
        let (_, cr) = ui.allocate_space(vec2(rect.width(), 38.));
        let labels: Vec<&str> = CHIPS.iter().map(|c| c.0).collect();
        self.home_chip = self.chip_row(ui, "home", rect, cr.min.y, &labels, self.home_chip);
        ui.add_space(14.);
    }

    fn tiles(&mut self, ui: &mut Ui, rect: Rect, items: &[&Item]) {
        let t = self.t;
        let w = (rect.width() - 2. * PAD - 8.) / 2.;
        let rows = items.len().div_ceil(2);
        let (_, r) = ui.allocate_space(vec2(rect.width(), rows as f32 * 64. - 8.));
        for (n, it) in items.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.min.x + PAD + (n % 2) as f32 * (w + 8.), r.min.y + (n / 2) as f32 * 64.), vec2(w, 56.));
            let hit = ui.interact(cell, ui.scope_id().with(("tile", n)), Sense::click());
            let k = held(ui, &hit);
            let from = mark(ui);
            let p = ui.painter();
            p.rect_filled(cell, rad(12.), t.s2.lerp_to_gamma(t.s3, k));
            let art = Rect::from_min_size(cell.min, vec2(56., 56.));
            let left = CornerRadius { nw: 12, sw: 12, ne: 0, se: 0 };
            let badge = crate::live::list_badge(&it.id);
            super::morph::card(ui, "tiles", &it.id, art, if badge.is_some() { rad(12.) } else { left }, || match badge {
                Some(_) => self.thumb_l(ui, it.thumbnail.as_deref(), art, 12., false, badge),
                None => cover_at(ui, &t, it.thumbnail.as_deref(), art, left),
            });
            let g = wrapped(ui.painter(), &it.title, font_w(13., Weight::Semi), t.tx, cell.width() - 56. - 10. - 8., 2);
            ui.painter().galley(pos2(art.max.x + 10., cell.center().y - g.size().y / 2.), g, t.tx);
            squish(ui, from, cell.center(), 1. - 0.03 * k);
            if hit.clicked() {
                if it.r#type == "song" {
                    let q: Vec<&Item> = items.to_vec();
                    self.play_item(ui.ctx(), it, &q);
                } else {
                    self.morph_from("tiles", &it.id, it.thumbnail.as_deref(), badge);
                    self.open_item(ui.ctx(), it);
                }
            }
            self.card_menu(&hit, cell, it);
        }
    }

    fn home_bones(&self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        if CHIPS[self.home_chip].1.is_empty() {
            let w = (rect.width() - 2. * PAD - 8.) / 2.;
            let (_, r) = ui.allocate_space(vec2(rect.width(), 3. * 64. - 8.));
            for n in 0..6 {
                let cell = Rect::from_min_size(pos2(rect.min.x + PAD + (n % 2) as f32 * (w + 8.), r.min.y + (n / 2) as f32 * 64.), vec2(w, 56.));
                ui.painter().rect_filled(cell, rad(12.), t.s2);
            }
        }
        let (_, r) = ui.allocate_space(vec2(rect.width(), 26. + 12. + CARD + 40.));
        ui.painter().rect_filled(Rect::from_min_size(pos2(rect.min.x + PAD, r.min.y + 30.), vec2(160., 18.)), rad(9.), t.s2);
        for n in 0..3 {
            let a = Rect::from_min_size(pos2(rect.min.x + PAD + n as f32 * (CARD + 12.), r.min.y + 26. + 28. + 12.), vec2(CARD, CARD));
            ui.painter().rect_filled(a, rad(14.), t.s2);
        }
    }

    /// The Home page. `rect` is the whole screen area below the status bar.
    pub(crate) fn phone_home(&mut self, ui: &mut Ui, rect: Rect) {
        let user = self.home_prep(ui);
        let d = self.data.clone();
        let pr = super::scroll::pull_refresh(ui, ("phone-home", self.home_chip), d.home.is_refreshing());
        if pr.triggered {
            d.home.refresh(ui.ctx(), self.home_loader());
        }
        let g = d.home.lock();
        let secs: Option<&[Section]> = match &*g {
            State::Ready(s) => Some(s),
            _ => None,
        };
        let kind = CHIPS[self.home_chip].1;
        let ok = move |i: &&Item| kind.is_empty() || i.r#type == kind;
        let mut shelves = secs.unwrap_or_default().iter().filter(|s| s.items.iter().any(|i| ok(&i)));
        let quick = if kind.is_empty() { shelves.next() } else { None };
        let rest: Vec<&Section> = shelves.collect();
        // The first shelf of squares to loop as the mosaic (never the first shelf on the page) and the first of songs for the rows.
        let mosaic = rest.iter().skip(1).position(|s| s.items.iter().filter(|i| i.r#type != "song" && i.r#type != "artist" && !crate::live::is_wide_item(i)).count() >= 8).map(|i| i + 1);
        let jump = rest.iter().position(|s| s.items.iter().filter(|i| i.r#type == "song").count() >= 3 && kind.is_empty());
        let (area, pend) = super::scroll::pre(ui, ("phone-home", self.home_chip), dev_scroll(ScrollArea::vertical().id_salt(("phone-home", self.home_chip)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)), false, pr.grabbing);
        let po = area.show(&mut App::region(ui, rect), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.phone_home_head(ui, rect, user.as_ref());
            match &*g {
                State::Failed(e) => {
                    let (_, r) = ui.allocate_space(vec2(rect.width(), 60.));
                    trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, e, font(13.), self.t.tf);
                }
                State::Ready(_) => {
                    if let Some(s) = quick {
                        let items: Vec<&Item> = s.items.iter().take(6).collect();
                        self.tiles(ui, rect, &items);
                    }
                    for (i, s) in rest.iter().enumerate() {
                        let items: Vec<&Item> = s.items.iter().filter(ok).collect();
                        if Some(i) == mosaic {
                            let sq: Vec<&Item> = items.iter().copied().filter(|i| i.r#type != "song" && i.r#type != "artist" && !crate::live::is_wide_item(i)).collect();
                            if self.section_head(ui, rect, &s.title, s.source.as_deref(), true) {
                                let all: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
                                self.open_shelf(&s.title, &all);
                            }
                            self.mosaic(ui, rect, &sq);
                        } else if Some(i) == jump {
                            if self.section_head(ui, rect, &s.title, s.source.as_deref(), true) {
                                let all: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
                                self.open_shelf(&s.title, &all);
                            }
                            let songs: Vec<&Item> = items.iter().copied().filter(|i| i.r#type == "song").collect();
                            let (_, hint) = ui.allocate_space(vec2(rect.width(), 22.));
                            trunc(ui.painter(), pos2(rect.min.x + PAD, hint.center().y - 8.), rect.width() - 2. * PAD, "Swipe right to play next, left to add to queue", font(13.), self.t.tm);
                            for (n, it) in songs.iter().take(4).enumerate() {
                                let (_, r) = ui.allocate_space(vec2(rect.width(), 60.));
                                let row = Rect::from_min_max(pos2(rect.min.x + PAD, r.min.y), pos2(rect.max.x - PAD, r.max.y));
                                if ui.is_rect_visible(row) {
                                    if self.song_row(ui, row, it, None, ("jump", n), n % 2 == 1) {
                                        self.play_item(ui.ctx(), it, &songs);
                                    }
                                }
                            }
                        } else {
                            self.card_shelf(ui, rect, &s.title, s.source.as_deref(), &items);
                        }
                    }
                }
                _ => self.home_bones(ui, rect),
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
        let _ = po;
        drop(g);
        if pr.disp > 1. {
            let p = ui.painter().with_clip_rect(Rect::from_min_max(pos2(rect.min.x, rect.min.y + TOP - 4.), rect.max));
            let center = pos2(rect.center().x, rect.min.y + TOP - 8. + pr.disp);
            let alpha = (pr.disp / 18.).clamp(0., 1.);
            let r = 14. + 6. * alpha;
            let bg = if pr.armed || pr.refreshing { self.t.axc } else { self.t.s3 };
            p.circle_filled(center + vec2(0., 3.), r, Color32::from_black_alpha((60. * alpha) as u8));
            p.circle_filled(center, r, bg.gamma_multiply(alpha));
            p.circle_stroke(center, r, egui::Stroke::new(1., self.t.tx.gamma_multiply(0.10 * alpha)));
            if pr.refreshing {
                crate::page::spinner(&p, center, r * 0.55, ui.input(|i| i.time) as f32, self.t.ax.gamma_multiply(alpha));
            } else {
                let col = if pr.armed { self.t.ax } else { self.t.tm }.gamma_multiply(alpha);
                let k = (pr.disp / 52.).clamp(0., 1.);
                let start = -std::f32::consts::FRAC_PI_2 + k * 1.6;
                let sweep = k * std::f32::consts::TAU * 0.78;
                const N: usize = 24;
                let pts: Vec<egui::Pos2> = (0..=N)
                    .map(|i| {
                        let a = start + sweep * (i as f32 / N as f32);
                        center + vec2(a.cos(), a.sin()) * (r * 0.48)
                    })
                    .collect();
                p.add(egui::Shape::line(pts, egui::Stroke::new(2.0, col)));
            }
        }
    }
}

impl App {
    /// The routed page in phone layout; false for routes that have no phone layout yet (they draw as on desktop).
    pub(crate) fn phone_page(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        // Dev: SERAFIN_PHONE_DETAIL=n opens the n-th library item once the library has loaded.
        if let Some(n) = std::env::var("SERAFIN_PHONE_DETAIL").ok().and_then(|s| s.parse::<usize>().ok()).filter(|_| self.route == Route::Home) {
            self.sync_library(ui.ctx());
            if let Some(it) = self.lib_items.get(n) {
                let (r, k, id) = (it.route(), it.endpoint(), it.id.clone());
                self.open(r, Some((k, id)));
            }
        }
        let undone: Vec<String> = std::mem::take(&mut *UNDO.lock().unwrap());
        for id in undone {
            let (q, cur) = self.pl.snapshot();
            if let Some(i) = q.iter().rposition(|t| t.id == id).filter(|i| *i > cur) {
                self.pl.remove_at(i);
            }
        }
        match self.route {
            Route::Home => self.phone_home(ui, rect),
            Route::History => self.phone_history(ui, rect),
            Route::Shelf => self.phone_shelf(ui, rect),
            Route::Album | Route::Artist if self.sel.is_some() => {
                let (kind, id) = self.sel.clone().unwrap();
                if kind == "song" {
                    self.phone_single(ui, rect, &id);
                } else {
                    self.phone_detail(ui, rect, kind, &id);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_gives_past_its_end_and_returns_under_the_finger() {
        let drag = |off: f32, d: f32| band(band(off, 100., true) + d, 100., false);
        let out = drag(90., 50.);
        assert!((out - 114.).abs() < 0.01, "{out}");
        assert!((drag(out, -50.) - 90.).abs() < 0.01);
    }
}
