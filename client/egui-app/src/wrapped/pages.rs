//! What each page shows: how it is lit, the shapes and balloons it asks for, and its words.

use super::air::{Ask, Foil};
use super::facts::{Facts, Song};
use super::gl::Kind;
use super::shapes::{comb, fan, gone, sun, wedge, Form};
use super::sound::Mix;
use super::{Ground, Ink, Look, Scene, Show, View, INK, ORANGE, PALE, PINK, PURPLE};
use crate::data::Track;
use crate::gfx::*;
use eframe::egui::{self, emath::Rot2, epaint::WHITE_UV, pos2, text::LayoutJob, vec2, Align, Color32, Pos2, Rect, Sense, Ui, Vec2};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Page {
    Hello,
    Day,
    Hours,
    Both,
    Quiz,
    Began,
    Fates,
    Back,
    Gap,
    Late,
    Week,
    Top,
    Kind,
    All,
}

/// What a page asks for when something on it is pressed.
pub(crate) enum Go {
    To(Page),
    Again,
    Guess(usize),
    Share,
    /// Keep one of the playlists.
    Claim(usize),
}

/// The pages there is something to say on, in order.
pub(super) fn of(f: &Facts) -> Vec<Page> {
    use Page::*;
    [
        (Hello, true),
        (Day, f.day.is_some()),
        (Hours, true),
        (Both, f.both.is_some()),
        (Quiz, f.quiz.is_some()),
        (Began, f.began.is_some()),
        (Fates, f.fates.is_some()),
        (Back, f.back.is_some()),
        (Gap, f.gap.is_some()),
        (Late, f.late.is_some()),
        (Week, f.week.is_some()),
        (Top, f.top.len() == 5),
        (Kind, true),
        (All, true),
    ]
    .into_iter()
    .filter_map(|(p, on)| on.then_some(p))
    .collect()
}

pub(super) fn digits(n: i32) -> Vec<Kind> {
    n.to_string().bytes().map(|b| Kind::Digit(b - b'0')).collect()
}

pub(super) fn year(y: i32) -> Vec<Kind> {
    digits(y)
}

/// The stage before anything is on it.
pub(super) fn dim() -> Look {
    Look { ground: Ground::Ink, fg: PINK, light: pos2(0.5, 0.64), beams: [true, true] }
}

pub(super) fn look(s: &Show, page: Page) -> Look {
    let v = View::new(Rect::from_min_size(Pos2::ZERO, s.size), false);
    let c = v.stand().0;
    let plain = pos2(c.x / v.w, c.y / v.h);
    let at = |desktop: [f32; 2], phone: [f32; 2]| if v.phone { phone.into() } else { desktop.into() };
    let (two, left, right) = ([true, true], [true, false], [false, true]);
    let (ground, fg, light, beams) = match page {
        Page::Hello => (Ground::Purple, PINK, at([0.5, 0.62], [0.5, 0.6]), two),
        Page::Day => (Ground::Pink, INK, plain, right),
        Page::Hours => (Ground::Ink, PINK, plain, two),
        Page::Both => (Ground::Orange, PALE, at([0.42, 0.58], [0.5, 0.48]), right),
        Page::Quiz => (Ground::Pink, INK, at([0.5, 0.6], [0.5, 0.55]), right),
        Page::Began => (Ground::Purple, PINK, plain, right),
        Page::Fates => (Ground::Orange, PALE, at([0.5, 0.86], [0.5, 0.84]), right),
        Page::Back => (Ground::Purple, PINK, at([0.78, 0.62], [0.66, 0.7]), left),
        Page::Gap => (Ground::Navy, PALE, at([0.5, 0.56], [0.5, 0.58]), right),
        Page::Late => (Ground::Ink, PINK, plain, right),
        Page::Week => (Ground::Purple, PINK, at([0.62, 0.75], [0.4, 0.75]), left),
        Page::Top => (Ground::Orange, PALE, at([0.3, 0.5], [0.45, 0.45]), right),
        Page::Kind => (Ground::Purple, PINK, at([0.5, 0.6], [0.5, 0.56]), two),
        Page::All => (Ground::Ink, PINK, at([0.5, 0.3], [0.5, 0.25]), two),
    };
    Look { ground, fg, light, beams }
}

/// What the page plays: its share of the theme, and the song it is about.
pub(super) fn music<'a>(s: &'a Show, page: Page) -> (Mix, Option<&'a Track>) {
    let f = &s.facts;
    let mix = |keys, beat, low| Mix { keys, beat, low, air: false };
    let m = match page {
        Page::Quiz => mix(0.72, 0.3, 5000.),
        Page::Gap => Mix::OFF,
        Page::Late => mix(0.6, 0., 1200.),
        Page::All => Mix { air: true, ..mix(0.5, 0., 20000.) },
        // The balloon that says who you are opens the sound up as it fills.
        Page::Kind => mix(0.72, if s.puffs > 2 { 0.72 } else { 0. }, [1200., 2500., 6000., 20000.][s.puffs.min(3)]),
        _ => Mix::FULL,
    };
    let song = match page {
        Page::Day => f.day.as_ref().map(|d| &d.song),
        Page::Quiz if s.won.is_some() => f.top.first(),
        Page::Began => f.began.as_ref().map(|b| &b.song),
        Page::Fates => f.fates.as_ref().map(|x| &x.burned.song),
        Page::Back => f.back.as_ref().map(|b| &b.song),
        Page::Top => f.top.get(1),
        _ => None,
    };
    (m, song.map(|s| &s.track))
}

/// The year over the first page, in the order the notes bring it.
pub(super) fn hello_digits(s: &Show, v: &View) -> Vec<Ask> {
    let q = if v.phone { v.w * 0.43 } else { (v.w * 0.27).min(v.h * 0.5) };
    let (gap, y) = (q * 0.72, v.h * if v.phone { 0.19 } else { 0.3 });
    let foils = [Foil::Lime, Foil::Red, Foil::Blue, Foil::Gold];
    year(s.facts.year)
        .into_iter()
        .zip(foils)
        .enumerate()
        .map(|(i, (k, c))| {
            let n = i as f32;
            let at = if v.phone {
                pos2(v.w / 2. + ((i % 2) as f32 - 0.5) * gap * 1.1, y + if i > 1 { q * 0.84 } else { 0. })
            } else {
                pos2(v.w / 2. + (n - 1.5) * gap, y + if i % 2 == 1 { q * 0.05 } else { -q * 0.03 })
            };
            Ask::new(k, c, at, q).lean([-0.09, 0.06, -0.04, 0.1][i]).wait(0.1 + n * 0.07)
        })
        .collect()
}

/// Where the right cover of the guess goes, and how much larger it gets.
pub(super) fn winner(v: &View) -> (Pos2, f32) {
    (pos2(v.w / 2., v.h * 0.36), if v.phone { 1.35 } else { 1. })
}

/// The digits of the hours: the size and spacing of their balloons, as large as their side of the page takes.
fn digit_row(v: &View, n: usize) -> (f32, f32) {
    let (c, _) = v.stand();
    let room = if v.phone { v.w - 16. } else { 2. * (c.x - words(v).max.x).min(v.w - c.x) };
    let q = if v.phone { (v.w * 0.74).min(v.h * 0.46) } else { (v.w * 0.35).min(v.h * 0.72) };
    // 0.62 of a balloon from one to the next, and a digit is 0.72 of one wide.
    let q = q.min(room / ((n as f32 - 1.) * 0.62 + 0.72));
    (q, q * 0.62)
}

/// The side of a hanging cover on the quiz.
fn hang_size(v: &View) -> f32 {
    if v.phone { (v.w * 0.29).min(v.h * 0.135) } else { (v.h * 0.25).min(v.w * 0.16) }
}

/// The quiz cover that is the right one.
fn answer(q: &[Song]) -> usize {
    (0..q.len()).max_by_key(|&i| q[i].plays).unwrap_or(0)
}

/// How far the top five's bars reach.
fn row_lengths(v: &View, top: &[Song]) -> Vec<f32> {
    let most = top.first().map_or(1, |s| s.plays).max(1) as f32;
    top.iter().map(|s| v.w * if v.phone { 0.95 } else { 0.88 } * s.plays as f32 / most).collect()
}

/// The top five's rows: where the first starts, how far apart, and half a bar's width.
fn rows(v: &View) -> (Pos2, f32, f32) {
    let q = v.h * if v.phone { 0.118 } else { 0.137 };
    (pos2(if v.phone { 22. } else { (v.w * 0.065).max(64.) }, v.h * if v.phone { 0.19 } else { 0.235 }), q, q * 0.43)
}

/// The two discs of the songs heard on both: the larger one's middle and radius, the smaller's, and the angle between.
fn discs(v: &View) -> (Pos2, f32, Pos2, f32, f32) {
    let big = if v.phone { (v.w * 0.41).min(v.h * 0.2) } else { v.h * 0.35 };
    let small = big * 0.6;
    let c = if v.phone { pos2(v.w * 0.45, v.h * 0.42) } else { pos2(v.w * 0.33, v.h * 0.6) };
    let a: f32 = if v.phone { 0.95 } else { -0.12 };
    (c, big, c + Vec2::angled(a) * (big + small) * 0.925, small, a.to_degrees())
}

pub(super) fn scene(s: &Show, v: &View, page: Page) -> Scene {
    let below = |c: Color32| gone(c, v, pos2(v.w / 2., v.h * 1.15));
    let (f, w, h, u, p) = (&s.facts, v.w, v.h, v.u, v.phone);
    let (c, z) = v.stand();
    let pick = |a: f32, b: f32| if p { a } else { b };
    let empty = || Scene { hands: [below(ORANGE), below(PINK), below(INK)], air: vec![] };
    let flat = |hands: [Form; 3]| Scene { hands, air: vec![] };
    let scaled = |d: &[usize], from: f32, by: f32| -> Vec<f32> {
        let most = d.iter().copied().max().unwrap_or(1).max(1) as f32;
        d.iter().map(|&n| z * (from + by * n as f32 / most)).collect()
    };
    match page {
        Page::Hello => {
            let (w, h, p) = (v.w, v.h, v.phone);
            let (c, r) = (pos2(w / 2., h * if p { 0.99 } else { 1.03 }), if p { (w * 1.5).min(h * 0.86) } else { h * 1.02 });
            let d = if p { w * 0.72 / r } else { 0.4 };
            let pick = |a: f32, b: f32| if p { a } else { b };
            let mut air = hello_digits(s, v);
            air.push(Ask::new(Kind::Logo, Foil::Purple, super::logo_up(v), if p { w * 0.52 } else { h * 0.34 }).wait(0.45));
            Scene {
                hands: [
                    sun(ORANGE, c, r * pick(0.6, 0.53), if p { 26 } else { 18 }, r * 1.07, r * 0.88, r * pick(0.036, 0.05), -90.),
                    sun(PINK, c, r * pick(0.54, 0.44), if p { 24 } else { 16 }, r * pick(0.84, 0.74), r * pick(0.73, 0.63), r * pick(0.03, 0.042), -78.),
                    sun(INK, c, r * d, if p { 22 } else { 14 }, r * (d + 0.13), r * (d + 0.07), r * pick(0.026, 0.032), -90.),
                ],
                air,
            }
        }
        Page::Day => {
            let Some(day) = &f.day else { return empty() };
            Scene {
                hands: [fan(ORANGE, c, z * 0.19, &scaled(&day.rays, 0.21, 0.27), &[z * 0.0145]), sun(PINK, c, z * 0.15, 18, z * 0.168, z * 0.168, z * 0.011, -90.), gone(INK, v, c)],
                air: vec![Ask::sleeve(Foil::Blue, 0, day.at, 2.9)],
            }
        }
        Page::Hours => {
            let kinds = digits(f.hours_all.round() as i32);
            let (q, step) = digit_row(v, kinds.len());
            let half = (kinds.len() as f32 - 1.) / 2.;
            let air = kinds
                .into_iter()
                .enumerate()
                .map(|(i, k)| {
                    let side = if i % 2 == 0 { -1. } else { 1. };
                    Ask::new(k, Foil::Lime, c + vec2((i as f32 - half) * step, side * q * 0.02), q).lean(if i % 2 == 0 { -0.07 } else { 0.06 }).wait(0.12 + i as f32 * 0.08)
                })
                .collect();
            Scene { hands: [sun(PURPLE, c, z * 0.33, 24, z * 0.48, z * 0.43, z * 0.022, -90.), sun(ORANGE, c, z * 0.22, 24, z * 0.3, z * 0.27, z * 0.018, -82.), gone(ORANGE, v, c)], air }
        }
        Page::Both => {
            let (a, big, b, small, deg) = discs(v);
            flat([
                wedge(PINK, a, big * 0.84, &[big; 20], &[big * 0.066], deg - 18., 360.),
                wedge(INK, b, small * 0.74, &[small; 12], &[big * 0.066], deg + 165., 360.),
                gone(ORANGE, v, pos2(w * 0.5, h * 1.2)),
            ])
        }
        Page::Quiz => {
            let Some(quiz) = &f.quiz else { return empty() };
            let (x, r, q) = (w / 2., u * pick(1.1, 1.), hang_size(v));
            let (drop, long) = (pick(1.15, 1.2), pick(0.18, 0.35));
            if s.won.is_some() {
                let (at, zoom) = winner(v);
                let big = q * zoom;
                let cy = at.y + big * drop * 0.43 + big * long + big / 2.;
                let mid = pos2(x, cy);
                return Scene {
                    hands: [sun(ORANGE, mid, r * 0.33, 22, r * 0.48, r * 0.41, r * 0.026, -90.), sun(PURPLE, mid, r * 0.22, 18, r * 0.31, r * 0.27, r * 0.02, -80.), gone(INK, v, mid)],
                    air: vec![Ask { hangs: Some((answer(quiz), big, big * long)), ..Ask::new(Kind::Party, Foil::Gold, at, big * drop) }],
                };
            }
            let mid = pos2(x, h * 1.12);
            let foils = [Foil::Red, Foil::Blue, Foil::Gold, Foil::Mint];
            let air = (0..quiz.len().min(4))
                .filter(|i| !s.wrong.contains(i))
                .map(|i| {
                    let at = if p {
                        pos2(w * if i % 2 == 1 { 0.73 } else { 0.27 }, h * if i < 2 { 0.345 } else { 0.66 })
                    } else {
                        pos2(w * (0.5 + (i as f32 - 1.5) * 0.2), h * if i % 2 == 1 { 0.46 } else { 0.41 })
                    };
                    Ask { hangs: Some((i, q, q * long)), ..Ask::new(Kind::Party, foils[i], at, q * drop) }
                })
                .collect();
            Scene { hands: [sun(ORANGE, mid, r * 0.34, 18, r * 0.5, r * 0.42, r * 0.034, -90.), sun(PURPLE, mid, r * 0.24, 16, r * 0.36, r * 0.3, r * 0.028, -78.), gone(INK, v, pos2(x, h * 1.2))], air }
        }
        Page::Began => {
            let Some(began) = &f.began else { return empty() };
            Scene {
                hands: [fan(PINK, c, z * 0.245, &scaled(&began.days, 0.262, 0.215), &[z * 0.0165]), fan(PURPLE, c, z * 0.1, &[z * 0.13; 12], &[z * 0.01]), gone(INK, v, c)],
                air: vec![Ask::sleeve(Foil::Lime, 0, began.peak, 1.6).wait(0.35)],
            }
        }
        Page::Fates => {
            let Some(fates) = &f.fates else { return empty() };
            let (y, k, l, r) = (h + u * 0.1, pick(0.32, 0.36), w * 0.42 / 13., w * 0.4 / 10.);
            let tall = |bars: &[f32]| -> Vec<f32> { bars.iter().map(|b| u * 0.1 + h * (0.05 + k * b)).collect() };
            Scene {
                hands: [
                    comb(INK, pos2(w * pick(0.03, 0.065), y), -90., l, &tall(&fates.burned.bars), l * 0.33),
                    comb(PINK, pos2(w * 0.55, y), -90., r, &tall(&fates.stayed.bars), r * 0.33),
                    gone(ORANGE, v, pos2(w * 0.5, h * 1.1)),
                ],
                air: vec![Ask::sleeve(Foil::Lime, 1, fates.peak, 1.45).wait(0.3)],
            }
        }
        Page::Back => {
            let at = pos2(w * pick(0.68, 0.83), h * pick(0.75, 0.72));
            let tube = Ask { tube: [z * 0.86, z * 0.066, z * 0.076, 2.5], ..Ask::new(Kind::Tube, Foil::Blue, c - vec2(z * 0.34, z * pick(0.2, 0.1)), 0.) };
            Scene {
                hands: [sun(ORANGE, at, z * 0.34, 30, z * 0.62, z * 0.52, z * 0.026, -90.), sun(PINK, at, z * 0.215, 26, z * 0.3, z * 0.265, z * 0.019, -83.), gone(INK, v, at)],
                air: vec![tube.lean(-1.15).wait(0.2)],
            }
        }
        Page::Gap => {
            let (r, q) = (u * 0.25, if p { w * 0.42 } else { h * 0.24 });
            let corner = |col, x| sun(col, pos2(x, h), r, 32, u * 0.315, u * 0.285, u * 0.016, -90.);
            Scene {
                hands: [corner(ORANGE, 0.), corner(PURPLE, w), gone(INK, v, pos2(w * 0.5, h * 1.1))],
                air: vec![Ask { hangs: Some((0, q, q * 0.25)), ..Ask::new(Kind::Party, Foil::Red, pos2(w * 0.5, h * pick(0.47, 0.465)), u * pick(0.42, 0.27)) }.wait(0.4)],
            }
        }
        Page::Late => {
            let most = f.hours.iter().copied().max().unwrap_or(1).max(1) as f32;
            let long: Vec<f32> = f.hours.iter().map(|&n| if n > 0 { z * (0.2 + 0.27 * n as f32 / most) } else { z * 0.17 }).collect();
            let wide: Vec<f32> = f.hours.iter().map(|&n| if n > 0 { z * 0.0165 } else { 0. }).collect();
            let night: Vec<f32> = long[2..5].iter().map(|l| l + z * 0.012).collect();
            Scene {
                hands: [wedge(PURPLE, c, z * 0.165, &long, &wide, -97.5, 360.), wedge(ORANGE, c, z * 0.165, &night, &[z * 0.019], -67.5, 45.), gone(INK, v, c)],
                air: vec![Ask::new(Kind::Moon, Foil::Gold, c, z * 0.4).lean(-0.1)],
            }
        }
        Page::Week => {
            let Some(week) = &f.week else { return empty() };
            let (x, wide) = (w * pick(0.04, 0.42), w * pick(0.92, 0.53));
            let (q, k, most) = (wide / 7., h * pick(0.5, 0.72), week.avg.iter().copied().fold(0., f32::max).max(1e-3));
            let tall: Vec<f32> = week.avg.iter().map(|a| u * 0.16 + k * a / most).collect();
            let best = week.avg.iter().position(|&a| a >= most).unwrap_or(0);
            Scene {
                hands: [comb(ORANGE, pos2(x, h + u * 0.16), -90., q, &tall, q * 0.37), gone(PINK, v, pos2(w, h * 1.2)), gone(INK, v, pos2(0., h * 1.2))],
                air: vec![Ask::sleeve(Foil::Blue, 0, best, 1.16)],
            }
        }
        Page::Top => {
            let (at, q, half) = rows(v);
            let a = u * 0.5;
            let long: Vec<f32> = row_lengths(v, &f.top).iter().map(|l| l + a).collect();
            flat([comb(INK, pos2(-a, at.y), 0., q, &long, half), gone(PINK, v, pos2(-u * 0.3, at.y)), gone(PURPLE, v, pos2(-u * 0.3, at.y))])
        }
        Page::Kind => {
            if s.puffs > 2 {
                let (mid, r, d) = (pos2(w / 2., h / 2.), if p { w * 0.44 } else { u * 0.4 }, w.hypot(h));
                return flat([
                    sun(ORANGE, mid, r * 1.5, 20, d * 0.62, d * 0.5, u * 0.055, -90.),
                    sun(PINK, mid, r * 1.25, 20, r * 1.75, r * 1.6, u * 0.036, -81.),
                    sun(INK, mid, r, 18, r * 1.22, r * 1.14, u * 0.032, -90.),
                ]);
            }
            let (mid, k) = (pos2(w / 2., h * pick(0.57, 0.63)), 1. + s.puffs as f32 * 0.07);
            let big = Ask { big: true, puff: 1. + s.puffs as f32 * 0.14, ..Ask::new(Kind::Party, Foil::Red, mid + vec2(0., u * 0.01), u * pick(0.6, 0.46)) };
            Scene {
                hands: [sun(ORANGE, mid, u * 0.2, 20, u * 0.37 * k, u * 0.31 * k, u * 0.02, -90.), sun(PINK, mid, u * 0.16, 18, u * 0.27 * k, u * 0.23 * k, u * 0.018, -80.), gone(INK, v, mid)],
                air: vec![big],
            }
        }
        Page::All => {
            let side = |col, at| sun(col, at, z * 0.42, 31, z * 0.5, z * 0.47, z * 0.021, -90.);
            flat([side(ORANGE, pos2(w * pick(1.1, 1.), h * pick(0.6, 0.))), side(PURPLE, pos2(0., h)), gone(INK, v, pos2(w / 2., h * 1.2))])
        }
    }
}

/// A cover turned `angle` about the middle of its top edge, in the page's points.
fn tile(ui: &Ui, v: &View, t: &Track, top: Pos2, side: f32, angle: f32, round: f32, a: f32) {
    let (rot, r) = (Rot2::from_angle(angle), round.min(side / 2.));
    // Round the corners one after another, clockwise from the bottom right.
    let mut local: Vec<Vec2> = [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)]
        .iter()
        .enumerate()
        .flat_map(|(i, &(x, y))| {
            let mid = vec2(x * (side / 2. - r), side / 2. + y * (side / 2. - r));
            (0..=16).map(move |j| mid + Vec2::angled((i as f32 + j as f32 / 16.) * std::f32::consts::FRAC_PI_2) * r)
        })
        .collect();
    // A circle has no straight sides: the corners' ends fall together, and a line can't turn there.
    local.dedup_by(|a, b| (*a - *b).length_sq() < 0.01);
    if local.len() > 1 && (local[0] - local[local.len() - 1]).length_sq() < 0.01 {
        local.pop();
    }
    let edge: Vec<Pos2> = local.iter().map(|&p| v.to(top + rot * p)).collect();
    let size = Vec2::splat(side * v.k);
    let texture = t.thumbnail.as_ref().and_then(|url| cover_texture(ui.ctx(), url, size));
    let mut mesh = texture.map_or_else(egui::Mesh::default, |x| egui::Mesh::with_texture(x.id));
    let crop = texture.map(|x| crop_uv(x.size.x / x.size.y, 1.));
    let tint = if texture.is_some() { Color32::WHITE } else { INK }.gamma_multiply(a);
    for (p, &pos) in local.iter().zip(&edge) {
        let uv = crop.map_or(WHITE_UV, |c| c.lerp_inside(vec2(p.x / side + 0.5, p.y / side)));
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    for i in 1..edge.len() as u32 - 1 {
        mesh.add_triangle(0, i, i + 1);
    }
    ui.painter().add(mesh);
    // The mesh has hard edges; a thin line softens them.
    ui.painter().add(egui::Shape::closed_line(edge, egui::Stroke::new(1., INK.gamma_multiply(a * 0.35))));
}

/// The round cover in the middle of a page's suns.
fn disc(ui: &Ui, v: &View, t: &Track, mid: Pos2, side: f32, a: f32) {
    tile(ui, v, t, mid - vec2(0., side / 2.), side, 0., side / 2., a);
}

fn job(s: &str, size: f32, weight: Weight, w: f32, align: Align) -> LayoutJob {
    let big = matches!(weight, Weight::Display);
    let mut job = LayoutJob { halign: align, break_on_newline: true, ..Default::default() };
    job.wrap.max_width = w;
    let format = egui::TextFormat {
        font_id: font_w(size, weight),
        color: Color32::PLACEHOLDER,
        extra_letter_spacing: if big { -0.03 * size } else { 0. },
        line_height: Some(size * if big { 1. } else { 1.35 }),
        ..Default::default()
    };
    job.append(s, 0., format);
    job
}

/// `size`, made smaller until the big line `s` takes no more than `lines` lines of `w`.
fn fit(ui: &Ui, s: &str, mut size: f32, w: f32, lines: usize) -> f32 {
    while size > 18. && ui.painter().layout_job(job(s, size, Weight::Display, w, Align::LEFT)).rows.len() > lines {
        size *= 0.92;
    }
    size
}

/// `say` with its own sizes and the most lines the head may take.
#[allow(clippy::too_many_arguments)]
fn say_in(ui: &Ui, v: &View, ink: Ink, at: Rect, head: &str, body: &str, align: Align, (size, small, lines): (f32, f32, usize)) -> f32 {
    let x = if align == Align::Center { at.center().x } else { at.min.x };
    let (a, dy) = ink.up(0, v);
    // On a phone the way out is in the corner: a first line there stays clear of it.
    let corner = v.phone && at.min.y < v.top + 90.;
    let (top, room) = match align {
        Align::Center if corner => (at.min.y + 34., at.width()),
        _ if corner => (at.min.y, at.width() - 46.),
        _ => (at.min.y, at.width()),
    };
    let size = fit(ui, head, size, room, lines);
    let r = text(ui, v, pos2(x, top + dy), head, size, Weight::Display, ink.fg.gamma_multiply(a), room, align);
    let y = r.max.y - dy + small * 0.8;
    let (a, dy) = ink.up(1, v);
    let r = text(ui, v, pos2(x, y + dy), body, small, Weight::Semi, ink.fg.gamma_multiply(a), at.width(), align);
    r.max.y - dy
}

/// Draws the words, covers and figures of a page; what was pressed on it comes back.
pub(super) fn draw(ui: &mut Ui, s: &Show, v: &View, page: Page, ink: Ink) -> Option<Go> {
    let (f, w, h, u, p) = (&s.facts, v.w, v.h, v.u, v.phone);
    let (c, z) = v.stand();
    // Balloons and shapes belong to the next page as soon as this one is leaving.
    let (here, time) = (ink.out == 0., ui.input(|i| i.time) as f32);
    let (at, shown) = (words(v), ink.fade(0.7, v));
    // Across the whole page, over its middle.
    let centred = Rect::from_min_max(pos2(22., at.min.y), pos2(w - 22., h));
    let wide = Rect::from_min_size(at.min, vec2(if p { at.width() } else { w * 0.8 }, h));
    let say = |at: Rect, head: &str, body: &str| say_in(ui, v, ink, at, head, body, Align::LEFT, (head_size(v), body_size(v), 3));
    let mut go = None;
    match page {
        Page::Hello => {
            let size = head_size(v);
            let y = v.h - if v.phone { 80. } else { v.h * 0.05 } - size * 1.75;
            let (a, dy) = ink.up(0, v);
            text(ui, v, pos2(v.w / 2., y + dy), "Wrapped", size, Weight::Display, ink.fg.gamma_multiply(a), v.w, Align::Center);
            let (a, dy) = ink.up(1, v);
            me(ui, v, pos2(v.w / 2., y + size * 1.38 + dy), (v.u * 0.029).clamp(18., 28.), ink.fg, a, Align::Center);
        }
        Page::Day => {
            let day = f.day.as_ref()?;
            say(at, &day.say.head, &day.say.body);
            disc(ui, v, &day.song.track, c, z * 0.27, shown);
        }
        Page::Hours => {
            say(at, &f.time.head, &f.time.body);
        }
        Page::Both => {
            let both = f.both.as_ref()?;
            say(wide, &both.say.head, "");
            let (a, _, b, small, _) = discs(v);
            let size = if p { 16. } else { (u * 0.022).clamp(14., 20.) };
            for (mid, (name, n), col) in [(a, &both.a, INK), (b, &both.b, PINK)] {
                let (col, top) = (col.gamma_multiply(shown), mid.y - size * 1.9);
                let mut count = n.to_string();
                for i in (1..count.len()).rev().skip(2).step_by(3) {
                    count.insert(i, ',');
                }
                text(ui, v, pos2(mid.x, top), &count, size * 2.3, Weight::Display, col, size * 12., Align::Center);
                text(ui, v, pos2(mid.x, top + size * 2.4), &format!("{name} plays"), size, Weight::Semi, col, size * 12., Align::Center);
            }
            let beside = b.x + small + w * 0.025;
            let gap = if p { 8. } else { 12. };
            let side = if p { (w - 44. - 5. * gap) / 6. } else { (h * 0.15).min((w - beside - w * 0.03 - gap) / 2.) };
            for (i, t) in both.songs.iter().take(6).enumerate() {
                let corner = if p { pos2(22. + i as f32 * (side + gap), h * 0.8) } else { pos2(beside + (i % 2) as f32 * (side + gap), h * 0.24 + (i / 2) as f32 * (side + gap)) };
                cover(ui, v, t, Rect::from_min_size(corner, Vec2::splat(side)), 10. * v.k, shown);
            }
        }
        Page::Quiz => {
            f.quiz.as_ref()?;
            let (head, body) = s.say.as_ref().map_or(("Which one did you play most?", "Tap a cover."), |(a, b)| (a.as_str(), b.as_str()));
            say(wide, head, body);
        }
        Page::Began => {
            let began = f.began.as_ref()?;
            say(at, &began.say.head, &began.say.body);
            disc(ui, v, &began.song.track, c, z * 0.42, shown);
        }
        Page::Fates => {
            let fates = f.fates.as_ref()?;
            let (side, drop) = (if p { 64. } else { (u * 0.14).clamp(60., 150.) }, u * 0.022);
            let sizes = (if p { 30. } else { head_size(v) }, if p { 17. } else { body_size(v) }, 2);
            let mut below = at.min.y;
            for (i, fate) in [&fates.burned, &fates.stayed].into_iter().enumerate() {
                // Side by side over their bars; on a phone one under the other, the cover beside the words.
                let (corner, words) = if p {
                    let y = if i == 0 { at.min.y } else { (below + 14.).max(v.top + 212.) };
                    (pos2(22., y), Rect::from_min_max(pos2(22. + side + 14., y), pos2(w - 22., h)))
                } else {
                    let x = if i == 0 { at.min.x } else { w * 0.55 };
                    (pos2(x, at.min.y), Rect::from_min_size(pos2(x, at.min.y + side + drop), vec2(w * 0.38, h)))
                };
                cover(ui, v, &fate.song.track, Rect::from_min_size(corner, Vec2::splat(side)), 10. * v.k, shown);
                below = say_in(ui, v, ink, words, &fate.say.head, &fate.say.body, Align::LEFT, sizes).max(corner.y + side);
            }
        }
        Page::Back => {
            let back = f.back.as_ref()?;
            say(at, &back.say.head, &back.say.body);
            disc(ui, v, &back.song.track, pos2(w * if p { 0.68 } else { 0.83 }, h * if p { 0.75 } else { 0.72 }), z * 0.38, shown);
        }
        Page::Gap => {
            let gap = f.gap.as_ref()?;
            say_in(ui, v, ink, centred, &gap.say.head, &gap.say.body, Align::Center, (head_size(v), body_size(v), if p { 2 } else { 3 }));
        }
        Page::Late => {
            let late = f.late.as_ref()?;
            say(at, &late.say.head, &late.say.body);
        }
        Page::Week => {
            let week = f.week.as_ref()?;
            say(at, &week.say.head, &week.say.body);
            {
                let a = ink.fade(0.8, v);
                for (j, letter) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
                    let bar = s.hands[0].nth(v, j, 7, time);
                    // The cover sits where the bar's own line crosses this height.
                    let (side, y) = (bar.w * if p { 1.95 } else { 1.6 }, h * if p { 0.83 } else { 0.8 });
                    let rise = bar.foot.y - bar.tip.y;
                    let x = bar.foot.x + (bar.tip.x - bar.foot.x) * if rise.abs() > 1. { (bar.foot.y - y) / rise } else { 0. };
                    if let Some(song) = &week.songs[j] {
                        cover(ui, v, &song.track, Rect::from_min_size(pos2(x - side / 2., y), Vec2::splat(side)), 8. * v.k, a);
                    }
                    let size = (bar.w * 0.95).max(18.);
                    let tip = pos2(bar.tip.x, (bar.tip.y + bar.w * 0.35).min(h - size * 1.5));
                    ui.painter().text(v.to(tip + vec2(0., size * 0.75)), egui::Align2::CENTER_CENTER, letter, font_w(size * v.k, Weight::Extra), INK.gamma_multiply(a));
                }
            }
        }
        Page::Top => {
            let (a, dy) = ink.up(0, v);
            text(ui, v, pos2(wide.min.x, wide.min.y + dy), "Your top five.", head_size(v), Weight::Display, ink.fg.gamma_multiply(a), wide.width(), Align::LEFT);
            let (first, q, half) = rows(v);
            let side = half * 1.3;
            for (j, (song, long)) in f.top.iter().zip(row_lengths(v, &f.top)).enumerate() {
                let a = ink.fade(0.5 + j as f32 * 0.08, v);
                let slide = (a - 1.) * u * 0.09;
                let y = first.y + q * (j as f32 + 0.5);
                cover(ui, v, &song.track, Rect::from_min_size(pos2(first.x + slide, y - side / 2.), Vec2::splat(side)), 8. * v.k, a);
                let x = first.x + side + if p { 12. } else { 20. };
                let mut line = job(&song.track.title, (half * 0.66).min(34.) * v.k, Weight::Extra, 0., Align::LEFT);
                line.wrap = egui::text::TextWrapping::truncate_at_width((w - x - 16.) * v.k);
                let title = ui.painter().layout_job(line);
                let place = v.to(pos2(x + slide, y - half * 0.24)) - vec2(0., title.size().y / 2.);
                // Pale on the ground, pink where the bar is under it.
                ui.painter().galley(place, title.clone(), PALE.gamma_multiply(a));
                let bar = Rect::from_min_max(v.to(pos2(-half, y - half)), v.to(pos2(long, y + half)));
                ui.painter().with_clip_rect(bar.intersect(ui.clip_rect())).galley(place, title, PINK.gamma_multiply(a));
                let size = (half * 0.38).min(18.).max(if p { 15. } else { 13. });
                let plays = if song.plays == 1 { "1 play".into() } else { format!("{} plays", song.plays) };
                ui.painter().text(v.to(pos2(x + slide, y + half * 0.42)), egui::Align2::LEFT_CENTER, plays, font_w(size * v.k, Weight::Semi), PINK.gamma_multiply(a));
            }
        }
        Page::Kind if s.puffs < 3 => {
            let body = ["Tap the balloon until it pops.", "Keep going.", "One more."][s.puffs.min(2)];
            say_in(ui, v, ink, centred, "What kind of listener are you?", body, Align::Center, (head_size(v), body_size(v), 3));
        }
        Page::Kind => {
            // Inside the dark disc: the user, what they are, and why.
            let name = f.kind.name.replacen(' ', "\n", 1);
            let r = if p { w * 0.44 } else { u * 0.4 };
            let big = fit(ui, &name, (u * 0.12).clamp(46., 140.), r * 1.8, name.lines().count());
            let (small, room) = (if p { 17. } else { body_size(v) }, if p { 13. } else { 20. });
            let room = (small * room).min(w - 44.);
            let mine = (u * 0.029).clamp(18., 28.);
            let tall = |s: &str, size, weight, w| ui.painter().layout_job(job(s, size, weight, w, Align::Center)).size().y;
            let (head, body) = (tall(&name, big, Weight::Display, w), tall(&f.kind.body, small, Weight::Semi, room));
            let top = (h - mine * 2.4 - head - small * 0.9 - body) / 2.;
            let (a, dy) = ink.up(0, v);
            me(ui, v, pos2(w / 2., top + dy), mine, PINK, a, Align::Center);
            text(ui, v, pos2(w / 2., top + mine * 2.4 + dy), &name, big, Weight::Display, PINK.gamma_multiply(a), w, Align::Center);
            let (a, dy) = ink.up(1, v);
            text(ui, v, pos2(w / 2., top + mine * 2.4 + head + small * 0.9 + dy), &f.kind.body, small, Weight::Semi, PINK.gamma_multiply(a), room, Align::Center);
        }
        Page::All => return super::overview::draw(ui, s, v, ink),
    }
    // The covers on the balloons' strings. A popped one still falls.
    if matches!(page, Page::Quiz | Page::Gap) {
        for b in s.air.iter().filter(|b| here || !b.here()) {
            let Some((i, q, _)) = b.ask.hangs else { continue };
            let song = match page {
                Page::Quiz => f.quiz.as_ref().and_then(|q| q.get(i)),
                // A popped one left over from the quiz is not this page's.
                _ => f.gap.as_ref().filter(|_| b.here() || !here).map(|g| &g.song),
            };
            let (Some(song), side) = (song, q * b.zoom.0 * b.grown.clamp(0., 1.)) else { continue };
            if side < 1. {
                continue;
            }
            tile(ui, v, &song.track, b.card, side, b.card_turn(v), 10., if here { 1. } else { shown });
            if here && page == Page::Quiz && s.won.is_none() && b.here() && ink.t > 0.35 {
                let r = Rect::from_min_max(v.to(b.card - vec2(side / 2., 0.)), v.to(b.card + vec2(side / 2., side)));
                let hit = ui.interact(r, ui.scope_id().with(("wrapped-quiz", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if hit.clicked() {
                    go = Some(Go::Guess(i));
                }
            }
        }
    }
    go
}

// ---- Parts ----

/// The size of a page's first line and of the text under it.
pub(super) fn head_size(v: &View) -> f32 {
    if v.phone { (v.w * 0.094).clamp(32., 48.) } else { (v.u * 0.086).clamp(34., 92.) }
}

pub(super) fn body_size(v: &View) -> f32 {
    if v.phone { 18. } else { (v.u * 0.027).clamp(16., 26.) }
}

/// Text in the page's points from its top left (or top middle) at `at`, broken at `w`; returns what it takes up.
#[allow(clippy::too_many_arguments)]
pub(super) fn text(ui: &Ui, v: &View, at: Pos2, s: &str, size: f32, weight: Weight, color: Color32, w: f32, align: Align) -> Rect {
    let g = ui.painter().layout_job(job(s, size, weight, w, align));
    let size = g.size();
    ui.painter().galley(v.to(at), g, color);
    let x = if align == Align::Center { at.x - size.x / 2. } else { at.x };
    Rect::from_min_size(pos2(x, at.y), size)
}

/// Where a page's words go: beside its picture, or over it on a phone.
pub(super) fn words(v: &View) -> Rect {
    if v.phone {
        Rect::from_min_max(pos2(22., v.top + 58.), pos2(v.w - 22., v.h))
    } else {
        let l = (v.w * 0.065).clamp(64., 110.);
        Rect::from_min_size(pos2(l, v.h * 0.09), vec2(v.w * 0.34, v.h))
    }
}

/// A cover, `round` at its corners.
pub(super) fn cover(ui: &Ui, v: &View, t: &Track, r: Rect, round: f32, a: f32) {
    let r = Rect::from_min_max(v.to(r.min), v.to(r.max));
    ui.painter().rect_filled(r, rad(round), INK.gamma_multiply(a * 0.35));
    if let Some(url) = &t.thumbnail {
        paint_cover(ui, url, r, rad(round), Color32::WHITE.gamma_multiply(a));
    }
}

/// The user's picture and name, `size` being the name's.
pub(super) fn me(ui: &Ui, v: &View, at: Pos2, size: f32, color: Color32, a: f32, align: Align) -> Rect {
    let name = crate::profile::name();
    let (pic, side) = (crate::profile::picture_uri(), size * 1.7);
    let name_w = text_w(ui.painter(), &name, font_w(size, Weight::Bold));
    let w = pic.as_ref().map_or(0., |_| side + size * 0.5) + name_w;
    let x = if align == Align::Center { at.x - w / 2. } else { at.x };
    let r = Rect::from_min_size(pos2(x, at.y), vec2(w, side));
    if let Some(url) = pic {
        let c = Rect::from_min_size(v.to(r.min), vec2(side, side));
        paint_cover(ui, &url, c, rad(side / 2.), Color32::WHITE.gamma_multiply(a));
    }
    ui.painter().text(v.to(r.right_center()), egui::Align2::RIGHT_CENTER, name, font_w(size, Weight::Bold), color.gamma_multiply(a));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_fit_their_side_of_the_page() {
        for (w, h) in [(1280., 720.), (360., 640.), (3440., 1440.)] {
            let v = View::test(w, h);
            for n in 1..=4 {
                let (q, step) = digit_row(&v, n);
                let half = ((n - 1) as f32 * step + q * 0.72) / 2.;
                let (left, right) = (v.stand().0.x - half, v.stand().0.x + half);
                let from = if v.phone { 0. } else { words(&v).max.x };
                assert!(left >= from - 0.5 && right <= w + 0.5, "{w}x{h} {n}: {left}..{right}");
                assert!(q > head_size(&v) * 2., "{w}x{h} {n}: {q}");
            }
        }
    }
}
