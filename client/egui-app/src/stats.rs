//! History & stats: a header washed in the top song's cover with the range's totals, then activity as a dot matrix beside
//! each source's share and the plays by hour, the top artists and songs as rails, and the plays by day. All from the
//! daemon's play log (every source); the range and source chips scope all of it.

use crate::gfx::Hold as _;
use crate::app::App;
use crate::data::{Bar, Item, Log, Range, State, Stats, Track};
use crate::gfx::*;
use crate::menu::Target;
use crate::theme::{oklch, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Painter, Rect, ScrollArea, Shape, Stroke};
use std::sync::Arc;

/// Plays listed at first, and added by each "Show more".
pub(crate) const PAGE: usize = 50;
const PANEL_H: f32 = 268.;

pub(crate) fn duration(secs: u32) -> (u32, u32) {
    (secs / 3600, secs / 60 % 60)
}

pub(crate) fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn phrase(r: Range) -> &'static str {
    ["listened this week", "listened this month", "listened this year", "listened in total"][r as usize]
}

/// The page's own state: what it is scoped to, and the numbers for that scope until either changes.
pub struct StatsUi {
    pub(crate) range: Range,
    /// Source id the page is limited to; none for all of them.
    pub(crate) src: Option<String>,
    pub(crate) shown: usize,
    cache: Option<((Range, Option<String>, usize), Arc<Stats>)>,
}

impl Default for StatsUi {
    fn default() -> Self {
        StatsUi { range: Range::Week, src: None, shown: PAGE, cache: None }
    }
}

impl StatsUi {
    pub(crate) fn stats(&mut self, log: &Arc<Log>) -> Arc<Stats> {
        let key = (self.range, self.src.clone(), Arc::as_ptr(log) as usize);
        match &self.cache {
            Some((k, s)) if *k == key => s.clone(),
            _ => {
                let s = Arc::new(log.stats(self.range, self.src.as_deref()));
                self.cache = Some((key, s.clone()));
                s
            }
        }
    }
}

/// Ring and legend colours: the accent, then two hues spaced from it at the same lightness.
pub(crate) fn shades(t: &Theme) -> [Color32; 3] {
    let l = if t.dark { 0.76 } else { 0.55 };
    [t.ax, oklch(l, 0.13, t.hue + 120.), oklch(l, 0.1, t.hue + 220.)]
}

/// Right-aligned pill chips ending at `right`; returns the index clicked, else `cur`.
fn pills(ui: &egui::Ui, t: &Theme, key: &str, right: f32, cy: f32, labels: &[&str], cur: usize) -> usize {
    let f = font_w(13., Weight::Semi);
    let p = ui.painter();
    let ws: Vec<f32> = labels.iter().map(|l| text_w(p, l, f.clone()) + 26.).collect();
    let mut x = right - ws.iter().sum::<f32>() - 6. * (labels.len() - 1) as f32;
    let mut sel = cur;
    for (i, (l, w)) in labels.iter().zip(&ws).enumerate() {
        let r = Rect::from_min_size(pos2(x, cy - 16.), vec2(*w, 32.));
        let hit = press(ui, (key, i), r);
        let on = i == cur;
        p.rect_filled(r, rad(16.), if on { t.tx } else if hit.hovered() { t.s3 } else { t.s2 });
        p.text(r.center(), Align2::CENTER_CENTER, l, f.clone(), if on { t.s1 } else { t.tx });
        if hit.clicked() {
            sel = i;
        }
        x += w + 6.;
    }
    sel
}

/// Activity: each step (day or month) is its own block of dot columns. Inside a block the columns follow a smoothed curve
/// toward the neighbouring steps, the top dot of each column lights by the fraction left over, and lit dots fade with depth
/// so the curve's edge reads as the line. The busiest step (or the hovered one) is drawn in the text colour.
pub(crate) fn dots(p: &Painter, t: &Theme, r: Rect, bars: &[Bar], hover: Option<usize>) -> f32 {
    const PITCH: f32 = 8.;
    const R: f32 = 2.2;
    let n = bars.len().max(1);
    let max = bars.iter().map(|b| b.plays).max().unwrap_or(0).max(1) as f32;
    let peak = bars.iter().enumerate().max_by_key(|(i, b)| (b.plays, *i)).map(|(i, _)| i);
    let rows = ((r.height() - 2.) / PITCH).floor().max(1.) as usize;
    let gap = if n > 12 { 3. } else { 6. };
    let bw = (r.width() - gap * (n - 1) as f32) / n as f32;
    let cols = (((bw + PITCH - 2. * R) / PITCH).floor() as usize).max(1);
    let smooth = |x: f32| x * x * (3. - 2. * x);
    let v = |i: usize| bars.get(i).map_or(0., |b| b.plays as f32);
    for d in 0..n {
        let x0 = r.min.x + d as f32 * (bw + gap) + (bw - (cols - 1) as f32 * PITCH) / 2.;
        let on = hover.or(peak) == Some(d);
        for c in 0..cols {
            let x = x0 + c as f32 * PITCH;
            let f = (d as f32 + (c as f32 + 0.5) / cols as f32 - 0.5).clamp(0., (n - 1) as f32);
            let (i, j) = (f.floor() as usize, (f.floor() as usize + 1).min(n - 1));
            // Only blend between two played steps; an empty neighbour must not look lit.
            let level = if v(i) == 0. || v(j) == 0. { v(d) } else { v(i) + (v(j) - v(i)) * smooth(f - f.floor()) } / max * rows as f32;
            for row in 0..rows {
                let y = r.max.y - R - 1. - row as f32 * PITCH;
                p.circle_filled(pos2(x, y), R, t.s3);
                let depth = level - row as f32;
                let a = depth.clamp(0., 1.) * (1. - (depth - 1.5).max(0.) * 0.11).max(0.22);
                if a > 0. {
                    p.circle_filled(pos2(x, y), R, if on && depth < 3. { t.tx } else { t.ax }.gamma_multiply(a));
                }
            }
        }
    }
    bw + gap
}

/// Time of day: 24 spokes of dots, midnight at the top, lit by the same rule as the activity dots.
pub(crate) fn clock(p: &Painter, t: &Theme, c: egui::Pos2, size: f32, hours: &[usize; 24]) {
    const DOTS: usize = 7;
    const R: f32 = 2.2;
    let r0 = 22.;
    let step = (size / 2. - r0 - 22.) / (DOTS - 1) as f32;
    let max = hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    let peak = hours.iter().enumerate().max_by_key(|(i, n)| (**n, usize::MAX - i)).map(|(i, _)| i);
    for (h, n) in hours.iter().enumerate() {
        let ang = h as f32 / 24. * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let level = *n as f32 / max * DOTS as f32;
        for d in 0..DOTS {
            let at = c + vec2(ang.cos(), ang.sin()) * (r0 + d as f32 * step);
            p.circle_filled(at, R, t.s3);
            let a = (level - d as f32).clamp(0., 1.);
            if a > 0. && *n > 0 {
                p.circle_filled(at, R, if Some(h) == peak { t.tx } else { t.ax }.gamma_multiply(a));
            }
        }
    }
    for (h, l) in [(0, "12a"), (6, "6a"), (12, "12p"), (18, "6p")] {
        let ang = h as f32 / 24. * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        p.text(c + vec2(ang.cos(), ang.sin()) * (r0 + (DOTS - 1) as f32 * step + 11.), Align2::CENTER_CENTER, l, font_w(11., Weight::Semi), t.tm);
    }
}

/// Concentric arcs from the top, clockwise, one per share (outermost first), on faint full tracks, with round ends.
pub(crate) fn ring(p: &Painter, t: &Theme, c: egui::Pos2, outer: f32, shares: &[(f32, Color32)]) {
    const W: f32 = 8.;
    for (i, (share, col)) in shares.iter().take(3).enumerate() {
        let r = outer - W / 2. - i as f32 * (W + 4.);
        let at = |a: f32| c + vec2((a - std::f32::consts::FRAC_PI_2).cos(), (a - std::f32::consts::FRAC_PI_2).sin()) * r;
        let arc = |sweep: f32, col: Color32| {
            let n = ((sweep * r / 3.) as usize).max(2);
            p.add(Shape::line((0..=n).map(|k| at(sweep * k as f32 / n as f32)).collect(), Stroke::new(W, col)));
        };
        // Track and fill share one polyline, so they can't drift apart.
        arc(std::f32::consts::TAU, t.s3);
        let sweep = share.clamp(0., 1.) * std::f32::consts::TAU;
        if sweep <= 0. {
            continue;
        }
        arc(sweep, *col);
        p.circle_filled(at(0.), W / 2., *col);
        p.circle_filled(at(sweep), W / 2., *col);
    }
}

/// Panel with its title, and a note on the right (under the title when they would touch).
fn panel(p: &Painter, t: &Theme, r: Rect, title: &str, note: &str) {
    p.rect_filled(r, rad(16.), t.s2);
    p.text(pos2(r.min.x + 18., r.min.y + 26.), Align2::LEFT_CENTER, title, font_w(15., Weight::Bold), t.tx);
    if text_w(p, title, font_w(15., Weight::Bold)) + text_w(p, note, font(12.5)) + 52. < r.width() {
        p.text(pos2(r.max.x - 18., r.min.y + 26.), Align2::RIGHT_CENTER, note, font(12.5), t.tm);
    } else {
        trunc(p, pos2(r.min.x + 18., r.min.y + 45.), r.width() - 36., note, font(12.5), t.tm);
    }
}

impl App {
    pub fn stats_page(&mut self, ui: &mut egui::Ui, card: Rect) {
        let (t, d) = (self.t, self.data.clone());
        let p = ui.painter().clone();
        let inset = self.page_top_inset();
        let y0 = card.min.y + inset;
        let (l, w) = (card.min.x + 22., card.width() - 44.);
        let top = y0 + 74.;
        d.ensure_history(ui.ctx());
        let log = match &*d.history.lock() {
            State::Ready(l) => l.clone(),
            State::Failed(e) => return self.note(ui, card, top, e),
            _ => return self.stats_skeleton(ui, card, top),
        };
        // The range chips sit beside the title, or under it when the page is too narrow for both.
        let labels: Vec<&str> = Range::ALL.iter().map(|r| r.label()).collect();
        let chips_w = labels.iter().map(|s| text_w(&p, s, font_w(13., Weight::Semi)) + 32.).sum::<f32>();
        let stacked = text_w(&p, "History & stats", font_w(30., Weight::Extra)) + chips_w + 24. > w;
        trunc(&p, pos2(l, y0 + 40.), w, "History & stats", font_w(30., Weight::Extra), t.tx);
        if log.0.is_empty() {
            return self.note(ui, card, top, "Nothing here yet. A song is logged once it has played for 30 seconds, from any source (not during a private session).");
        }
        let rcur = Range::ALL.iter().position(|r| *r == self.stats_ui.range).unwrap_or(0);
        let r = if stacked { pills(ui, &t, "stats-range", l + chips_w - 6., top + 12., &labels, rcur) } else { pills(ui, &t, "stats-range", l + w, y0 + 40., &labels, rcur) };
        let top = if stacked { top + 44. } else { top };
        if r != rcur {
            (self.stats_ui.range, self.stats_ui.shown) = (Range::ALL[r], PAGE);
        }
        let st = self.stats_ui.stats(&log);

        let area = Rect::from_min_max(pos2(card.min.x, top - 8.), card.max);
        let mut lui = App::region(ui, area);
        let mut play: Option<(Vec<Track>, usize)> = None;
        let mut menu: Option<(egui::Pos2, Target)> = None;
        let mut pick: Option<Option<String>> = None;
        let mut more = false;
        let selected = self.stats_ui.src.clone();
        let range = self.stats_ui.range;
        let shown_max = self.stats_ui.shown;
        let out = ScrollArea::vertical().id_salt("stats").auto_shrink(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let full = area.width();
            let p = ui.painter().clone();
            ui.add_space(8.);

            // Source chips: each names its plays in range, so the filter doubles as a summary. They wrap when they don't fit.
            let order = self.sources.names();
            let mut ids: Vec<(String, usize, u32)> = st.sources.clone();
            ids.sort_by_key(|s| order.iter().position(|(o, _)| *o == s.0).unwrap_or(usize::MAX));
            let all_plays: usize = ids.iter().map(|s| s.1).sum();
            let chips: Vec<(Option<String>, String, usize)> =
                std::iter::once((None, "All sources".to_string(), all_plays)).chain(ids.iter().map(|(id, n, _)| (Some(id.clone()), self.sources.name(id), *n))).collect();
            let (fb, fs) = (font_w(13., Weight::Bold), font(11.5));
            let widths: Vec<f32> = chips.iter().map(|(_, name, n)| 10. + 20. + 9. + text_w(&p, name, fb.clone()).max(text_w(&p, &plural(*n, "play"), fs.clone())) + 14.).collect();
            let mut rows_n = 1;
            let mut x = 0.;
            for cw in &widths {
                if x > 0. && x + cw > w {
                    (rows_n, x) = (rows_n + 1, 0.);
                }
                x += cw + 8.;
            }
            let (_, cr) = ui.allocate_space(vec2(full, rows_n as f32 * 52.));
            let (mut x, mut y) = (l, cr.min.y);
            for (i, ((id, name, n), cw)) in chips.iter().zip(&widths).enumerate() {
                if x > l && x + cw > l + w {
                    (x, y) = (l, y + 52.);
                }
                let b = Rect::from_min_size(pos2(x, y), vec2(*cw, 44.));
                let on = selected == *id;
                let hit = press(ui, ("stats-src", i), b);
                p.rect_filled(b, rad(12.), if on { t.tx } else if hit.hovered() { t.s3 } else { t.s2 });
                let ink = if on { t.s1 } else { t.tx };
                let ic = pos2(b.min.x + 20., b.center().y);
                match id.as_deref().and_then(crate::live::source_icon) {
                    Some(uri) => icon(ui, uri, ic, 20., ink),
                    None => {
                        for (dx, dy) in [(-5., -5.), (5., -5.), (-5., 5.), (5., 5.)] {
                            p.rect_filled(Rect::from_center_size(ic + vec2(dx, dy) * 0.9, vec2(8., 8.)), rad(2.), ink);
                        }
                    }
                }
                p.text(pos2(b.min.x + 39., b.center().y - 8.), Align2::LEFT_CENTER, name, fb.clone(), ink);
                p.text(pos2(b.min.x + 39., b.center().y + 9.), Align2::LEFT_CENTER, plural(*n, "play"), fs.clone(), ink.gamma_multiply(0.7));
                if hit.clicked() && !on {
                    pick = Some(id.clone());
                }
                x += cw + 8.;
            }

            // Header: washed in the top song's cover. Time, then the counts, then the top song and artist, each named.
            ui.add_space(8.);
            let wide = w >= 740.;
            let narrow = w < 500.;
            let hero_h = if wide { 132. } else if narrow { 286. } else { 184. } + 44.;
            let (_, hr) = ui.allocate_space(vec2(full, hero_h));
            let hero = Rect::from_min_size(pos2(l, hr.min.y), vec2(w, hero_h));
            let top_song = st.top_songs.first();
            let cover = top_song.and_then(|(it, _)| it.thumbnail.clone());
            match cover.as_deref().and_then(|u| self.g.backdrop(ui.ctx(), u)) {
                Some(tex) => {
                    egui::Image::new(sized(tex, 1.)).uv(Rect::from_min_max(pos2(0., 0.12), pos2(1., 0.38))).fit_to_exact_size(hero.size()).corner_radius(rad(20.)).paint_at(ui, hero);
                    p.rect_filled(hero, rad(20.), Color32::from_black_alpha(if cover.as_deref().is_some_and(|u| self.g.light(u)) { 140 } else { 105 }));
                }
                None => {
                    p.rect_filled(hero, rad(20.), t.axc);
                }
            }
            let (ink, soft) = (Color32::WHITE, Color32::from_white_alpha(215));
            let (hx, hy) = (hero.min.x + 24., hero.min.y + 22.);
            // Column 1: when, the change against the period before, and the time.
            let when = match range {
                Range::Week => "Past 7 days",
                Range::Month => "Past 30 days",
                Range::Year => "Past year",
                Range::All => "All time",
            };
            let ww = text_w(&p, when, font_w(13., Weight::Semi));
            p.text(pos2(hx, hy + 8.), Align2::LEFT_CENTER, when, font_w(13., Weight::Semi), soft);
            if let Some(prev) = st.prev_secs.filter(|p| *p > 0) {
                let pct = ((st.secs as f32 / prev as f32 - 1.) * 100.).round() as i32;
                let txt = format!("{}%", pct.abs());
                let cw = text_w(&p, &txt, font_w(12.5, Weight::Bold)) + 30.;
                let chip = Rect::from_min_size(pos2(hx + ww + 8., hy - 2.), vec2(cw, 20.));
                p.rect_filled(chip, rad(10.), Color32::from_white_alpha(40));
                let (ax, ay) = (chip.min.x + 12., chip.center().y);
                let dir = if pct < 0 { 1. } else { -1. };
                let s = Stroke::new(1.8, ink);
                p.line_segment([pos2(ax, ay - 4. * dir), pos2(ax, ay + 4. * dir)], s);
                p.line_segment([pos2(ax - 3.5, ay + 0.5 * dir), pos2(ax, ay + 4. * dir)], s);
                p.line_segment([pos2(ax + 3.5, ay + 0.5 * dir), pos2(ax, ay + 4. * dir)], s);
                p.text(pos2(chip.min.x + 20., ay), Align2::LEFT_CENTER, &txt, font_w(12.5, Weight::Bold), ink);
                let tip_hit = ui.interact(chip, ui.scope_id().with("stats-delta"), egui::Sense::hover());
                crate::tip::tip(&tip_hit, &t, &format!("Listening time compared with the {} before", ["week", "month", "year", ""][range as usize]), false);
            }
            let (h, m) = duration(st.secs);
            let mut tx = hx;
            for (v, unit) in [(h.to_string(), "h"), (format!("{m:02}"), "m")] {
                let g = p.layout_no_wrap(v, font_w(58., Weight::Extra), ink);
                let gw = g.size().x;
                p.galley(pos2(tx, hy + 22.), g, ink);
                p.text(pos2(tx + gw + 2., hy + 76.), Align2::LEFT_BOTTOM, unit, font_w(28., Weight::Bold), soft);
                tx += gw + 2. + text_w(&p, unit, font_w(28., Weight::Bold)) + 8.;
            }
            p.text(pos2(hx, hy + 96.), Align2::LEFT_CENTER, phrase(range), font(13.), soft);
            let col1 = (tx - hx).max(220.) + 24.;
            // Column 2: counts as a 2x2 grid (one row of four when narrow).
            let counts = [(st.plays.to_string(), "plays"), (st.songs.to_string(), "songs"), (st.artists.to_string(), "artists"), (st.days_active.to_string(), "days active")];
            let (gx, gy, gw) = if wide { (hx + col1 + 24., hy + 8., (w * 0.26).max(170.)) } else if narrow { (hx, hy + 124., w - 48.) } else { (hx + col1 + 24., hy + 8., w - col1 - 72.) };
            if wide || !narrow {
                p.vline(gx - 24., hero.min.y + 22.0..=hy + 110., Stroke::new(1., Color32::from_white_alpha(40)));
            }
            for (i, (v, label)) in counts.iter().enumerate() {
                let (cx, cy) = if narrow { (gx + i as f32 * gw / 4., gy) } else { (gx + (i % 2) as f32 * gw / 2., gy + (i / 2) as f32 * 52.) };
                p.text(pos2(cx, cy + 12.), Align2::LEFT_CENTER, v, font_w(if narrow { 20. } else { 24. }, Weight::Extra), ink);
                p.text(pos2(cx, cy + 34.), Align2::LEFT_CENTER, *label, font(12.5), soft);
            }
            // Column 3: the top song and artist, each with what it is and its plays.
            let (tx3, ty3, tw3) = if wide { (gx + gw + 24., hy + 6., hero.max.x - 24. - (gx + gw + 24.)) } else if narrow { (hx, hy + 180., w - 48.) } else { (hx, hy + 134., w - 48.) };
            if wide {
                p.vline(tx3 - 24., hero.min.y + 22.0..=hy + 110., Stroke::new(1., Color32::from_white_alpha(40)));
            }
            let side = !wide && !narrow;
            let artist = st.top_artists.first();
            let artist_pic = artist.and_then(|(name, id, _)| self.artist_pic(ui, name, id.as_deref()).0);
            let entries: Vec<(Option<String>, bool, String, String, String)> = [
                top_song.map(|(it, n)| (it.thumbnail.clone(), false, format!("Top song · {}", plural(*n, "play")), it.title.clone(), it.sub().to_string())),
                artist.map(|(name, _, n)| (artist_pic.clone(), true, format!("Top artist · {}", plural(*n, "play")), name.clone(), st.top_artists.get(1).map_or(String::new(), |b| format!("ahead of {}", b.0)))),
            ]
            .into_iter()
            .flatten()
            .collect();
            for (i, (pic, round, kicker, title, sub)) in entries.iter().enumerate() {
                let (ex, ey, ew) = if side { (tx3 + i as f32 * tw3 / 2., ty3, tw3 / 2. - 12.) } else { (tx3, ty3 + i as f32 * 58., tw3) };
                let art = Rect::from_min_size(pos2(ex, ey), vec2(48., 48.));
                if *round {
                    self.avatar(ui, pic.as_deref(), art.center(), 24., Some(title));
                } else {
                    self.thumb(ui, pic.as_deref(), art, 8.);
                }
                let (lx, lw) = (ex + 60., ew - 60.);
                trunc(&p, pos2(lx, ey + 8.), lw, kicker, font(12.), soft);
                trunc(&p, pos2(lx, ey + 25.), lw, title, font_w(14.5, Weight::Bold), ink);
                trunc(&p, pos2(lx, ey + 42.), lw, sub, font(12.5), soft);
            }

            // Charts: activity beside the sources ring and the clock (one row when wide; activity alone above the pair otherwise).
            ui.add_space(14.);
            let three = w >= 780.;
            let (act, pair_y) = if three { (Rect::from_min_size(pos2(l, 0.), vec2((w - 28.) * 0.49, PANEL_H)), 0.) } else { (Rect::from_min_size(pos2(l, 0.), vec2(w, 232.)), 246.) };
            let (_, cr) = ui.allocate_space(vec2(full, if three { PANEL_H } else { pair_y + if narrow { 230. } else { PANEL_H } }));
            let act = act.translate(vec2(0., cr.min.y));
            let pw = if three { (w - act.width() - 28.) / 2. } else { (w - 14.) / 2. };
            let src_r = Rect::from_min_size(if three { pos2(act.max.x + 14., cr.min.y) } else { pos2(l, cr.min.y + pair_y) }, vec2(pw, if three || !narrow { PANEL_H } else { 230. }));
            let clk_r = src_r.translate(vec2(pw + 14., 0.));

            let busiest = st.bars.iter().max_by_key(|b| b.plays).filter(|b| b.plays > 0);
            panel(&p, &t, act, "Listening activity", &busiest.map_or(String::new(), |b| format!("busiest {} · {}", b.name, plural(b.plays, "play"))));
            let plot = Rect::from_min_max(pos2(act.min.x + 18., act.min.y + 50.), pos2(act.max.x - 18., act.max.y - 46.));
            let hit = ui.interact(plot, ui.scope_id().with("stats-dots"), egui::Sense::hover());
            let n = st.bars.len().max(1);
            let pitch_guess = (plot.width() + if n > 12 { 3. } else { 6. }) / n as f32;
            let hover = hit.hover_pos().map(|h| (((h.x - plot.min.x) / pitch_guess) as usize).min(n - 1));
            let pitch = dots(&p, &t, plot, &st.bars, hover);
            for (i, b) in st.bars.iter().enumerate() {
                let cx = plot.min.x + i as f32 * pitch + (pitch - if n > 12 { 3. } else { 6. }) / 2.;
                let strong = busiest.is_some_and(|x| std::ptr::eq(x, b));
                if !b.label.is_empty() {
                    p.text(pos2(cx, plot.max.y + 14.), Align2::CENTER_CENTER, &b.label, font_w(12., if strong { Weight::Bold } else { Weight::Medium }), if strong { t.tx } else { t.tm });
                }
                if !b.sub.is_empty() {
                    p.text(pos2(cx, plot.max.y + 29.), Align2::CENTER_CENTER, &b.sub, font(11.), t.tm);
                }
            }
            if let Some(b) = hover.and_then(|i| st.bars.get(i)) {
                crate::tip::tip(&hit, &t, &format!("{} · {}", b.name, plural(b.plays, "play")), false);
            }

            // Sources: always every source in range, whatever the chip, so the shares stay comparable.
            panel(&p, &t, src_r, "Sources", "share of plays");
            let total = st.sources.iter().map(|s| s.1).sum::<usize>().max(1) as f32;
            let cols = shades(&t);
            let shares: Vec<(f32, Color32)> = st.sources.iter().zip(cols).map(|(s, c)| (s.1 as f32 / total, c)).collect();
            let small = src_r.height() < PANEL_H;
            let rc = pos2(src_r.center().x, src_r.min.y + if small { 116. } else { 112. });
            let outer = if small { 50. } else { 58. };
            ring(&p, &t, rc, outer, &shares);
            p.text(rc - vec2(0., 7.), Align2::CENTER_CENTER, all_plays.to_string(), font_w(18., Weight::Extra), t.tx);
            p.text(rc + vec2(0., 11.), Align2::CENTER_CENTER, "plays", font(11.), t.tm);
            for (i, ((id, n, _), col)) in st.sources.iter().zip(cols).enumerate() {
                let y = rc.y + outer + 22. + i as f32 * 20.;
                p.circle_filled(pos2(src_r.min.x + 22., y), 4.5, col);
                trunc(&p, pos2(src_r.min.x + 34., y), src_r.width() - 90., &self.sources.name(id).replace(" Music", ""), font_w(12.5, Weight::Bold), t.tx);
                p.text(pos2(src_r.max.x - 18., y), Align2::RIGHT_CENTER, format!("{:.0}%", 100. * *n as f32 / total), font(12.5), t.tm);
            }

            let peak = st.hours.iter().enumerate().max_by_key(|(i, n)| (**n, usize::MAX - i)).filter(|(_, n)| **n > 0).map(|(h, _)| h);
            panel(&p, &t, clk_r, "Time of day", &peak.map_or(String::new(), |h| format!("busiest {} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "am" } else { "pm" })));
            let size = (clk_r.width() - 28.).min(clk_r.height() - 56.).min(214.);
            clock(&p, &t, pos2(clk_r.center().x, clk_r.min.y + 44. + (clk_r.height() - 44.) / 2.), size, &st.hours);

            // Top artists and songs as rails, with the shelves' own arrows.
            ui.add_space(14.);
            let artists: Vec<Item> = st
                .top_artists
                .iter()
                .map(|(name, id, n)| {
                    let (thumbnail, id) = self.artist_pic(ui, name, id.as_deref());
                    // An artist found nowhere yet is a card that opens nothing, rather than an artist page without an id.
                    Item { r#type: if id.is_some() { "artist" } else { "" }.into(), id: id.unwrap_or_default(), title: name.clone(), subtitle: Some(plural(*n, "play")), thumbnail, ..Default::default() }
                })
                .collect();
            if !artists.is_empty() {
                self.carousel(ui, (l - 8., w + 16., full), "Top artists", artists.iter(), 900, false);
            }
            let songs: Vec<Item> = st.top_songs.iter().map(|(it, n)| Item { subtitle: Some(format!("{} · {}", it.sub(), plural(*n, "play"))), ..it.clone() }).collect();
            if !songs.is_empty() {
                self.carousel(ui, (l - 8., w + 16., full), "Top songs", songs.iter(), 901, false);
            }

            // Plays by local day, newest first.
            ui.add_space(10.);
            let (_, hd) = ui.allocate_space(vec2(full, 44.));
            p.text(pos2(l, hd.center().y), Align2::LEFT_CENTER, "History", font_w(20., Weight::Extra), t.tx);
            if st.days.is_empty() {
                let (_, r) = ui.allocate_space(vec2(full, 44.));
                trunc(&p, pos2(l, r.center().y), w, "Nothing played in this range", font(13.), t.tm);
            }
            let mut left = shown_max;
            let recent: Vec<Track> = st.days.iter().flat_map(|(_, v)| v).take(shown_max).map(|p| p.track.clone()).collect();
            let mut n = 0;
            let tag = w >= 560.;
            for (title, plays) in &st.days {
                if left == 0 {
                    break;
                }
                let (_, h) = ui.allocate_space(vec2(full, 34.));
                let secs: u32 = plays.iter().map(|p| p.track.duration_sec.unwrap_or(0)).sum();
                let (dh, dm) = duration(secs);
                p.text(pos2(l + 4., h.max.y - 12.), Align2::LEFT_CENTER, title, font_w(13., Weight::Bold), t.tm);
                p.text(pos2(l + w - 4., h.max.y - 12.), Align2::RIGHT_CENTER, format!("{} · {}", plural(plays.len(), "play"), if dh > 0 { format!("{dh}h {dm}m") } else { format!("{dm}m") }), font(12.5), t.tm);
                for pl in plays.iter().take(left) {
                    let it = pl.track.item();
                    let (_, row) = ui.allocate_space(vec2(full, 56.));
                    let row = Rect::from_min_size(pos2(l, row.min.y), vec2(w, 56.));
                    let hit = tonal(ui, &t, ("recent", n), row, 12., None);
                    if hit.clicked() {
                        play = Some((recent.clone(), n));
                    }
                    if let (true, Some(pos)) = (hit.menu_click(), hit.interact_pointer_pos()) {
                        menu = Some((pos, Target::Track(pl.track.clone())));
                    }
                    n += 1;
                    let cy = row.center().y;
                    self.thumb(ui, it.thumbnail.as_deref(), Rect::from_center_size(pos2(row.min.x + 32., cy), vec2(40., 40.)), 6.);
                    let at = {
                        use chrono::TimeZone;
                        chrono::Local.timestamp_millis_opt(pl.at).single().map_or(String::new(), |d| d.format("%H:%M").to_string())
                    };
                    let right = if tag { 300. } else { 110. };
                    let tw = w - 64. - right;
                    trunc(&p, pos2(row.min.x + 64., cy - 9.), tw, &it.title, font_w(14., Weight::Bold), t.tx);
                    trunc(&p, pos2(row.min.x + 64., cy + 9.), tw, it.sub(), font(12.5), t.tm);
                    let mut rx = row.max.x - 12.;
                    if tag {
                        let name = self.sources.name(&pl.track.source);
                        let nw = text_w(&p, &name, font_w(12., Weight::Semi));
                        p.text(pos2(rx, cy), Align2::RIGHT_CENTER, &name, font_w(12., Weight::Semi), t.tm);
                        if let Some(uri) = crate::live::source_icon(&pl.track.source) {
                            icon(ui, uri, pos2(rx - nw - 12., cy), 15., t.tm);
                        }
                        rx -= 150.;
                    }
                    p.text(pos2(rx, cy), Align2::RIGHT_CENTER, pl.track.dur(), font(13.), t.tm);
                    p.text(pos2(rx - 60., cy), Align2::RIGHT_CENTER, at, font(13.), t.tm);
                }
                left -= plays.len().min(left);
            }
            if st.plays > shown_max {
                ui.add_space(12.);
                let (_, r) = ui.allocate_space(vec2(full, 40.));
                let label = format!("Show more · {} left", st.plays - shown_max);
                let bw = text_w(&p, &label, font_w(13.5, Weight::Bold)) + 36.;
                let b = Rect::from_center_size(pos2(l + w / 2., r.center().y), vec2(bw, 36.));
                if tonal(ui, &t, "stats-more", b, 18., Some(t.s2)).clicked() {
                    more = true;
                }
                p.text(b.center(), Align2::CENTER_CENTER, label, font_w(13.5, Weight::Bold), t.tx);
            }
            ui.add_space(crate::gfx::MINI_GUTTER);
        });
        scroll_fades(&lui, &out, self.page_bg());
        if let Some(src) = pick {
            (self.stats_ui.src, self.stats_ui.shown) = (src, PAGE);
        }
        if more {
            self.stats_ui.shown += PAGE;
        }
        if let Some((list, i)) = play {
            let here = Some(crate::data::Origin::new("history", "", "History"));
            self.pl.play_tracks(ui.ctx(), &list, i, false, here);
        }
        if let Some(m) = menu {
            self.ctx_menu = Some(m);
        }
    }

    /// History only names artists: the picture (and, when no song gave it, the id) comes from their page or a search.
    pub(crate) fn artist_pic(&self, ui: &egui::Ui, name: &str, id: Option<&str>) -> (Option<String>, Option<String>) {
        match id {
            Some(id) => match &*self.data.detail(ui.ctx(), "artists", id).lock() {
                State::Ready(x) => (x.item.thumbnail.clone(), Some(id.into())),
                _ => (None, Some(id.into())),
            },
            None => match &*self.data.search_items(ui.ctx(), name, "artist", 0).lock() {
                State::Ready(v) => v.iter().find(|a| a.title.eq_ignore_ascii_case(name)).map_or((None, None), |a| (a.thumbnail.clone(), Some(a.id.clone()))),
                _ => (None, None),
            },
        }
    }
}
