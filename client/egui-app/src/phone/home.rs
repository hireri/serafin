//! Phone Home: tiles, shelves, the endless mosaic of mixes and "Jump back in" rows, on the desktop's home feed (`App::home_prep`).
//! Also the touch building blocks the other phone pages share: free horizontal strips, swipe-to-queue song rows, chip rows.

use crate::gfx::Hold as _;
use super::liquid::{self, MaterialKind, PressEffect};
use crate::app::{App, Route};
use crate::backend;
use crate::data::{Item, Section, State};
use crate::gfx::*;
use crate::live::source_mark_at;
use crate::live::CHIPS;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Id, Rect, ScrollArea, Sense, Ui};

/// Room the shell's top bar takes at the top of every page.
pub const TOP: f32 = 52.;
/// Room under the content for the floating dock and mini player.
pub const BOTTOM: f32 = 170.;

/// `BOTTOM`, and the keyboard while it is up, so the last row can be scrolled clear of it.
pub fn bottom(ctx: &eframe::egui::Context) -> f32 {
    BOTTOM + super::shell::ime_now(ctx)
}
pub const PAD: f32 = 16.;
const CARD: f32 = 148.;
pub const CHIP_H: f32 = 38.;

/// Track ids whose queueing was undone from a toast (that runs off the app thread); `phone_page` removes them.

/// Rows of height `rh` inside `body` (a block allocated in the scroll content) that `vp` shows, with one spare each side.
pub(crate) fn visible_rows(ui: &Ui, vp: Rect, body: Rect, rh: f32, n: usize) -> std::ops::Range<usize> {
    let top = body.min.y - ui.min_rect().min.y;
    let first = (((vp.min.y - top) / rh).floor().max(0.) as usize).saturating_sub(1).min(n);
    let last = (((vp.max.y - top) / rh).ceil().max(0.) as usize + 1).min(n);
    first..last.max(first)
}

/// Columns of the quick tiles: three across a tablet.
fn tile_cols(rect: Rect) -> usize {
    if rect.width() >= super::layout::WIDE { 3 } else { 2 }
}

/// Columns a plain list of rows is set in: two across a tablet.
pub(crate) fn list_cols(rect: Rect) -> usize {
    if rect.width() >= super::layout::WIDE { 2 } else { 1 }
}

/// Row `n` of such a list whose first row starts at `top`, reading left to right, then down.
pub(crate) fn list_cell(rect: Rect, top: f32, rh: f32, cols: usize, n: usize) -> Rect {
    const GAP: f32 = 32.;
    let w = (rect.width() - 2. * PAD - GAP * (cols - 1) as f32) / cols as f32;
    Rect::from_min_size(pos2(rect.min.x + PAD + (n % cols) as f32 * (w + GAP), top + (n / cols) as f32 * rh), vec2(w, rh))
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

/// [`band`] for a strip `view` wide, as the system's own lists give.
pub(crate) fn strip_band(raw: f32, max: f32, view: f32, back: bool) -> f32 {
    if super::scroll::IOS { super::scroll::ios_band(raw, max, view, back) } else { band(raw, max, back) }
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
        s.off = if wrap { s.off - sp.dx } else { strip_band(strip_band(s.off, max, row.width(), true) - sp.dx, max, row.width(), false) };
    } else {
        if sp.up {
            s.fling = super::scroll::Spline::new(-sp.vx);
        }
        if super::scroll::IOS && !wrap {
            if super::scroll::ios_settle(&mut s.off, &mut s.fling.v, max, dt) {
                ctx.request_repaint();
            }
        } else if s.fling.v != 0. {
            s.off += s.fling.step(dt);
            ctx.request_repaint();
        }
        if !super::scroll::IOS && !wrap {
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

/// Cover, or the stand-in while it loads.
pub(crate) fn cover_at(ui: &Ui, url: Option<&str>, rect: Rect, r: CornerRadius) {
    paint_slot(ui, url, rect, r, false);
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
        let mut bed = super::layout::across(ui, row);
        // Something else is on the row's right (search's source button): stop there instead of running under it.
        if rect.max.x < ui.max_rect().max.x - 1. {
            bed.max.x = bed.max.x.min(rect.max.x);
        }
        let p = ui.painter().with_clip_rect(bed.expand2(vec2(0., 16.)).intersect(ui.clip_rect()));
        let (mut x, mut sel) = (row.min.x + PAD - off, current);
        for (i, l) in labels.iter().enumerate() {
            let b = Rect::from_min_size(pos2(x, y), vec2(ws[i], 38.));
            x += ws[i] + 8.;
            if !b.intersects(bed) {
                continue;
            }
            let on = i == current;
            let cid = ui.scope_id().with((key, "chip", i));
            let r = ui.interact(b.intersect(row), cid, Sense::click());
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                sel = i;
            }
            let pe = PressEffect::update(ui, &r, 1.0);
            let body = Rect::from_center_size(
                b.center() + (pe.rect.center() - r.rect.center()),
                (b.size() + (pe.rect.size() - r.rect.size())).max(vec2(4., 4.)),
            );
            let radius = body.width().min(body.height()) * 0.5;
            let base = if on { t.tx } else { t.s2 };
            let fill = if on { base } else { base.lerp_to_gamma(t.s3, pe.hover.max(pe.amount.clamp(0., 1.))) };
            p.rect_filled(body, rad(radius), fill);
            let f = if on { font_w(14. * pe.scale, Weight::Semi) } else { font(14. * pe.scale) };
            let ink = if on { t.s0 } else { t.tx };
            p.text(body.center(), Align2::CENTER_CENTER, l, f, ink);
        }
        sel
    }

    /// Section title (h2, 21px) with "Show all" on the right; true when that was tapped. `src` puts the source's logo before the title.
    pub(crate) fn section_head(&mut self, ui: &mut Ui, rect: Rect, title: &str, src: Option<&str>, all: bool) -> bool {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), 26. + 28. + 12.));
        let (cy, from) = (r.min.y + 26. + 14., mark(ui));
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
        crate::onboarding::settle(ui, from, r);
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
        let p = ui.painter().with_clip_rect(super::layout::across(ui, row).intersect(ui.clip_rect()));
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        let mut x = row.min.x + PAD - off;
        for (n, it) in items.iter().enumerate() {
            let w = ws[n];
            let cell = Rect::from_min_size(pos2(x, row.min.y), vec2(w, row.height()));
            x += w + 12.;
            if !cell.intersects(super::layout::across(ui, row)) {
                continue;
            }
            let r = ui.interact(cell.intersect(row), ui.scope_id().with(("card", title, n)), Sense::click());
            let art = Rect::from_min_size(cell.min, vec2(w, CARD));
            let (k, from) = (held(ui, &r), mark(ui));
            let corners = rad(if it.r#type == "artist" { w / 2. } else { 14. });
            let away = self.card_lift(ui, &r, cell, it, art, corners, 0.04 * k, |_| {});
            super::morph::card(ui, title, &it.id, art, corners, || if !away {
                cover_at(ui, it.thumbnail.as_deref(), art, corners)
            });
            let ty = cell.min.y + CARD + 8. + 10.;
            title_trunc(ui, &p, pos2(cell.min.x, ty), w, &it.title, font_w(14., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
            let dx = self.source_mark_if(ui, (badge || it.unavailable).then_some(it.src()), it.unavailable, cell.min.x, ty + 20., t.tm);
            trunc(&p, pos2(cell.min.x + dx, ty + 20.), w - dx, it.sub(), font(13.), t.tm);
            squish(ui, from, cell.center(), 1. - 0.04 * k);
            crate::onboarding::settle(ui, from, cell);
            if r.clicked() {
                self.morph_from(title, &it.id, it.thumbnail.as_deref(), None);
                self.open_item(ui.ctx(), it);
            }
        }
    }

    /// A song row's height and cover size: 60 with a 48px cover, or 48 with a 40px one under "Row density: Compact".
    pub(crate) fn row_metrics(&self) -> (f32, f32) {
        if self.opts.compact { (48., 40.) } else { (60., 48.) }
    }

    /// A song row: cover, title over `sub` (the artist), and the menu. Play next and queue are in its menu.
    /// True when the row was tapped; playing is up to the caller, which knows the queue.
    pub(crate) fn song_row(&mut self, ui: &mut Ui, row: Rect, it: &Item, sub: Option<&str>, key: impl std::hash::Hash + std::fmt::Debug) -> bool {
        self.song_row_as(ui, row, it, sub, key, None)
    }

    /// `song_row`, or with `number` the album layout: the track number where the cover goes. The trailing side of every row is
    /// the same: a star when the song is liked (tap to unlike), otherwise its length, then the row's menu.
    pub(crate) fn song_row_as(&mut self, ui: &mut Ui, row: Rect, it: &Item, sub: Option<&str>, key: impl std::hash::Hash + std::fmt::Debug, number: Option<u32>) -> bool {
        let t = self.t;
        let id = ui.scope_id().with(("song-row", &key));
        let p = ui.painter().clone();
        let body = row;
        let cy = body.center().y;
        let (_, art_h) = self.row_metrics();
        let tap = ui.interact(body, id.with("tap"), Sense::click());
        let k = held(ui, &tap);
        let press = super::lift::press(ui, id, &tap);
        let (from, center) = (mark(ui), body.center());
        let tr = it.track();
        let likable = self.sources.can(&tr.source, "like");
        let liked = likable && self.data.is_liked(&tr);
        let dur = it.duration_sec;
        // Tight to the right edge: the menu 12 in, the star or the length in one slot just left of it.
        let more_x = body.max.x - 12.;
        let slot_x = body.max.x - 42.;
        let text_r = slot_x - 20.;
        let now = self.pl.is_current(&tr);
        let ink = if now { t.ax } else { t.tx };
        // Up above its open menu, this place in the list is empty.
        let up = super::lift::up(ui.ctx(), id);
        // A held row shows the glass it will lift off on; first, to lie under the rest.
        if up.is_none() && crate::glass::liquid_on() {
            super::lift::glass(&p, &t, row.expand2(vec2(6., 0.)), 14., super::lift::press_presence(press));
        }
        let away = up.is_some();
        let mut art_at = None;
        let (tx, mut tw) = match number {
            Some(n) => {
                if away {
                } else if now {
                    let live = self.pl.playing && !crate::gfx::reduced_motion();
                    crate::page::equaliser(&p, body.min.x + 11., cy, ui.input(|i| i.time) as f32, live, t.ax);
                    if live {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(66));
                    }
                } else {
                    p.text(pos2(body.min.x + 16., cy), Align2::CENTER_CENTER, n.to_string(), font_w(15., Weight::Medium), t.tm);
                }
                (body.min.x + 44., text_r - body.min.x - 44.)
            }
            None => {
                let art = Rect::from_min_size(pos2(body.min.x, cy - art_h / 2.), crate::live::art_size(it, art_h));
                if !away {
                    cover_at(ui, it.thumbnail.as_deref(), art, rad(10.));
                }
                art_at = Some(art);
                (art.max.x + 12., text_r - art.max.x - 12.)
            }
        };
        tw = tw.max(0.);
        let one_line = number.is_some() && sub == Some("");
        let sub = sub.unwrap_or(it.sub());
        if away {
        } else if one_line {
            title_trunc(ui, &p, pos2(tx, cy), tw, &it.title, font_w(15., Weight::Semi), ink, it.explicit.then_some((14., t.tm)));
        } else {
            title_trunc(ui, &p, pos2(tx, cy - 10.), tw, &it.title, font_w(15., Weight::Semi), ink, it.explicit.then_some((14., t.tm)));
            let dx = self.source_mark_if(ui, self.sources.multi().then_some(it.src()), false, tx, cy + 11., t.tm);
            trunc(&p, pos2(tx + dx + if dx > 0. { 2. } else { 0. }, cy + 11.), tw - dx, sub, font(13.), t.tm);
        }
        let length = dur.map(|secs| format!("{}:{:02}", secs / 60, secs % 60));
        if liked {
            let star = Rect::from_center_size(pos2(slot_x, cy), vec2(40., 40.));
            let s = ui.interact(star, id.with("like"), Sense::click());
            if !away {
                if s.is_pointer_button_down_on() {
                    p.circle_filled(star.center(), 20., Color32::from_white_alpha(20));
                }
                icon(ui, icon!("starf"), star.center(), 20., t.ax);
            }
            if s.clicked() {
                self.data.like(ui.ctx(), tr.clone(), false);
            }
        } else if let Some(len) = length.as_ref().filter(|_| !away) {
            p.text(pos2(slot_x + 14., cy), Align2::RIGHT_CENTER, len, font(13.), t.tm);
        }
        let more = Rect::from_center_size(pos2(more_x, cy), vec2(40., 44.));
        let m = ui.interact(more, id.with("more"), Sense::click());
        if !away {
            if m.is_pointer_button_down_on() {
                p.circle_filled(more.center(), 20., Color32::from_white_alpha(20));
            }
            for dy in [-6.5, 0., 6.5] {
                p.circle_filled(pos2(more.center().x, cy + dy), 1.9, t.tm);
            }
        }
        squish(ui, from, center, 1. - 0.04 * k);
        crate::onboarding::settle(ui, from, row);
        // Holding the row is the same as its menu (egui reports a long press as a secondary click).
        if tap.menu_hold() {
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Heavy);
        }
        let opens = m.clicked() || tap.menu_click();
        if opens || up.is_some() {
            let mut s = super::lift::Spot::new(&tr.id, "song", &it.title, row);
            (s.url, s.explicit, s.art, s.glass) = (it.thumbnail.clone(), it.explicit, art_at, row.expand2(vec2(6., 0.)));
            (s.text, s.number, s.one_line, s.ink) = (Some(Rect::from_min_size(pos2(tx, cy - 24.), vec2(tw, 48.))), number, one_line, ink);
            (s.eq, s.give, s.press) = (now.then_some(self.pl.playing && !crate::gfx::reduced_motion()), 0.04 * k, press);
            (s.tail, s.liked, s.length, s.mark_gap) = (true, liked, length, 2.);
            // Alone on its line in the list, the artist still shows above the menu.
            s.sub = if one_line { tr.artists.join(", ") } else { sub.to_string() };
            s.mark = crate::live::source_icon(it.src()).filter(|_| !one_line && self.sources.multi());
            super::lift::note(ui.ctx(), id, opens, s);
        }
        if opens {
            self.ctx_menu = Some((more.center(), crate::menu::Target::Track(tr)));
        }
        tap.clicked()
    }

    /// The infinite two-row mosaic of square covers: no labels, free scrolling, wraps around.
    fn mosaic(&mut self, ui: &mut Ui, rect: Rect, items: &[&Item]) {
        if items.len() < 2 {
            return;
        }
        const S: f32 = 132.;
        const G: f32 = 8.;
        let n = items.len() & !1;
        let (_, row) = ui.allocate_space(vec2(rect.width(), 2. * S + G));
        let row = Rect::from_min_size(pos2(rect.min.x, row.min.y), row.size());
        let cols = n / 2;
        let period = cols as f32 * (S + G);
        let off = hscroll(ui, ui.scope_id().with("mosaic"), row, period, true);
        let first = (off / (S + G)).floor() as i32;
        // One more to the left: it shows under a rail.
        let mut c = first - 1;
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
                if !self.card_lift(ui, &hit, cell, it, draw, rad(14.), 0.04 * k, |_| {}) {
                    cover_at(ui, it.thumbnail.as_deref(), draw, rad(14.));
                }
                squish(ui, from, cell.center(), 1. - 0.04 * k);
                crate::onboarding::settle(ui, from, cell);
                if hit.clicked() {
                    self.play_item(ui.ctx(), it, &[]);
                }
            }
            c += 1;
        }
    }

    /// Greeting, sources line and chips. The greeting shares its line with the profile picture.
    fn phone_home_head(&mut self, ui: &mut Ui, rect: Rect, user: Option<&backend::User>) {
        let t = self.t;
        let x = rect.min.x + PAD;
        let f = font_w(30., Weight::Bold);
        let (_, r) = ui.allocate_space(vec2(rect.width(), 9. + 34.5 + 38. + 6. + 20.));
        let mut y = r.min.y + 9.;
        let w = rect.width() - 2. * PAD;
        match user {
            Some(u) => {
                trunc(ui.painter(), pos2(x, y + 17.), w - 52., &format!("{},", Self::greeting()), f.clone(), t.tx);
                y += 34.5;
                trunc(ui.painter(), pos2(x, y + 19.), w, &u.name, f, t.tx);
            }
            None => {
                trunc(ui.painter(), pos2(x, y + 17.), w - 52., Self::greeting(), f, t.tx);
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

    /// What was playing last: its cover, the song and what is left of it, and Play in the cover's own colour.
    fn resume_card(&mut self, ui: &mut Ui, rect: Rect, it: &Item, line: &str) {
        const ART: f32 = 116.;
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), ART + 18.));
        let cell = Rect::from_min_size(pos2(rect.min.x + PAD, r.min.y), vec2((rect.width() - 2. * PAD).min(560.), ART));
        let own = self.page_theme(ui.ctx(), it.thumbnail.as_deref());
        let hit = ui.interact(cell, ui.scope_id().with("resume"), Sense::click());
        let (k, from) = (held(ui, &hit), mark(ui));
        let art = Rect::from_min_size(cell.min, vec2(ART, ART));
        let badge = crate::live::list_badge(&it.id);
        let away = self.card_lift(ui, &hit, cell, it, art, rad(16.), 0.02 * k, |s| (s.thumb, s.badge) = (badge.is_some(), badge));
        super::morph::card(ui, "resume", &it.id, art, rad(16.), || match badge {
            _ if away => {}
            Some(_) => self.thumb_l(ui, it.thumbnail.as_deref(), art, 16., false, badge),
            None => cover_at(ui, it.thumbnail.as_deref(), art, rad(16.)),
        });
        let go = Rect::from_center_size(pos2(cell.max.x - 26., cell.center().y), vec2(52., 52.));
        let (x, w) = (art.max.x + 16., go.min.x - art.max.x - 32.);
        let g = wrapped(ui.painter(), &it.title, font_w(20., Weight::Bold), t.tx, w, 2);
        let mut y = cell.center().y - (g.size().y + 44.) / 2.;
        trunc(ui.painter(), pos2(x, y + 9.), w, "Pick up where you left off", font(13.), t.tm);
        y += 21.;
        let h = g.size().y;
        ui.painter().galley(pos2(x, y), g, t.tx);
        trunc(ui.painter(), pos2(x, y + h + 13.), w, line, font(13.), t.tm);
        let (play, gel) = liquid::plain_press_button(ui, &own, "resume-play", go, 26., own.ax, false);
        icon_scaled(ui, if self.pl.playing { icon!("pause") } else { icon!("play") }, gel.rect.center(), 22., gel.scale, own.on_ax);
        squish(ui, from, cell.center(), 1. - 0.02 * k);
        crate::onboarding::settle(ui, from, cell);
        if play.clicked() {
            self.pl.toggle(ui.ctx());
        } else if hit.clicked() {
            self.morph_from("resume", &it.id, it.thumbnail.as_deref(), badge);
            self.open_item(ui.ctx(), it);
        }
    }

    fn tiles(&mut self, ui: &mut Ui, rect: Rect, items: &[&Item]) {
        let t = self.t;
        let cols = tile_cols(rect);
        let w = (rect.width() - 2. * PAD - 8. * (cols - 1) as f32) / cols as f32;
        let rows = items.len().div_ceil(cols);
        let (_, r) = ui.allocate_space(vec2(rect.width(), rows as f32 * 64. - 8.));
        for (n, it) in items.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.min.x + PAD + (n % cols) as f32 * (w + 8.), r.min.y + (n / cols) as f32 * 64.), vec2(w, 56.));
            let hit = ui.interact(cell, ui.scope_id().with(("tile", n)), Sense::click());
            let k = held(ui, &hit);
            let from = mark(ui);
            let art = Rect::from_min_size(cell.min, crate::live::art_size(it, 56.));
            let left = CornerRadius { nw: 12, sw: 12, ne: 0, se: 0 };
            let badge = crate::live::list_badge(&it.id);
            let corners = if badge.is_some() { rad(12.) } else { left };
            let fill = t.s2.lerp_to_gamma(t.s3, k);
            let tw = cell.max.x - art.max.x - 10. - 8.;
            let away = self.card_lift(ui, &hit, cell, it, art, corners, 0.03 * k, |s| {
                (s.thumb, s.badge) = (badge.is_some(), badge);
                (s.text, s.wrapped) = (Some(Rect::from_min_size(pos2(art.max.x + 10., cell.center().y - 24.), vec2(tw, 48.))), true);
                (s.bg, s.glass) = (Some((cell, fill)), cell);
            });
            if !away {
                ui.painter().rect_filled(cell, rad(12.), fill);
            }
            super::morph::card(ui, "tiles", &it.id, art, corners, || match badge {
                _ if away => {}
                Some(_) => self.thumb_l(ui, it.thumbnail.as_deref(), art, 12., false, badge),
                None => cover_at(ui, it.thumbnail.as_deref(), art, left),
            });
            if !away {
                let g = wrapped(ui.painter(), &it.title, font_w(13., Weight::Semi), t.tx, tw, 2);
                ui.painter().galley(pos2(art.max.x + 10., cell.center().y - g.size().y / 2.), g, t.tx);
            }
            squish(ui, from, cell.center(), 1. - 0.03 * k);
            crate::onboarding::settle(ui, from, cell);
            if hit.clicked() {
                if it.r#type == "song" {
                    let q: Vec<&Item> = items.to_vec();
                    self.play_item(ui.ctx(), it, &q);
                } else {
                    self.morph_from("tiles", &it.id, it.thumbnail.as_deref(), badge);
                    self.open_item(ui.ctx(), it);
                }
            }
        }
    }

    fn home_bones(&self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        if CHIPS[self.home_chip].1.is_empty() {
            let cols = tile_cols(rect);
            let w = (rect.width() - 2. * PAD - 8. * (cols - 1) as f32) / cols as f32;
            let (_, r) = ui.allocate_space(vec2(rect.width(), (6 / cols) as f32 * 64. - 8.));
            for n in 0..6 {
                let cell = Rect::from_min_size(pos2(rect.min.x + PAD + (n % cols) as f32 * (w + 8.), r.min.y + (n / cols) as f32 * 64.), vec2(w, 56.));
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
        let lead = self.resume(ui.ctx());
        let d = self.data.clone();
        let pr = super::scroll::pull_refresh(ui, ("phone-home", self.home_chip), d.home.is_refreshing());
        if pr.triggered {
            d.home.refresh(ui.ctx(), self.home_loader());
        }
        let g = d.home.lock().clone();
        let secs: Option<&[Section]> = match &g {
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
        let lit = lead.as_ref().and_then(|l| l.0.thumbnail.clone()).or_else(|| secs.unwrap_or_default().iter().flat_map(|s| &s.items).find_map(|i| i.thumbnail.clone()));
        let sky = super::layout::screen(ui.ctx()).intersect(Rect::everything_right_of(super::layout::bleed(ui.ctx(), rect).min.x)).intersect(Rect::everything_left_of(rect.max.x));
        // Painted before `scroll::pre` so overscroll bounce (`scroll::post`) doesn't clip it to `rect` and chop the status bar.
        self.page_light(ui, None, sky, sky.min.y - self.phone.home_off, lit.as_deref());
        let (area, pend) = super::scroll::pre(ui, ("phone-home", self.home_chip), dev_scroll(ScrollArea::vertical().id_salt(("phone-home", self.home_chip)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)), false, pr.grabbing);
        let po = area.show(&mut super::layout::page_region(ui, rect), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (from, y) = (mark(ui), ui.cursor().min.y);
            self.phone_home_head(ui, rect, user.as_ref());
            crate::onboarding::settle(ui, from, Rect::from_x_y_ranges(rect.x_range(), y..=ui.cursor().min.y));
            match &g {
                State::Failed(e) => {
                    let (_, r) = ui.allocate_space(vec2(rect.width(), 60.));
                    trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, e, font(13.), self.t.tf);
                }
                State::Ready(_) => {
                    if let Some((it, line)) = lead.as_ref().filter(|_| self.home_chip == 0) {
                        self.resume_card(ui, rect, it, line);
                    }
                    if let Some(s) = quick {
                        let items: Vec<&Item> = s.items.iter().take(6).collect();
                        crate::gfx::no_glint(ui.ctx(), true);
                        self.tiles(ui, rect, &items);
                        crate::gfx::no_glint(ui.ctx(), false);
                    }
                    for (i, s) in rest.iter().enumerate() {
                        let items: Vec<&Item> = s.items.iter().filter(ok).collect();
                        if Some(i) == mosaic {
                            let sq: Vec<&Item> = items.iter().copied().filter(|i| i.r#type != "song" && i.r#type != "artist" && !crate::live::is_wide_item(i)).collect();
                            if sq.len() >= 2 {
                                if self.section_head(ui, rect, &s.title, s.source.as_deref(), true) {
                                    let all: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
                                    self.open_shelf(&s.title, &all);
                                }
                                self.mosaic(ui, rect, &sq);
                            }
                        } else if Some(i) == jump {
                            if self.section_head(ui, rect, &s.title, s.source.as_deref(), true) {
                                let all: Vec<Item> = items.iter().map(|i| (*i).clone()).collect();
                                self.open_shelf(&s.title, &all);
                            }
                            let songs: Vec<&Item> = items.iter().copied().filter(|i| i.r#type == "song").collect();
                            let (rh, _) = self.row_metrics();
                            ui.allocate_space(vec2(rect.width(), 8.));
                            let cols = list_cols(rect);
                            let shown = songs.len().min(4);
                            let (_, body) = ui.allocate_space(vec2(rect.width(), shown.div_ceil(cols) as f32 * rh));
                            for (n, it) in songs.iter().take(shown).enumerate() {
                                let row = list_cell(rect, body.min.y, rh, cols, n);
                                if ui.is_rect_visible(row) {
                                    if self.song_row(ui, row, it, None, ("jump", n)) {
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
            ui.add_space(bottom(ui.ctx()));
        });
        super::scroll::post(ui.ctx(), pend, &po);
        let _ = po;
        self.phone.home_off = po.state.clamped_offset().y;
        drop(g);
        if pr.disp > 1. {
            let p = ui.painter().with_clip_rect(Rect::from_min_max(pos2(rect.min.x, rect.min.y + TOP - 4.), rect.max));
            let center = pos2(rect.center().x, rect.min.y + TOP - 8. + pr.disp);
            let alpha = (pr.disp / 18.).clamp(0., 1.);
            let r = 14. + 6. * alpha;
            let bubble = Rect::from_center_size(center, vec2(r * 2., r * 2.));
            let corner = crate::glass::capsule((bubble.width(), bubble.height()));
            let tinted = pr.armed || pr.refreshing;
            let tint = tinted.then_some((self.t.axc, 0.65));
            let bid = ui.scope_id().with(("home-pull-bubble", self.home_chip));
            let bd = liquid::surface_adaptive(&p, &self.t, bid, bubble, corner, r, MaterialKind::Regular, alpha, None, tint, !tinted);
            let bt = if tinted { self.t } else { bd.ink_theme(&self.t) };
            if pr.refreshing {
                crate::page::spinner(&p, center, r * 0.55, ui.input(|i| i.time) as f32, bt.ax.gamma_multiply(alpha));
            } else {
                let col = if pr.armed { bt.ax } else { bt.tm }.gamma_multiply(alpha);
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
