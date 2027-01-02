//! The balloons' motion: springs, strings and the covers that hang from them, and the scraps one leaves when it pops.

use super::gl::{Kind, Look};
use super::shapes::{Hand, Live};
use super::View;
use eframe::egui::{vec2, Color32, Pos2, Vec2};

/// The foils: dark, plain and lit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Foil {
    Purple,
    Lime,
    Blue,
    Red,
    Gold,
    Mint,
    Silver,
}

impl Foil {
    pub(crate) fn colors(self) -> [Color32; 3] {
        match self {
            Foil::Purple => [0x26005c, 0xa44dff, 0xf8ebff],
            Foil::Lime => [0x123000, 0x8be000, 0xf8ffd8],
            Foil::Blue => [0x04104a, 0x2f62ff, 0xe2ecff],
            Foil::Red => [0x40000f, 0xff2148, 0xffe6ea],
            Foil::Gold => [0x4a2100, 0xffb300, 0xfff7d2],
            Foil::Silver => [0x211a3a, 0xb7b1d8, 0xffffff],
            Foil::Mint => [0x00332b, 0x14d3a8, 0xe0fff6],
        }
        .map(super::hex)
    }
}

/// A balloon as a page asks for it, in the page's points.
#[derive(Clone, Copy)]
pub(crate) struct Ask {
    pub kind: Kind,
    pub foil: Foil,
    pub at: Pos2,
    pub size: f32,
    /// How far it leans, radians.
    pub lean: f32,
    /// Seconds before it comes.
    pub wait: f32,
    /// A tube's length, two radii and bend.
    pub tube: [f32; 4],
    /// The finger a tube is pulled over: which shape, which finger, and how much fatter it is.
    pub sits: Option<(usize, usize, f32)>,
    /// A cover hanging from it: its number on the page, its size and how long the string is.
    pub hangs: Option<(usize, f32, f32)>,
    /// The one that gets pumped up: no string, and a tap is for it.
    pub big: bool,
    pub puff: f32,
}

impl Ask {
    pub(crate) fn new(kind: Kind, foil: Foil, at: Pos2, size: f32) -> Ask {
        Ask { kind, foil, at, size, lean: 0., wait: 0.12, tube: [0.; 4], sits: None, hangs: None, big: false, puff: 1. }
    }

    /// A long balloon pulled over finger `f` of shape `hand`.
    pub(crate) fn sleeve(foil: Foil, hand: usize, f: usize, fat: f32) -> Ask {
        Ask { sits: Some((hand, f, fat)), ..Ask::new(Kind::Tube, foil, Pos2::ZERO, 0.) }
    }

    pub(crate) fn lean(self, lean: f32) -> Ask {
        Ask { lean, ..self }
    }

    pub(crate) fn wait(self, wait: f32) -> Ask {
        Ask { wait, ..self }
    }
}

pub(crate) struct Air {
    pub ask: Ask,
    pub at: Pos2,
    v: Vec2,
    /// Its speed as it looks, a little late.
    lag: Vec2,
    /// Where the spring takes it.
    pub to: Pos2,
    age: f32,
    /// How far it is blown up, and how fast that goes.
    pub grown: f32,
    grow_v: f32,
    lean: (f32, f32),
    pub squash: (f32, f32),
    seed: f32,
    /// On its way out, for so long.
    leaving: Option<f32>,
    pub popped: bool,
    /// Where a finger drags it.
    pub grab: Option<Pos2>,
    /// Let go off its finger and not back on it yet.
    back: bool,
    /// The cover: where it hangs, where it was, and how large it has become next to what was asked for.
    pub card: Pos2,
    card_was: Pos2,
    pub zoom: (f32, f32),
}

impl Air {
    pub(crate) fn new(ask: Ask, n: usize, v: &View, hands: &[Hand; 3], now: bool) -> Air {
        let seed = (n as f32 * 0.37 + ask.at.x * 0.0021).fract().abs();
        let at = if now || ask.sits.is_some() { ask.at } else { ask.at + vec2(0., v.u * 0.6) };
        let mut b = Air {
            ask, at, v: Vec2::ZERO, lag: Vec2::ZERO, to: ask.at, age: 0., grown: now as u8 as f32, grow_v: 0., lean: (0., 0.), squash: (0., 0.), seed,
            leaving: None, popped: false, grab: None, back: false, card: at, card_was: at, zoom: (1., 1.),
        };
        if ask.sits.is_some() {
            b.sit(v, hands, 0.);
            b.at = b.to;
        }
        if let Some((.., len)) = ask.hangs {
            b.card = at + vec2(0., ask.size * 0.43 + len);
            b.card_was = b.card;
        }
        b
    }

    /// Comes up at once, with a push.
    pub(crate) fn burst_in(mut self) -> Air {
        (self.ask.wait, self.grow_v, self.age) = (-1., 6., 1.);
        self
    }

    pub(crate) fn here(&self) -> bool {
        self.leaving.is_none() && !self.popped
    }

    pub(crate) fn size(&self) -> f32 {
        self.ask.size * self.zoom.0
    }

    pub(crate) fn leave(&mut self, v: &View) {
        if self.leaving.is_none() {
            self.leaving = Some(0.);
            self.grab = None;
            self.v.y += v.u * 0.16;
            self.lean.1 += (self.seed - 0.5) * 2.;
            self.ask.hangs = self.ask.hangs.filter(|_| self.popped);
        }
    }

    fn on_finger(&self) -> bool {
        self.ask.sits.is_some() && self.leaving.is_none()
    }

    fn sit(&mut self, v: &View, hands: &[Hand; 3], time: f32) {
        let (Some((hand, f, fat)), true) = (self.ask.sits, self.on_finger()) else { return };
        let Live { foot, tip, w, len } = hands[hand].finger(v, f, time);
        let (d, r) = ((tip - foot).normalized(), w * fat * 1.06);
        let back = (r * 0.6).min(len * 0.2);
        self.ask.tube = [(len + back + r * 0.3).max(1.), (r * 0.8).max(0.5), r.max(0.5), 0.];
        self.ask.lean = d.angle();
        self.to = foot - d * back;
    }

    pub(crate) fn step(&mut self, dt: f32, time: f32, v: &View, hands: &[Hand; 3]) {
        self.sit(v, hands, time);
        self.zoom.0 += (self.zoom.1 - self.zoom.0) * (1. - (-dt * 4.).exp());
        self.age += dt;
        if v.still {
            self.grown = 1.;
        } else if self.leaving.is_none() && self.age > self.ask.wait * 1.6 + 0.2 {
            self.grow_v += ((1. - self.grown) * 62. - self.grow_v * 10.) * dt;
            self.grown += self.grow_v * dt;
        }
        let on = self.on_finger();
        if let Some(g) = self.grab {
            let was = self.at;
            self.at += (g - self.at) * (1. - (-dt * 26.).exp());
            self.v += ((self.at - was) / dt - self.v) * 0.12;
            self.back = true;
        } else if let Some(t) = &mut self.leaving {
            *t += dt;
            self.v.y -= v.u * 5. * (*t / 0.35).min(1.) * dt;
            self.at += self.v * dt;
        } else if on && !self.back {
            (self.at, self.v) = (self.to, Vec2::ZERO);
        } else {
            let float = if v.still || on { 0. } else { (time * 0.9 + self.seed * 9.).sin() * v.u * 0.007 };
            let (k, c) = if on { (90., 17.) } else { (46., 8.) };
            self.v += ((self.to + vec2(0., float) - self.at) * k - self.v * c) * dt;
            self.at += self.v * dt;
            if on && (self.to - self.at).length() < 0.5 && self.v.length() < 5. {
                self.back = false;
            }
        }
        self.lag += (self.v - self.lag) * (dt * 9.).min(1.);
        let pull = if self.leaving.is_some() { 0. } else { 50. };
        self.lean.1 += (-self.lean.0 * pull - self.lean.1 * 7.) * dt;
        self.lean.0 += self.lean.1 * dt;
        self.squash.1 += (-self.squash.0 * 230. - self.squash.1 * 10.) * dt;
        self.squash.0 += self.squash.1 * dt;
        if let Some((.., len)) = self.ask.hangs {
            let (knot, len) = (self.knot(), len * self.zoom.0);
            let speed = (self.card - self.card_was) * (1. - dt * 1.6);
            self.card_was = self.card;
            self.card += speed + vec2(0., v.u * 3. * dt * dt);
            let d = self.card - knot;
            if !self.popped && d.length() > len {
                self.card = knot + d.normalized() * len;
            }
        }
    }

    /// Where the string is tied.
    pub(crate) fn knot(&self) -> Pos2 {
        let s = self.size() * 0.43 * self.ask.puff;
        self.at + vec2(-(self.ask.lean + self.lean.0).sin() * s, s * self.grown.min(1.1))
    }

    /// How far the cover hanging from it is turned.
    pub(crate) fn card_turn(&self, v: &View) -> f32 {
        let d = self.card - self.at;
        (-d.x).atan2(d.y.max(40.)) * 0.8 + if self.popped { self.card.y / v.h * 0.5 } else { 0. }
    }

    pub(crate) fn gone(&self, v: &View) -> bool {
        match self.leaving {
            _ if self.popped => self.ask.hangs.is_none() || self.card.y > v.h * 1.3,
            Some(_) => self.at.y < -self.size().max(self.ask.tube[0]) * 1.2,
            None => false,
        }
    }

    pub(crate) fn hit(&self, p: Pos2) -> bool {
        if !self.here() {
            return false;
        }
        let d = p - self.at;
        if self.ask.kind != Kind::Tube {
            return d.x.hypot(d.y * 0.85) < self.size() * 0.4 * self.ask.puff;
        }
        let [len, _, r, bend] = self.ask.tube;
        let way = Vec2::angled(self.ask.lean + bend / 2.);
        (d - way * d.dot(way).clamp(0., len)).length() < r * 1.5 + bend.abs() * len * 0.06
    }

    pub(crate) fn look(&self, v: &View, time: f32) -> Option<Look> {
        if self.grown < 0.01 || self.popped {
            return None;
        }
        let (b, w, g) = (&self.ask, !v.still as u8 as f32, self.grown);
        let tube = b.kind == Kind::Tube;
        let lag = self.lag / v.u;
        let tilt = |swing: f32, rate: f32, far: f32| w * (time * rate + self.seed * far).sin() * swing;
        let rot = turn(
            tilt(if tube { 0. } else { 0.1 }, 0.7, 6.) + (lag.y * 0.12).clamp(-0.4, 0.4),
            tilt(if tube { 0.02 } else { 0.2 }, 0.55, 9.) + (lag.x * 0.2).clamp(-0.5, 0.5),
            b.lean + self.lean.0 + (lag.x * 0.16).clamp(-0.4, 0.4),
        );
        let [len, r0, r1, bend] = b.tube;
        let len = if self.on_finger() { len } else { len * (0.3 + 0.7 * g).min(1.) };
        Some(Look {
            kind: b.kind,
            at: self.at,
            size: self.size() * g * b.puff,
            tube: [len, r0 * g, r1 * g, bend],
            rot,
            squash: self.squash.0,
            foil: b.foil.colors(),
            drop: if tube { r1 } else { self.size() * 0.15 } * if b.sits.is_some() { 0.5 } else { 0.9 },
        })
    }

    /// Bursts, and returns its scraps.
    pub(crate) fn pop(&mut self, v: &View) -> Vec<Scrap> {
        self.popped = true;
        let (s, c) = (self.size(), self.ask.foil.colors()[1]);
        (0..22)
            .map(|i| {
                let i_ = i as f32;
                let (a, speed) = (i_ / 22. * std::f32::consts::TAU + self.seed, v.u * (0.5 + (i_ * 0.618).fract() * 1.1));
                Scrap {
                    at: self.at + vec2(a.cos() * s * 0.25, a.sin() * s * 0.3),
                    v: Vec2::angled(a) * speed - vec2(0., v.u * 0.2),
                    turn: a,
                    spin: if i % 2 == 1 { 9. } else { -9. },
                    long: s * (0.05 + 0.06 * (i_ * 0.37).fract()),
                    w: s * 0.018,
                    color: c,
                    t: 0.,
                }
            })
            .collect()
    }
}

/// A scrap of a popped balloon.
pub(crate) struct Scrap {
    pub at: Pos2,
    v: Vec2,
    pub turn: f32,
    spin: f32,
    pub long: f32,
    /// Half its width.
    pub w: f32,
    pub color: Color32,
    t: f32,
}

impl Scrap {
    pub(crate) fn step(&mut self, dt: f32, v: &View) -> bool {
        self.t += dt;
        self.v.y += 2.6 * v.u * dt;
        self.v.x *= 1. - dt * 1.2;
        self.at += self.v * dt;
        self.turn += self.spin * dt;
        self.t < 1.8 && self.at.y < v.h * 1.1
    }
}

fn turn(x: f32, y: f32, z: f32) -> [f32; 9] {
    let ((b, a), (d, c), (f, e)) = (x.sin_cos(), y.sin_cos(), z.sin_cos());
    [e * c, f * c, -d, e * d * b - f * a, f * d * b + e * a, c * b, e * d * a + f * b, f * d * a - e * b, c * a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;
    use crate::wrapped::shapes::gone;

    #[test]
    fn a_balloon_settles_where_it_was_asked_and_its_cover_below() {
        let v = View::test(1000., 700.);
        let hands = [0, 1, 2].map(|k| Hand::new(k, gone(Color32::RED, &v, pos2(0., 0.))));
        let mut b = Air::new(Ask { hangs: Some((0, 100., 40.)), ..Ask::new(Kind::Party, Foil::Red, pos2(500., 300.), 200.) }, 0, &v, &hands, false);
        for i in 0..1200 {
            b.step(0.006, i as f32 * 0.006, &v, &hands);
        }
        assert!((b.at - pos2(500., 300.)).length() < 8. && (b.grown - 1.).abs() < 0.01, "{:?} {}", b.at, b.grown);
        let d = b.card - b.knot();
        assert!(d.y > 35. && d.length() < 41., "{d:?}");
        assert!(b.hit(pos2(500., 300.)) && !b.gone(&v));
        b.leave(&v);
        for i in 0..800 {
            b.step(0.006, i as f32 * 0.006, &v, &hands);
        }
        assert!(b.gone(&v));
    }
}
