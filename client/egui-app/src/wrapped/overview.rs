//! The last page: the year as a board of cards, each a small version of its page.

use super::pages::{Go, Page};
use super::shapes::spring;
use super::{hex, pill, Ink, Show, View, INK, ORANGE, PALE, PINK, PURPLE};
use crate::data::Track;
use crate::gfx::*;
use chrono::Datelike;
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Galley, Mesh, Pos2, Rect, ScrollArea, Shape, Ui, Vec2};
use std::f32::consts::TAU;
use std::sync::Arc;

const LIME: Color32 = hex(0xB6F23C);
const PLUM: Color32 = hex(0x35105F);

/// In the order they come up.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Card {
    Song,
    Hours,
    Plays,
    List,
    Arts,
    Dig,
    Day,
    Mon,
}

impl Card {
    /// The page it is the small version of.
    fn page(self) -> Page {
        match self {
            Card::Song => Page::Quiz,
            Card::Hours => Page::Hours,
            Card::Plays => Page::Both,
            Card::List | Card::Arts => Page::Top,
            Card::Dig => Page::Kind,
            Card::Day => Page::Day,
            Card::Mon => Page::Week,
        }
    }

    /// Its ground and its ink.
    fn colors(self) -> (Color32, Color32) {
        match self {
            Card::Song | Card::Day => (PINK, INK),
            Card::Hours | Card::Mon => (ORANGE, INK),
            Card::Plays => (PURPLE, INK),
            Card::List => (PLUM, PINK),
            Card::Arts => (PALE, INK),
            Card::Dig => (LIME, INK),
        }
    }
}

/// Which of the cards that can be missing there is something for.
#[derive(Clone, Copy)]
struct Has {
    song: bool,
    list: bool,
    arts: bool,
    day: bool,
    mon: bool,
}

/// The room the cards have, in page points. On a phone only its width and top count: the column scrolls.
fn area(v: &View) -> Rect {
    if v.phone {
        // Under the chapter marks (48) and the header.
        return Rect::from_min_max(pos2(16., v.top + 112.), pos2(v.w - 16., v.h));
    }
    // The left margin also clears the mute button, whose own margin grows with the window.
    let left = (v.w * 0.065).clamp(64., 110.).max((v.w * 0.026).max(20.) + 32.);
    let head = header_h(v);
    Rect::from_min_max(pos2(left, v.h * 0.05 + head + (v.h * 0.024).max(12.)), pos2(v.w * 0.96, v.h * 0.9))
}

fn vmin(v: &View, f: f32, lo: f32, hi: f32) -> f32 {
    (v.u * f / 100.).clamp(lo, hi)
}

fn header_h(v: &View) -> f32 {
    vmin(v, 9., 48., 84.).max(vmin(v, 7., 30., 68.) + vmin(v, 2.2, 15., 20.) * 1.35)
}

/// Neighbours across `x0..x0 + w`, each `(weight, columns it spans)`: a missing one's room goes to the rest.
fn split(x0: f32, w: f32, gap: f32, items: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let (weight, cols) = items.iter().fold((0., 0.), |s, i| (s.0 + i.0, s.1 + i.1));
    let unit = (w - (cols - 1.) * gap) / weight;
    let mut x = x0;
    items
        .iter()
        .map(|&(k, n)| {
            let width = k * unit + (n - 1.) * gap;
            let at = (x, width);
            x += width + gap;
            at
        })
        .collect()
}

fn grid(a: Rect, phone: bool, has: Has) -> Vec<(Card, Rect)> {
    let mut out = vec![];
    let mut put = |c, x: f32, y: f32, w: f32, h: f32| out.push((c, Rect::from_min_size(pos2(x, y), vec2(w, h))));
    if phone {
        let (g, x, w) = (10., a.min.x, a.width());
        let half = (w - g) / 2.;
        let mut y = a.min.y;
        if has.song {
            put(Card::Song, x, y, w, 114.);
            y += 114. + g;
        }
        put(Card::Hours, x, y, half, 132.);
        put(Card::Plays, x + half + g, y, half, 132.);
        y += 132. + g;
        if has.list {
            put(Card::List, x, y, w, 240.);
            y += 240. + g;
        }
        put(Card::Dig, x, y, w, 128.);
        y += 128. + g;
        // The artists stand beside the day and the weekday, which stack.
        let side: Vec<Card> = [(Card::Day, has.day), (Card::Mon, has.mon)].into_iter().filter_map(|c| c.1.then_some(c.0)).collect();
        let tall = if side.len() == 2 { 262. } else { 220. };
        if has.arts {
            put(Card::Arts, x, y, if side.is_empty() { w } else { half }, tall);
        }
        let each = (tall - g * (side.len().max(1) - 1) as f32) / side.len().max(1) as f32;
        for (i, &c) in side.iter().enumerate() {
            let (cx, cw) = if has.arts { (x + half + g, half) } else { (x, w) };
            put(c, cx, y + i as f32 * (each + g), cw, each);
        }
        return out;
    }
    let g = 14.;
    let unit = (a.height() - 2. * g) / 3.05;
    let (r1, r2, r3) = (unit, unit * 1.25, unit * 0.8);
    let (y, upper) = (a.min.y, r1 + g + r2);
    let mut cols = vec![(1.9, 2.)];
    if has.list {
        cols.insert(0, (1.5, 1.));
    }
    if has.song {
        cols.insert(0, (1.1, 1.));
    }
    let mut at = split(a.min.x, a.width(), g, &cols).into_iter();
    if has.song {
        let (x, w) = at.next().unwrap_or_default();
        put(Card::Song, x, y, w, upper);
    }
    if has.list {
        let (x, w) = at.next().unwrap_or_default();
        put(Card::List, x, y, w, upper);
    }
    let (x, w) = at.next().unwrap_or_default();
    let (half, h) = ((w - g) / 2., if has.arts { r1 } else { upper });
    put(Card::Hours, x, y, half, h);
    put(Card::Plays, x + half + g, y, half, h);
    if has.arts {
        put(Card::Arts, x, y + r1 + g, w, r2);
    }
    let low: Vec<(Card, (f32, f32))> = [(Card::Dig, (2.6, 2.), true), (Card::Day, (0.95, 1.), has.day), (Card::Mon, (0.95, 1.), has.mon)]
        .into_iter()
        .filter_map(|(c, k, on)| on.then_some((c, k)))
        .collect();
    let weights: Vec<(f32, f32)> = low.iter().map(|c| c.1).collect();
    for ((c, _), (x, w)) in low.iter().zip(split(a.min.x, a.width(), g, &weights)) {
        put(*c, x, y + upper + g, w, r3);
    }
    out
}

/// What the sound's button and slider take up left of them on a desktop.
pub(super) const SOUND: f32 = 164.;

/// The size of their words, and where Share and Start over are.
pub(super) fn buttons(ui: &Ui, v: &View, away: Vec2) -> (f32, [Rect; 2]) {
    let origin = v.to(Pos2::ZERO);
    let size = if v.phone { 18. } else { vmin(v, 2.4, 16., 22.) };
    let width = |ui: &Ui, label: &str| text_w(ui.painter(), label, font_w(size, Weight::Bold)) + size * 2.7;
    let (share, again) = (width(ui, "Share"), width(ui, "Start over"));
    let tall = size * 2.4;
    let both = if v.phone {
        // Beside the mute button, the two filling the rest.
        let y = v.h - 18. - tall;
        let spare = (v.w - 74. - 16. - 10. - share - again).max(0.) / 2.;
        let first = Rect::from_min_size(origin + vec2(74., y), vec2(share + spare, tall));
        [first, Rect::from_min_size(pos2(first.max.x + 10., first.min.y), vec2(again + spare, tall))]
    } else {
        // Level with the close button and left of it.
        let right = area(v).max.x.min(v.w - 66.);
        let last = Rect::from_min_size(origin + away + vec2(right - again, 34. - tall / 2.), vec2(again, tall));
        [last.translate(vec2(-share - 10., 0.)).with_max_x(last.min.x - 10.), last]
    };
    (size, both)
}

fn has(f: &super::facts::Facts) -> Has {
    Has { song: !f.top.is_empty(), list: !f.top.is_empty(), arts: !f.artists.is_empty(), day: f.day.is_some(), mon: f.week.is_some() }
}

/// How tall the page is on a phone with everything on it.
pub(super) fn length(f: &super::facts::Facts) -> f32 {
    let v = View::new(Rect::from_min_size(Pos2::ZERO, vec2(360., 640.)), true);
    grid(area(&v), true, has(f)).iter().map(|c| c.1.max.y).fold(0., f32::max) + 16.
}

pub(super) fn draw(ui: &mut Ui, s: &Show, v: &View, ink: Ink) -> Option<Go> {
    let f = &s.facts;
    let has = has(f);
    let a = area(v);
    let cards = grid(a, v.phone, has);
    let live = ink.out == 0.;
    // Everything is laid out at full size, then shrunk as one with the page on its way back into the card.
    let (origin, start) = (v.to(Pos2::ZERO), mark(ui));
    let away = vec2(0., if v.still { 0. } else { -20. * ink.out });
    let base = ui.opacity();
    let mut go = None;

    // All of it scrolls, under the buttons.
    let top = if v.phone { v.top + 48. } else { 0. };
    let view = Rect::from_min_max(origin + vec2(0., top), origin + vec2(v.w, v.h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(view));
    child.set_clip_rect(view.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let scroll = ScrollArea::vertical().id_salt("wrapped-all").auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    // A finger pans by the phone's own rules; a desktop window keeps the wheel.
    let (scroll, pend) = if crate::phone::is_phone() {
        let (scroll, pend) = crate::phone::scroll::pre(&child, "wrapped-all", scroll, true, false);
        (scroll, Some(pend))
    } else {
        (scroll, None)
    };
    // It begins at its top every time it comes.
    let came = egui::Id::unique("wrapped-all-came");
    let scroll = if live && ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(came, f64::MIN), s.since) != s.since) { scroll.vertical_scroll_offset(0.) } else { scroll };
    let (size, [share, again]) = buttons(ui, v, away);
    let end = cards.iter().map(|c| c.1.max.y).fold(0., f32::max);
    let out = scroll.show(&mut child, |ui| {
        if live && !s.card {
            let by = |k: egui::Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) as u8 as f32;
            let step = (by(egui::Key::ArrowUp) - by(egui::Key::ArrowDown)) * 90. + (by(egui::Key::PageUp) - by(egui::Key::PageDown) - by(egui::Key::Space)) * v.h * 0.85 + (by(egui::Key::Home) - by(egui::Key::End)) * 1e5;
            if step != 0. {
                ui.scroll_with_delta(vec2(0., step));
            }
        }
        let (all, _) = ui.allocate_exact_size(vec2(v.w, end - top), egui::Sense::hover());
        let at = all.min - vec2(0., top) + away;
        let head = if v.phone {
            Rect::from_min_max(at + vec2(16., v.top + 52.), at + vec2(v.w - 64., v.top + 100.))
        } else {
            Rect::from_min_max(at + vec2(a.min.x, v.h * 0.05), at + vec2(share.min.x - origin.x - 16. - if crate::phone::is_phone() { 0. } else { SOUND }, v.h * 0.05 + header_h(v)))
        };
        header(ui, s, v, ink, head);
        go = board(ui, s, v, ink, &cards, at, live);
        if !s.card {
            let base = ui.opacity();
            ui.set_opacity(base * ink.fade(1., v));
            let x = (origin.x + a.min.x, origin.x + a.max.x);
            go = more(ui, s, v, x, live).or(go.take());
            ui.set_opacity(base);
            // The phone's buttons stand over the bottom 92.
            ui.add_space(if v.phone { 92. } else { 56. });
        }
    });
    if let Some(pend) = pend {
        crate::phone::scroll::post(ui.ctx(), pend, &out);
    }
    if s.card {
        return None;
    }

    ui.set_opacity(base * ink.fade(0.6, v));
    for (key, r, label, light, what) in [("wrapped-share", share, "Share", 1., Go::Share), ("wrapped-again", again, "Start over", 0., Go::Again)] {
        shadow(ui.painter(), r, rad(r.height() / 2.), 6, 20, 150);
        if pill(ui, key, r, label, size, light) && live {
            go = Some(what);
        }
    }
    ui.set_opacity(base);
    squish(ui, start, origin, v.k);
    go
}

/// The picture, whose year it is, and what this is, inside `r`.
fn header(ui: &mut Ui, s: &Show, v: &View, ink: Ink, r: Rect) {
    let base = ui.opacity();
    ui.set_opacity(base * ink.fade(0.6, v));
    let (pic, side, gap) = if v.phone { (46., 46., 12.) } else { (vmin(v, 9., 48., 84.), vmin(v, 9., 48., 84.), 18.) };
    let (big, small) = if v.phone { (28., 15.) } else { (vmin(v, 7., 30., 68.), vmin(v, 2.2, 15., 20.)) };
    let mut x = r.min.x;
    if let Some(url) = crate::profile::picture_uri() {
        let at = Rect::from_min_size(pos2(x, r.center().y - pic / 2.), vec2(side, side));
        ui.painter().circle_filled(at.center(), side / 2., PINK);
        paint_cover(ui, &url, at, rad(side / 2.), Color32::WHITE);
        x += side + gap;
    }
    let name = crate::profile::name();
    let year = s.facts.year;
    let title = match name.trim() {
        "" => format!("Your {year}"),
        n => format!("{n}’{} {year}", if n.ends_with(['s', 'S']) { "" } else { "s" }),
    };
    let w = r.max.x - x;
    let big = fit_size(ui, &title, big, Weight::Display, w);
    let top = r.center().y - (big + small * 1.35) / 2.;
    trunc(ui.painter(), pos2(x, top + big / 2.), w, &title, font_w(big, Weight::Display), ink.fg);
    trunc(ui.painter(), pos2(x, top + big + small * 0.7), w, "Serafin Wrapped", font_w(small, Weight::Semi), ink.fg.gamma_multiply(0.85));
    ui.set_opacity(base);
}

/// The cards, with the page's 0, 0 at `origin`.
fn board(ui: &mut Ui, s: &Show, v: &View, ink: Ink, cards: &[(Card, Rect)], origin: Pos2, live: bool) -> Option<Go> {
    let mut go = None;
    let base = ui.opacity();
    let clip = ui.clip_rect();
    for &(card, r) in cards {
        let i = card as usize;
        let t = ink.t - 0.42 - i as f32 * 0.065;
        let up = if v.still { 1. } else { spring(t, 0.72, 8.) };
        let opacity = if v.still { 1. } else { up.clamp(0., 1.) };
        let r = r.translate(origin.to_vec2());
        let page = card.page();
        let hit = (live && s.pages.contains(&page)).then(|| press(ui, ("wrapped-card", i), r));
        let mut scale = 0.94 + 0.06 * up;
        if let Some(hit) = &hit {
            if !crate::phone::is_phone() {
                scale *= 1. + 0.015 * tween(ui.ctx(), hit.id.with("over"), hit.hovered() as u8 as f32, 0.25, ease_out);
            }
            scale *= 1. - 0.03 * held(ui, hit);
            if hit.clicked() {
                go = Some(Go::To(page));
            }
        }
        let shown = r.translate(vec2(0., 40. * (1. - up)));
        let (bg, fg) = card.colors();
        let radius = if v.phone { 18. } else { 22. };
        let from = mark(ui);
        ui.set_opacity(base * opacity * (1. - ink.out));
        shadow(ui.painter(), shown, rad(radius), 14, 34, 71);
        ui.painter().rect_filled(shown, rad(radius), bg);
        shine(ui, shown, radius);
        // Nothing of a card's may show outside it, whatever the names are.
        ui.set_clip_rect(shown.intersect(clip));
        content(ui, s, v, card, shown, fg, radius);
        ui.set_clip_rect(clip);
        squish(ui, from, shown.center(), scale);
    }
    ui.set_opacity(base);
    go
}

/// What the pages had no room for, under the cards, from `x.0` to `x.1`. A part with nothing behind it is left out.
fn more(ui: &mut Ui, s: &Show, v: &View, x: (f32, f32), live: bool) -> Option<Go> {
    let (f, w, p) = (&s.facts, x.1 - x.0, v.phone);
    let m = &f.more;
    let (gap, pad, radius) = if p { (10., 14., 18.) } else { (14., vmin(v, 2.4, 16., 24.), 22.) };
    let span = if p { 15. } else { vmin(v, 2.1, 15., 19.) };
    let big = if p { 33. } else { vmin(v, 6., 32., 56.) };
    let mut go = None;
    let room = |ui: &mut Ui, h: f32| {
        let (_, r) = ui.allocate_space(vec2(v.w, h + gap));
        Rect::from_min_size(pos2(x.0, r.min.y), vec2(w, h))
    };
    let title = |ui: &mut Ui, text: &str| {
        let size = if p { 26. } else { vmin(v, 4.6, 28., 42.) };
        let r = room(ui, size * 1.3 + if p { 22. } else { 30. });
        trunc(ui.painter(), pos2(r.min.x, r.max.y - size * 0.6), w, text, font_w(size, Weight::Display), PINK);
    };
    let card = |ui: &Ui, r: Rect, bg: Color32| {
        ui.painter().rect_filled(r, rad(radius), bg);
        shine(ui, r, radius);
    };
    // `n` side by side.
    let beside = |r: Rect, n: usize, i: usize| {
        let each = (r.width() - gap * (n as f32 - 1.)) / n as f32;
        Rect::from_min_size(r.min + vec2((each + gap) * i as f32, 0.), vec2(each, r.height()))
    };
    let day = |d: chrono::NaiveDate| format!("{}\u{a0}{}", d.format("%B"), d.day());
    let semi = |c: Color32| move |ui: &Ui, at: Pos2, w: f32, t: &str| {
        trunc(ui.painter(), at, w, t, font_w(span, Weight::Semi), c);
    };

    if !s.gifts.is_empty() {
        title(ui, "Playlists from your year");
        let pill_size = if p { 16. } else { span };
        let label = |g: &super::Gift| if g.kept { "In your library" } else if g.busy { "Adding…" } else { "Add to library" };
        let mut press_on = |ui: &mut Ui, i: usize, g: &super::Gift, r: Rect| {
            let base = ui.opacity();
            ui.set_opacity(base * if g.kept || g.busy { 0.75 } else { 1. });
            if pill(ui, &format!("wrapped-keep-{i}"), r, label(g), pill_size, if g.kept { 0. } else { 1. }) && live && !g.kept && !g.busy {
                go = Some(Go::Claim(i));
            }
            ui.set_opacity(base);
        };
        if p {
            for (i, g) in s.gifts.iter().enumerate() {
                let r = room(ui, 124.);
                ui.painter().rect_filled(r, rad(radius), PLUM);
                let pic = Rect::from_min_size(r.min + vec2(12., 12.), Vec2::splat(100.));
                picture(ui, g.item.thumbnail.as_deref(), pic, rad(12.));
                let (tx, tw) = (pic.max.x + 14., r.max.x - pic.max.x - 28.);
                trunc(ui.painter(), pos2(tx, r.min.y + 26.), tw, &g.item.title, font_w(18., Weight::Bold), PINK);
                semi(PINK.gamma_multiply(0.8))(ui, pos2(tx, r.min.y + 49.), tw, g.item.subtitle.as_deref().unwrap_or_default());
                press_on(ui, i, g, Rect::from_min_size(pos2(tx, r.max.y - 12. - 38.), vec2(tw.min(190.), 38.)));
            }
        } else {
            // As many to a row as fit well; one alone doesn't get the whole width.
            let n = ((w / 230.) as usize).clamp(2, 5).min(s.gifts.len().max(3));
            let side = (w - gap * (n as f32 - 1.)) / n as f32;
            for (k, row) in s.gifts.chunks(n).enumerate() {
                let line = room(ui, side + span * 3.4 + pill_size * 2.4 + pad);
                for (j, g) in row.iter().enumerate() {
                    let r = beside(line, n, j);
                    ui.painter().rect_filled(r, rad(radius), PLUM);
                    let c = radius as u8;
                    picture(ui, g.item.thumbnail.as_deref(), Rect::from_min_size(r.min, Vec2::splat(side)), CornerRadius { nw: c, ne: c, sw: 0, se: 0 });
                    let (tx, tw) = (r.min.x + pad, side - 2. * pad);
                    trunc(ui.painter(), pos2(tx, r.min.y + side + span * 1.05), tw, &g.item.title, font_w(span * 1.1, Weight::Bold), PINK);
                    semi(PINK.gamma_multiply(0.8))(ui, pos2(tx, r.min.y + side + span * 2.4), tw, g.item.subtitle.as_deref().unwrap_or_default());
                    press_on(ui, k * n + j, g, Rect::from_min_size(pos2(tx, r.max.y - pad - pill_size * 2.4), vec2(tw, pill_size * 2.4)));
                }
            }
        }
    }

    let parts: Vec<(&str, &super::facts::Song, Color32)> = ["Nights", "Mornings", "Afternoons", "Evenings"]
        .into_iter()
        .zip(&m.parts)
        .zip([PURPLE, LIME, ORANGE, PINK])
        .filter_map(|((n, s), c)| Some((n, s.as_ref()?, c)))
        .collect();
    if parts.len() > 1 {
        title(ui, "Top song by time of day");
        let n = if p { 2 } else { parts.len() };
        for row in parts.chunks(n) {
            // The words go beside the cover where there is room for both.
            let inner = (w - gap * (row.len() as f32 - 1.)) / row.len() as f32 - 2. * pad;
            let side = (w - gap * (n as f32 - 1.)) / n as f32 - 2. * pad;
            let side = if p { side } else { side.min(v.h * 0.26) };
            let flat = inner > side * 1.5;
            let line = room(ui, side + 2. * pad + if flat { 0. } else { span * 4.2 });
            for (j, (name, song, color)) in row.iter().enumerate() {
                // One left over takes the whole row.
                let r = beside(line, row.len(), j);
                card(ui, r, *color);
                let inner = r.shrink(pad);
                let ink = semi(INK);
                let plays = format!("{} play{}", num(song.plays), if song.plays == 1 { "" } else { "s" });
                if flat {
                    art(ui, &song.track, Rect::from_min_size(inner.min, Vec2::splat(side)), rad(12.));
                    let (tx, tw) = (inner.min.x + side + pad, inner.width() - side - pad);
                    ink(ui, pos2(tx, inner.min.y + span * 0.6), tw, name);
                    let g = lines(ui, &song.track.title, span * 1.3, INK, tw, 2);
                    ui.painter().galley(pos2(tx, inner.max.y - span * 1.4 - g.size().y), g, INK);
                    ink(ui, pos2(tx, inner.max.y - span * 0.6), tw, &plays);
                    continue;
                }
                ink(ui, pos2(inner.min.x, inner.min.y + span * 0.5), inner.width(), name);
                art(ui, &song.track, Rect::from_min_size(inner.min + vec2(0., span * 1.5), Vec2::splat(side)), rad(12.));
                let y = inner.min.y + span * 1.5 + side;
                trunc(ui.painter(), pos2(inner.min.x, y + span * 0.95), inner.width(), &song.track.title, font_w(span * 1.1, Weight::Bold), INK);
                ink(ui, pos2(inner.min.x, y + span * 2.25), inner.width(), &plays);
            }
        }
    }

    {
        title(ui, "Day by day");
        // From the month music began in, weeks running across: in two halves on a phone, and only as large as is pretty.
        let first = m.days.iter().position(|&n| n > 0).and_then(|i| chrono::NaiveDate::from_yo_opt(f.year, i as u32 + 1)).and_then(|d| d.with_day(1)).unwrap_or_default();
        let (skip, lead) = (first.ordinal0() as usize, first.weekday().num_days_from_monday() as usize);
        let weeks = (lead + m.days.len() - skip).div_ceil(7);
        let rows = if p && weeks > 30 { 2 } else { 1 };
        let each = weeks.div_ceil(rows);
        let side = w - 2. * pad;
        // A wide window the calendar would leave mostly empty gets a bar for every day instead.
        let short = !p && weeks as f32 * 34. < side * 0.9;
        let cell = (side / each as f32).min(if p { 28. } else { 34. });
        let months = span * 1.3;
        let mut say = format!("You listened on {} day{}", num(m.active), if m.active == 1 { "" } else { "s" });
        if m.streak.0 > 1 {
            say += &if m.streak.0 == m.active { format!(", all in a row from {} on", day(m.streak.1)) } else { format!(", {} of them in a row from {} on", num(m.streak.0), day(m.streak.1)) };
        }
        let most = m.days.iter().copied().max().unwrap_or(0).max(1);
        // Purple through orange to lime, as hot as the day was.
        let heat = |n: usize| {
            let k = (n as f32 / most as f32).sqrt();
            if n == 0 { PINK.gamma_multiply(0.1) } else if k < 0.5 { PURPLE.lerp_to_gamma(ORANGE, k * 2.) } else { ORANGE.lerp_to_gamma(LIME, k * 2. - 1.) }
        };
        if short {
            let from = m.days.iter().position(|&n| n > 0).unwrap_or(0);
            let days = &m.days[from..];
            let (tall, step) = (vmin(v, 24., 130., 240.), side / days.len() as f32);
            let r = room(ui, 2. * pad + span * 5.4 + tall);
            card(ui, r, PLUM);
            ui.painter().galley(r.min + Vec2::splat(pad), lines(ui, &(say + "."), span * 1.1, PINK, side, 1), PINK);
            let base = r.max.y - pad - span * 1.7;
            let wide = (step * 0.78).min(44.);
            let start = chrono::NaiveDate::from_yo_opt(f.year, from as u32 + 1).unwrap_or_default();
            // Dates as often as there is room for them.
            let every = (span * 2.2 / step).ceil().max(1.) as usize;
            let small = font_w(span * 0.85, Weight::Semi);
            for (i, (&n, date)) in days.iter().zip(start.iter_days()).enumerate() {
                let x = r.min.x + pad + (i as f32 + 0.5) * step;
                let high = (tall * n as f32 / most as f32).max(wide.min(6.));
                ui.painter().rect_filled(Rect::from_min_max(pos2(x - wide / 2., base - high), pos2(x + wide / 2., base)), rad((wide * 0.3).min(high / 2.)), heat(n));
                if n == most {
                    ui.painter().text(pos2(x, base - high - span * 0.7), egui::Align2::CENTER_CENTER, num(n), font_w(span, Weight::Bold), LIME);
                }
                if i == 0 || date.day() == 1 || (i % every == 0 && date.day() > 2 && date.day() < 31) {
                    let name = if i == 0 || date.day() == 1 { date.format("%b %-d").to_string() } else { date.day().to_string() };
                    let (at, side) = if i == 0 { (x - wide / 2., egui::Align2::LEFT_CENTER) } else { (x, egui::Align2::CENTER_CENTER) };
                    ui.painter().text(pos2(at, base + span * 1.1), side, name, small.clone(), PINK.gamma_multiply(0.7));
                }
            }
        } else {
            // What it says stands beside a short one and under a long one.
            let grid = vec2(cell * each as f32, (cell * 7. + months) * rows as f32);
            let aside = side - grid.x > 150.;
            let g = lines(ui, &(say + "."), if aside { span * 1.3 } else { span }, PINK, if aside { side - grid.x - 2. * pad } else { side }, if aside { 5 } else { 2 });
            let r = room(ui, 2. * pad + grid.y + if aside { 0. } else { g.size().y + pad });
            card(ui, r, PLUM);
            ui.painter().galley(if aside { pos2(r.min.x + 3. * pad + grid.x, r.max.y - pad - g.size().y) } else { pos2(r.min.x + pad, r.max.y - pad - g.size().y) }, g, PINK);
            for (i, date) in first.iter_days().take(m.days.len() - skip).enumerate() {
                let (n, week, d) = (m.days[skip + i], (lead + i) / 7, (lead + i) % 7);
                let y = r.min.y + pad + (week / each) as f32 * (cell * 7. + months);
                let at = Rect::from_min_size(pos2(r.min.x + pad + (week % each) as f32 * cell, y + months + d as f32 * cell), Vec2::splat(cell)).shrink(cell * 0.09);
                ui.painter().rect_filled(at, rad(cell * 0.28), heat(n));
                let size = if p { 12. } else { span * 0.85 };
                if date.day() == 1 && (week % each) as f32 * cell + size * 2. < side {
                    ui.painter().text(pos2(at.min.x, y + months * 0.4), egui::Align2::LEFT_CENTER, date.format("%b"), font_w(size, Weight::Semi), PINK.gamma_multiply(0.7));
                }
            }
        }
    }

    if m.albums.len() > 1 && !p {
        // Side by side, best first.
        title(ui, "Top albums");
        let n = m.albums.len() as f32;
        let pic = ((w - 2. * pad - gap * (n - 1.)) / n).min(330.);
        let step = (w - 2. * pad - pic) / (n - 1.);
        let r = room(ui, 2. * pad + pic + span * 4.9);
        card(ui, r, PALE);
        for (i, (track, name, plays)) in m.albums.iter().enumerate() {
            let at = r.min + vec2(pad + step * i as f32, pad);
            art(ui, track, Rect::from_min_size(at, Vec2::splat(pic)), rad(12.));
            let y = at.y + pic + span * 1.3;
            trunc(ui.painter(), pos2(at.x, y), pic, name, font_w(span * 1.1, Weight::Bold), INK);
            semi(INK.gamma_multiply(0.8))(ui, pos2(at.x, y + span * 1.4), pic, &track.artists.join(", "));
            semi(INK)(ui, pos2(at.x, y + span * 2.8), pic, &format!("{} plays", num(*plays)));
        }
    } else if m.albums.len() > 1 {
        title(ui, "Top albums");
        let pic = 52.;
        let r = room(ui, 2. * pad + m.albums.len() as f32 * (pic + gap) - gap);
        card(ui, r, PALE);
        let most = m.albums[0].2.max(1) as f32;
        let counts = text_w(ui.painter(), &num(m.albums[0].2), font_w(big * 0.6, Weight::Display));
        for (i, (track, name, plays)) in m.albums.iter().enumerate() {
            let y = r.min.y + pad + i as f32 * (pic + gap);
            art(ui, track, Rect::from_min_size(pos2(r.min.x + pad, y), Vec2::splat(pic)), rad(10.));
            let tx = r.min.x + pad + pic + 14.;
            let tw = r.max.x - pad - counts - 16. - tx;
            trunc(ui.painter(), pos2(tx, y + pic * 0.25), tw, name, font_w(span * 1.1, Weight::Bold), INK);
            semi(INK.gamma_multiply(0.8))(ui, pos2(tx, y + pic * 0.25 + span * 1.3), tw, &track.artists.join(", "));
            ui.painter().rect_filled(Rect::from_min_size(pos2(tx, y + pic - 7.), vec2((tw * *plays as f32 / most).max(7.), 7.)), rad(3.5), if i == 0 { ORANGE } else { PURPLE });
            ui.painter().text(pos2(r.max.x - pad, y + pic / 2.), egui::Align2::RIGHT_CENTER, num(*plays), font_w(big * 0.6, Weight::Display), INK);
        }
    }

    title(ui, "A few more numbers");
    let mut tiles = vec![
        (num(m.songs), if m.songs == 1 { "song".into() } else { "different songs".into() }, ORANGE),
        (num(m.artists), if m.artists == 1 { "artist".into() } else { "different artists".into() }, PINK),
    ];
    if let Some((song, d)) = &m.spree {
        tiles.push((format!("{}×", song.plays), format!("{} on {}", song.track.title, day(*d)), LIME));
    }
    if m.sitting.0 >= 60 {
        tiles.push((format!("{}h {}m", m.sitting.0 / 60, m.sitting.0 % 60), format!("longest session, {}", day(m.sitting.1)), PURPLE));
    }
    let n = if p { 2 } else { tiles.len() };
    for row in tiles.chunks(n) {
        let line = room(ui, big + span * 2.5 + 2. * pad + if p { 6. } else { 24. });
        for (j, (number, under, color)) in row.iter().enumerate() {
            let r = beside(line, row.len(), j);
            card(ui, r, *color);
            figure(ui, r, pad, number, big, under, span, INK);
        }
    }
    go
}

fn picture(ui: &Ui, url: Option<&str>, r: Rect, corners: CornerRadius) {
    ui.painter().rect_filled(r, corners, INK.gamma_multiply(0.35));
    if let Some(url) = url {
        paint_cover(ui, url, r, corners, Color32::WHITE);
    }
}

/// The soft light towards a card's top right.
fn shine(ui: &Ui, r: Rect, radius: f32) {
    const RINGS: u32 = 4;
    let at = pos2(r.min.x + r.width() * 0.8, r.min.y);
    // An ellipse out to the farthest corner, gone at 72% of it.
    let reach = vec2(r.width() * 0.8, r.height()) * std::f32::consts::SQRT_2 * 0.72;
    let mut edge = vec![];
    for (k, c) in [r.right_top() + vec2(-radius, radius), r.right_bottom() - Vec2::splat(radius), r.left_bottom() + vec2(radius, -radius), r.left_top() + Vec2::splat(radius)]
        .into_iter()
        .enumerate()
    {
        edge.extend((0..=6).map(|j| c + Vec2::angled(TAU * (k as f32 - 1. + j as f32 / 6.) / 4.) * radius));
    }
    let mut mesh = Mesh::default();
    let n = edge.len() as u32;
    for ring in 0..=RINGS {
        for &p in &edge {
            let q = at.lerp(p, ring as f32 / RINGS as f32);
            let d = ((q - at) / reach).length().min(1.);
            mesh.colored_vertex(q, Color32::from_white_alpha((66. * (1. - d)) as u8));
        }
    }
    for ring in 0..RINGS {
        for i in 0..n {
            let (a, b) = (ring * n + i, ring * n + (i + 1) % n);
            mesh.add_triangle(a, b, a + n);
            mesh.add_triangle(b, b + n, a + n);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
}

/// `size`, or less so that `text` fits `w`; never under 14.
fn fit_size(ui: &Ui, text: &str, size: f32, weight: Weight, w: f32) -> f32 {
    let wide = text_w(ui.painter(), text, font_w(size, weight));
    if wide <= w { size } else { (size * w / wide).max(14.) }
}

fn lines(ui: &Ui, text: &str, size: f32, color: Color32, w: f32, rows: usize) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat { font_id: font_w(size, Weight::Semi), color, line_height: Some(size * 1.25), ..Default::default() },
    );
    job.wrap = egui::text::TextWrapping { max_width: w, max_rows: rows.max(1), ..Default::default() };
    ui.painter().layout_job(job)
}

/// 12345 as "12,345".
fn num(n: usize) -> String {
    let s = n.to_string();
    s.char_indices().flat_map(|(i, c)| (i > 0 && (s.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect()
}

/// A bar with round ends from `a` to `b`, the ends reaching half its width further.
fn bar(ui: &Ui, a: Pos2, b: Pos2, w: f32, color: Color32) {
    let d = b - a;
    let r = Rect::from_center_size(a + d / 2., vec2(d.length() + w, w));
    ui.painter().add(egui::epaint::RectShape::filled(r, rad(w / 2.), color).with_angle(d.angle()));
}

/// Bars around `c` from `r0` out to each length, the first half a step past the top; none where the length is 0.
fn ring(ui: &Ui, c: Pos2, scale: f32, r0: f32, w: f32, lengths: &[f32], color: impl Fn(usize) -> Color32) {
    for (i, &l) in lengths.iter().enumerate() {
        if l > 0. {
            let d = Vec2::angled((i as f32 + 0.5) / lengths.len() as f32 * TAU - TAU / 4.) * scale;
            bar(ui, c + d * r0, c + d * l, w * scale, color(i));
        }
    }
}

/// Where a drawing of `size` units sits in `room`, against its top right corner (or left), and how large a unit is.
fn place(room: Rect, size: Vec2, left: bool) -> Option<(Pos2, f32)> {
    let k = (room.width() / size.x).min(room.height() / size.y);
    (k * size.y >= 16.).then(|| (pos2(if left { room.min.x } else { room.max.x - size.x * k }, room.min.y), k))
}

/// The number at the foot of a card with its line under it. Returns where the line starts and how wide the number is.
fn figure(ui: &Ui, r: Rect, pad: f32, big: &str, size: f32, under: &str, span: f32, fg: Color32) -> (f32, f32) {
    let w = r.width() - 2. * pad;
    let g = lines(ui, under, span, fg, w, 2);
    let top = r.max.y - pad - g.size().y;
    ui.painter().galley(pos2(r.min.x + pad, top), g, fg);
    let size = fit_size(ui, big, size, Weight::Display, w);
    let used = trunc(ui.painter(), pos2(r.min.x + pad, top - size * 0.55), w, big, font_w(size, Weight::Display), fg);
    (top, used.width())
}

fn art(ui: &Ui, t: &Track, r: Rect, corners: CornerRadius) {
    picture(ui, t.thumbnail.as_deref(), r, corners);
}

fn content(ui: &Ui, s: &Show, v: &View, card: Card, r: Rect, fg: Color32, radius: f32) {
    let f = &s.facts;
    let pad = if v.phone { 13. } else { vmin(v, 2.2, 12., 22.) };
    let span = if v.phone { 15. } else { vmin(v, 2.1, 15., 19.) };
    let big = if v.phone { 33. } else { vmin(v, 6.6, 30., 64.) };
    let inner = r.shrink(pad);
    // Where a figure card draws: beside its number or over it, whichever leaves the drawing larger.
    let room = |top: f32, used: f32, share: f32, units: Vec2| {
        let tall = inner.min.y + r.height() * share;
        let beside = Rect::from_min_max(pos2(inner.min.x + used + 8., inner.min.y), pos2(inner.max.x, (top - 4.).min(tall)));
        let over = Rect::from_min_max(inner.min, pos2(inner.max.x, (top - big * 1.1 - 4.).min(tall)));
        [beside, over].into_iter().filter_map(|b| place(b, units, false)).max_by(|a, b| a.1.total_cmp(&b.1))
    };
    match card {
        Card::Song => {
            let Some(song) = f.top.first() else { return };
            let under = format!("{}, {} plays", song.track.artists.join(", "), num(song.plays));
            let title = &song.track.title;
            if v.phone {
                let side = 88.;
                art(ui, &song.track, Rect::from_min_size(pos2(inner.min.x, r.center().y - side / 2.), Vec2::splat(side)), rad(12.));
                let (x, w, y) = (inner.min.x + side + 14., inner.width() - side - 14., r.center().y);
                trunc(ui.painter(), pos2(x, y - 24.), w, "Most played song", font_w(span, Weight::Semi), fg);
                let size = fit_size(ui, title, 25., Weight::Display, w).max(19.);
                trunc(ui.painter(), pos2(x, y), w, title, font_w(size, Weight::Display), fg);
                trunc(ui.painter(), pos2(x, y + 24.), w, &under, font_w(span, Weight::Semi), fg);
            } else {
                let size = vmin(v, 4., 22., 38.);
                let (w, line) = (inner.width(), span * 1.25);
                let foot = r.max.y - pad;
                let mid = foot - line - size * 0.7;
                let head = mid - size * 0.7 - line;
                let cover = Rect::from_min_max(r.min, pos2(r.max.x, head - 14.));
                let c = radius as u8;
                art(ui, &song.track, cover, CornerRadius { nw: c, ne: c, sw: 0, se: 0 });
                trunc(ui.painter(), pos2(inner.min.x, head + line / 2.), w, "Most played song", font_w(span, Weight::Semi), fg);
                let size = fit_size(ui, title, size, Weight::Display, w).max(size * 0.7);
                trunc(ui.painter(), pos2(inner.min.x, mid), w, title, font_w(size, Weight::Display), fg);
                trunc(ui.painter(), pos2(inner.min.x, foot - line / 2.), w, &under, font_w(span, Weight::Semi), fg);
            }
        }
        Card::Hours => {
            let h = f.hours_all.round() as usize;
            let days = h / 24;
            // "Or 4 days" only when it is about that, not when most of another day is cut off.
            let honest = days >= 1 && h % 24 <= 3;
            let under = match (h, honest) {
                (1, _) => "hour".into(),
                (_, true) => format!("hours, or {days} day{}", if days == 1 { "" } else { "s" }),
                _ => "hours".into(),
            };
            let (top, _) = figure(ui, r, pad, &num(h), big, &under, span, fg);
            if honest && days <= 14 {
                let size = vec2(23. * days.max(4) as f32, 22.);
                let w = inner.width() * if v.phone { 0.9 } else { 0.85 };
                if let Some((at, k)) = place(Rect::from_min_max(inner.min, pos2(inner.min.x + w, top - big * 1.1)), size, true) {
                    for i in 0..days {
                        ui.painter().circle_filled(at + vec2(11. + 23. * i as f32, 11.) * k, 10.5 * k, fg);
                    }
                }
            }
        }
        Card::Plays => {
            let under = f.both.as_ref().map_or_else(|| "plays".into(), |b| format!("plays, {} on {}", num(b.b.1), b.b.0));
            let (top, used) = figure(ui, r, pad, &num(f.total), big, &under, span, fg);
            // Teeth round a disc, as the balloons' gears.
            let gear = |c: Pos2, k: f32, size: f32, teeth: usize, color: Color32| {
                ui.painter().circle_filled(c, size * 0.84 * k, color);
                ring(ui, c, k, size * 0.6, size * 0.15, &vec![size * 0.93; teeth], |_| color);
            };
            let small = f.both.as_ref().map(|b| 34. * (b.b.1 as f32 / b.a.1.max(1) as f32).sqrt());
            let size = small.map_or(vec2(72., 72.), |q| vec2((86. + q).max(104.), (53. + q).max(72.)));
            if let Some((at, k)) = room(top, used, 0.6, size) {
                match small {
                    Some(q) => {
                        gear(at + vec2(39., 36.) * k, k, 34., 18, PINK);
                        gear(at + vec2(86., 53.) * k, k, q, 12, INK);
                    }
                    None => gear(at + vec2(36., 36.) * k, k, 34., 18, PINK),
                }
            }
        }
        Card::List | Card::Arts => {
            let list = card == Card::List;
            let (size, small) = if v.phone { (16., 15.) } else { (vmin(v, 2.4, 16., 21.), span) };
            let title = if list { "Top songs" } else { "Top artists" };
            trunc(ui.painter(), pos2(inner.min.x, inner.min.y + span * 0.62), inner.width(), title, font_w(span, Weight::Semi), fg);
            let pic = if v.phone { 28. } else { vmin(v, 5.6, 28., 50.) };
            // A phone's artists are half a card wide: the bar goes under the name.
            let stacked = !list && v.phone;
            let row = if list { pic.max(size * 1.2 + 10.) } else if stacked { size * 1.25 + 8. } else { size * 1.2 };
            let rows: Vec<(Option<&Track>, &str, usize)> = if list {
                f.top.iter().map(|s| (Some(&s.track), s.track.title.as_str(), s.plays)).collect()
            } else {
                f.artists.iter().map(|a| (None, a.0.as_str(), a.1)).collect()
            };
            let from = inner.min.y + span * 1.25;
            let fits = ((inner.max.y - from) / (row + 2.)).max(0.) as usize;
            let n = rows.len().min(fits);
            let gap = (inner.max.y - from - n as f32 * row) / n.max(1) as f32;
            let most = rows.first().map_or(1, |r| r.2).max(1) as f32;
            let num_w = rows.first().map_or(0., |r| text_w(ui.painter(), &num(r.2), font_w(small, Weight::Semi)));
            for (i, &(track, name, plays)) in rows.iter().take(n).enumerate() {
                let y = from + gap + i as f32 * (row + gap);
                let share = plays as f32 / most;
                let count = |cy: f32| {
                    let g = lines(ui, &num(plays), small, fg.gamma_multiply(0.8), f32::INFINITY, 1);
                    ui.painter().galley(pos2(inner.max.x - g.size().x, cy - g.size().y / 2.), g, fg);
                };
                let color = match (list, i) {
                    (true, 0) => LIME,
                    (false, 0) => ORANGE,
                    (true, _) => ORANGE,
                    (false, _) => PURPLE,
                };
                let filled = |x: f32, y: f32, w: f32, h: f32| {
                    ui.painter().rect_filled(Rect::from_min_size(pos2(x, y), vec2((w * share).max(h), h)), rad(h / 2.), color);
                };
                let font = font_w(size, Weight::Bold);
                if list {
                    if let Some(t) = track {
                        art(ui, t, Rect::from_min_size(pos2(inner.min.x, y + (row - pic) / 2.), Vec2::splat(pic)), rad(8.));
                    }
                    let x = inner.min.x + pic + 10.;
                    let w = inner.max.x - num_w - 10. - x;
                    let cy = y + row / 2.;
                    trunc(ui.painter(), pos2(x, cy - 5.), w, name, font, fg);
                    filled(x, cy - 5. + size * 0.6 + 2., w, 6.);
                    count(cy);
                } else if stacked {
                    let cy = y + size * 0.62;
                    trunc(ui.painter(), pos2(inner.min.x, cy), inner.width() - num_w - 8., name, font, fg);
                    count(cy);
                    filled(inner.min.x, y + size * 1.25, inner.width(), 8.);
                } else {
                    let cy = y + row / 2.;
                    let w = inner.width() * 0.38;
                    trunc(ui.painter(), pos2(inner.min.x, cy), w, name, font, fg);
                    let x = inner.min.x + w + 10.;
                    filled(x, cy - 6., inner.max.x - num_w - 10. - x, 12.);
                    count(cy);
                }
            }
        }
        Card::Dig => {
            let side = (r.height() * 0.88).min(r.width() * 0.4);
            let c = pos2(r.max.x - r.width() * 0.03 - side / 2., r.center().y);
            let w = c.x - side / 2. - 8. - inner.min.x;
            let size = fit_size(ui, &f.kind.name, big, Weight::Display, w);
            let rows = ((inner.height() - size) / (span * 1.25)) as usize;
            let g = lines(ui, &f.kind.body, span, fg, w, rows);
            let top = r.max.y - pad - g.size().y;
            ui.painter().galley(pos2(inner.min.x, top), g, fg);
            trunc(ui.painter(), pos2(inner.min.x, top - size * 0.55), w, &f.kind.name, font_w(size, Weight::Display), fg);
            let most = f.hours.iter().copied().max().unwrap_or(0).max(1) as f32;
            let lengths: Vec<f32> = f.hours.iter().map(|&n| if n == 0 { 0. } else { 24. + 23. * n as f32 / most }).collect();
            ring(ui, c, side / 100., 19., 4.4, &lengths, |i| if i < 6 { INK } else { hex(0x7FB81C) });
        }
        Card::Day => {
            let Some(day) = &f.day else { return };
            let under = format!("plays on {}\u{a0}{}", day.date.format("%B"), day.date.day());
            let (top, used) = figure(ui, r, pad, &num(day.plays), big, &under, span, fg);
            if let Some((at, k)) = room(top, used, 0.75, vec2(100., 100.)) {
                let most = day.rays.iter().copied().max().unwrap_or(0).max(1) as f32;
                let lengths: Vec<f32> = day.rays.iter().map(|&n| 20. + 28. * n as f32 / most).collect();
                ring(ui, at + vec2(50., 50.) * k, k, 16., 3.2, &lengths, |i| if i == day.at { INK } else { ORANGE });
            }
        }
        Card::Mon => {
            const NAMES: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
            let Some(week) = &f.week else { return };
            let best = (1..7).fold(0, |b, i| if week.avg[i] > week.avg[b] { i } else { b });
            let size = if v.phone { 27. } else { vmin(v, 4.6, 26., 44.) };
            let (top, _) = figure(ui, r, pad, NAMES[best], size, "your busiest day", span, fg);
            // The name is wide: the bars stand over it rather than beside.
            let over = Rect::from_min_max(inner.min, pos2(inner.max.x, top - size * 1.1 - 4.));
            if let Some((at, k)) = place(over, vec2(104., 60.), false) {
                let most = week.avg[best].max(f32::EPSILON);
                for (i, n) in week.avg.iter().enumerate() {
                    let x = 8. + 14.6 * i as f32;
                    bar(ui, at + vec2(x, 55.) * k, at + vec2(x, 55. - 48. * n / most) * k, 9. * k, if i == best { PINK } else { hex(0xA3260B) });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_never_meet() {
        let full = Has { song: true, list: true, arts: true, day: true, mon: true };
        let some = [full, Has { day: false, ..full }, Has { mon: false, ..full }, Has { day: false, mon: false, ..full }, Has { arts: false, ..full }];
        for (w, h) in [(1000., 640.), (1280., 720.), (1920., 1080.), (3440., 1440.), (360., 640.), (412., 915.)] {
            let v = View::test(w, h);
            for has in some {
                let cards = grid(area(&v), v.phone, has);
                assert_eq!(cards.len(), 3 + [has.song, has.list, has.arts, has.day, has.mon].iter().filter(|&&on| on).count());
                for (i, &(c, r)) in cards.iter().enumerate() {
                    assert!(r.width() >= 120. && r.height() >= 80., "{w}x{h} {c:?} {r:?}");
                    assert!(r.min.x >= 0. && r.max.x <= w + 0.5 && (v.phone || r.max.y <= h + 0.5), "{w}x{h} {c:?} {r:?}");
                    for &(other, o) in &cards[i + 1..] {
                        assert!(!r.shrink(0.5).intersects(o), "{w}x{h}: {c:?} over {other:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn thousands() {
        assert_eq!([num(7), num(2047), num(1234567)], ["7", "2,047", "1,234,567"]);
    }
}
