//! The way in: a banner in the look of it all, drawn to whatever shape it is given. Opening it, the same picture is laid out
//! anew for a hole that grows over the window, so it is one move from the card to the whole screen.

use super::air::{Ask, Foil};
use super::gl::{self, Kind, Stage};
use super::shapes::{sun, Hand};
use super::{Ground, Look, Scene, View, INK, ORANGE, PINK};
use super::air::Air;
use crate::gfx::*;
use eframe::egui::{self, pos2, vec2, Align, Painter, Pos2, Rect, Ui};

pub(super) const LOOK: Look = Look { ground: Ground::Poster, fg: INK, light: pos2(0.62, 0.42), beams: [false, false] };

pub(super) const SHADE: f32 = 0.1;

/// How the picture stands. At rest on the page, diving into it, or on its way back onto the page.
#[derive(Clone, Copy)]
pub(super) struct Pose {
    /// Whether a pointer rests on it, and how far the dive into it has come, 0..=1.
    pub over: f32,
    /// How much of a wide banner the card is ([`wideness`]): the picture keeps that layout all the way.
    pub wide: f32,
    pub go: f32,
    /// How far everything on the ground has grown.
    pub grown: f32,
    pub dark: f32,
    /// Opacity of the ground, the balloons and the words.
    pub ground: f32,
    pub air: f32,
    pub words: f32,
}

pub(super) const REST: Pose = Pose { over: 0., wide: 0., go: 0., grown: 1., dark: 0., ground: 1., air: 1., words: 1. };

/// How much of a wide banner a card is: a tall one has the balloons in a corner, a wide one the year across half of it.
pub(super) fn wideness(r: Rect) -> f32 {
    smooth(r.width() / r.height() - 2.3)
}

/// The three suns and what floats over them. Every measure follows from the shape of `v`, so that it changes evenly while
/// the banner grows into the window.
fn scene(v: &View, year: i32, pose: &Pose) -> Scene {
    let (w, h, go, over, m) = (v.w, v.h, pose.go, pose.over, pose.wide);
    let mix = |tall: f32, wide: f32| tall + (wide - tall) * m;
    let s = h * mix(0.8 + 0.2 * ((w / h - 0.5) / 0.6).clamp(0., 1.) + 0.22 * (w / h - 1.6).clamp(0., 0.7), 1.5);
    let c = pos2(mix(w - (h * 0.18).min(w * 0.14), w - h * 1.3), h * mix(0.87, 1.08));
    let turn = |k: f32| (over * 7. + go * 34.) * k;
    let (r, near) = ((1. + go * 0.25) * (1. + over * 0.03), 1. + go * go * 0.9);
    // One after another out of the ground.
    let up = |i: f32| bezier(0.2, 0.8, 0.2, 1., (pose.grown * 1.3 - i * 0.1).clamp(0., 1.));
    let ray = |i: f32, col, r0: f32, l: f32, wide: f32, a: f32| {
        let s = s * up(i).max(1e-3);
        sun(col, c, s * r0, 9, s * l * r, s * l * r, s * wide, a)
    };
    // They come past on the way in, each at its own pace.
    let fly = |at: Pos2, pace: f32| c + (at - c) * (1. + go * go * pace);
    let float = |x: f32, y: f32, pace: f32| fly(c + vec2(s * x, h * y), pace);
    let long = |foil, at: Pos2, lean: f32, l: f32, r: f32| {
        let (l, r) = (h * l * near * up(3.), h * r * near * up(3.));
        Ask { tube: [l, r * 0.92, r, 0.], lean, ..Ask::new(Kind::Tube, foil, at - egui::Vec2::angled(lean) * l / 2., 0.) }
    };
    let wide = |x: f32, y: f32| pos2(w - h * x, h * y);
    let logo = float(-0.78, -0.56, 1.4).lerp(fly(wide(0.5, 0.47 - over * 0.04), 1.4), m);
    let lime = float(-0.4, -0.55, 1.).lerp(fly(wide(3.25, 0.8), 1.), m);
    let red = float(-0.05, -0.38, 0.7).lerp(fly(wide(0.22, 0.95), 0.7), m);
    let mut air = vec![
        long(Foil::Lime, lime, mix(1.08, -0.5) + over * 0.05, mix(0.62, 0.5), mix(0.1, 0.075)),
        long(Foil::Red, red, mix(1.5, 2.5) - over * 0.05, mix(0.48, 0.6), mix(0.088, 0.085)),
        Ask::new(Kind::Logo, Foil::Silver, logo, h * mix(0.6, 0.62) * near * up(2.)).lean(mix(-0.1, 0.12) - over * 0.08),
    ];
    if m > 0.01 {
        let foils = [Foil::Gold, Foil::Blue, Foil::Mint, Foil::Red];
        for (i, k) in super::pages::year(year).into_iter().enumerate().take(4) {
            let n = i as f32;
            // A pointer on it lets them bounce up, every other one further.
            let y = [0.5, 0.43, 0.53, 0.45][i] - over * [0.05, 0.02, 0.06, 0.03][i];
            air.push(Ask::new(k, foils[i], fly(wide(2.72 - n * 0.56, y), 0.8 + n * 0.25), h * 0.86 * m * near * up(1. + n)).lean([-0.14, 0.08, -0.07, 0.12][i] * (1. + over * 0.5)));
        }
    }
    Scene {
        hands: [ray(0., ORANGE, 0.42, mix(1.19, 1.02), 0.09, mix(-88., -90.) + turn(1.)), ray(1., PINK, 0.3, mix(0.76, 0.7), 0.085, -64. + turn(-0.8)), ray(2., INK, mix(0.21, 0.13), mix(0.42, 0.4), 0.049, -74. + turn(1.3))],
        air,
    }
}

/// Its words: in the lower left corner, or beside the year on a wide one.
fn words(ui: &Ui, v: &View, year: i32, m: f32, a: f32) {
    let ink = |a: f32| INK.gamma_multiply(a.clamp(0., 1.));
    let wide = a * (m * 2. - 1.);
    if wide > 0. {
        // What is left of the balloons.
        let (x, room) = (v.h * 0.14, v.w - v.h * 3.4);
        // None left while it is on its way to the window's shape.
        let size = (v.h * 0.33).min(room / 4.1).max(8.);
        let small = (size * 0.27).max(14.);
        let y = (v.h - size * 1.06 - small * 1.35) / 2.;
        super::pages::text(ui, v, pos2(x, y), "Wrapped", size, Weight::Display, ink(wide), f32::INFINITY, Align::Min);
        super::pages::text(ui, v, pos2(x + size * 0.04, y + size * 1.06), "See what you played.", small, Weight::Bold, ink(wide), f32::INFINITY, Align::Min);
    }
    let tall = a * (1. - m * 2.);
    if tall > 0. {
        let size = (v.h * (0.2 + 0.06 * (v.w / v.h - 1.6).clamp(0., 2.))).min(v.w * 0.19);
        let (x, y) = ((v.w.min(v.h * 1.6) * 0.06).max(16.), v.h * 0.93 - size * 1.92);
        for (i, s) in [year.to_string().as_str(), "Wrapped"].into_iter().enumerate() {
            super::pages::text(ui, v, pos2(x, y + size * 0.86 * i as f32), s, size, Weight::Display, ink(tall), f32::INFINITY, Align::Min);
        }
    }
}

/// The whole picture in `hole`, up to its square corners: on the page, and on the way from there to the window and back.
pub(super) fn paint(ui: &Ui, hole: Rect, year: i32, pose: Pose) {
    let v = View::new(hole, true);
    let Scene { hands, air } = scene(&v, year, &pose);
    let hands = { let mut i = 0..; hands.map(|f| Hand::new(i.next().unwrap_or(0), f)) };
    let air: Vec<Air> = air.into_iter().enumerate().map(|(n, a)| Air::new(a, n, &v, &hands, true)).collect();
    let light = pos2(v.w * LOOK.light.x, v.h * LOOK.light.y);
    let s = Stage { light, a: LOOK.ground.lit(), wipe: None, beams: Default::default(), lum: [0.; 2], dark: pose.dark, shade: SHADE };
    let faded = |a: f32| {
        let mut p = ui.painter().clone();
        p.multiply_opacity(a.clamp(0., 1.));
        p
    };
    gl::stage(&faded(pose.ground), &v, hole, s, false);
    if pose.grown > 0. {
        shapes(ui.painter(), &v, &hands, 0.);
    }
    gl::stage(&faded(pose.ground), &v, hole, s, true);
    if pose.air > 0. && pose.grown > 0. {
        gl::balloons(&faded(pose.air), &v, air.iter().filter_map(|b| b.look(&v, 0.)).collect());
    }
    if pose.words > 0. {
        words(ui, &v, year, pose.wide, pose.words);
    }
}

/// The tween of the pointer's effect on the card in `ui`.
pub(super) fn hover_id(ui: &Ui) -> egui::Id {
    ui.scope_id().with("wrapped-card").with("over")
}

/// When it is pressed: how far the pointer had moved it, and the scale it gave way to.
pub(crate) fn card(ui: &mut Ui, r: Rect, round: f32, year: i32) -> Option<(f32, f32)> {
    let ctx = ui.ctx().clone();
    let from = mark(ui);
    let hit = press(ui, "wrapped-card", r);
    // Not the response: that takes a frame to notice a pointer that was there before the card.
    let hover = ui.rect_contains_pointer(r) && !crate::phone::is_phone();
    let over = tween(&ctx, hover_id(ui), hover as u8 as f32, 0.6, ease_out);
    let inner = crate::app::App::region(ui, r);
    gl::rounded(inner.painter(), r, round, || paint(&inner, r, year, Pose { over, wide: wideness(r), ..REST }));
    let s = 1. - 0.02 * held(ui, &hit);
    squish(ui, from, r.center(), s);
    hit.clicked().then_some((over, s))
}

/// The flat shapes.
pub(super) fn shapes(p: &Painter, v: &View, hands: &[Hand; 3], time: f32) {
    let pixel = 1. / p.pixels_per_point();
    for h in hands {
        p.add(h.mesh(v, time, pixel));
    }
}
