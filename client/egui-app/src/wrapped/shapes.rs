//! The flat shapes: three of them, always the same three, regrown into every page.
//!
//! One is a bent edge: where it sits, which way it points, how curved it is, and where along it each finger grows. Morphing
//! those numbers, not the outline, is what keeps a half-way one in one piece.

use super::View;
use eframe::egui::{epaint::Vertex, pos2, vec2, Color32, Mesh, Pos2, Vec2};
use std::f32::consts::{PI, TAU};

/// The most fingers one has; fewer leave the slots between them empty.
pub(crate) const M: usize = 31;
const K0: usize = 11;
const NT: usize = K0 + M + 1;
const LEN: usize = NT + M * 3;
type Row = [f32; LEN];

/// A shape as a page asks for it. `id` is the slot each finger has.
#[derive(Clone)]
pub(crate) struct Form {
    a: Row,
    pub id: Vec<usize>,
}

struct Finger {
    /// Where its share of the edge starts and ends, where it stands on it, its length and half width.
    a: f32,
    b: f32,
    t: f32,
    l: f32,
    w: f32,
}

/// The slot finger `j` of `n` has.
fn seat(j: usize, n: usize) -> usize {
    ((j as f32 + 0.5) * M as f32 / n as f32 - 0.5).round() as usize
}

fn pack(col: Color32, at: Pos2, am: f32, k: f32, arm: [f32; 4], fs: &[Finger]) -> Form {
    let (mut a, n) = ([0.; LEN], fs.len());
    let id: Vec<usize> = (0..n).map(|j| seat(j, n)).collect();
    a[..4].copy_from_slice(&[at.x, at.y, am, k]);
    a[4..8].copy_from_slice(&arm);
    for (i, c) in col.to_array().into_iter().take(3).enumerate() {
        a[8 + i] = c as f32;
    }
    let mut j = 0;
    for i in 0..=M {
        while j < n && i > id[j] {
            j += 1;
        }
        a[K0 + i] = if j < n { fs[j].a } else { fs[n - 1].b };
    }
    for i in 0..M {
        let f = id.iter().position(|&x| x == i).map_or([a[K0 + i], 0., 0.], |f| [fs[f].t, fs[f].l, fs[f].w]);
        a[NT + 3 * i..NT + 3 * i + 3].copy_from_slice(&f);
    }
    Form { a, id }
}

/// Fingers around a disc of radius `r0`, out to the radii `ls`, `w` half as wide as each.
pub(crate) fn fan(col: Color32, c: Pos2, r0: f32, ls: &[f32], w: &[f32]) -> Form {
    wedge(col, c, r0, ls, w, -90., 360.)
}

/// `fan` from the angle `a0` on, over `span` degrees only.
pub(crate) fn wedge(col: Color32, c: Pos2, r0: f32, ls: &[f32], w: &[f32], a0: f32, span: f32) -> Form {
    let n = ls.len() as f32;
    let (d, am, half) = ((span / n).to_radians(), (a0 + span / 2.).to_radians(), n / 2.);
    let wide = |i: usize| w[i.min(w.len() - 1)];
    let mut fs: Vec<Finger> = ls
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let i_ = i as f32;
            Finger { a: (i_ - half) * d * r0, b: (i_ + 1. - half) * d * r0, t: (i_ + 0.5 - half) * d * r0, l: (l - r0).max(0.), w: wide(i) }
        })
        .collect();
    if span < 360. {
        let e = (d / 2.).min((wide(0) * 1.25 / r0).min(1.).asin()) * r0;
        fs[0].a = fs[0].t - e;
        let z = fs.len() - 1;
        fs[z].b = fs[z].t + e;
    }
    let arm = if span < 360. { [-r0, 0., -r0, 0.] } else { [-2. * r0, 0., -2. * r0, 0.] };
    pack(col, c + Vec2::angled(am) * r0, am, 1. / r0, arm, &fs)
}

/// A `fan` of `n` fingers, every other one shorter.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sun(col: Color32, c: Pos2, r0: f32, n: usize, long: f32, short: f32, w: f32, a0: f32) -> Form {
    let ls: Vec<f32> = (0..n).map(|i| if i % 2 == 1 { short } else { long }).collect();
    wedge(col, c, r0, &ls, &[w], a0, 360.)
}

/// Fingers side by side from a straight edge that starts at `at`, pointing `ang` degrees.
pub(crate) fn comb(col: Color32, at: Pos2, ang: f32, pitch: f32, ls: &[f32], w: f32) -> Form {
    let (am, h) = (ang.to_radians(), ls.len() as f32 * pitch / 2.);
    let fs: Vec<Finger> = ls
        .iter()
        .enumerate()
        .map(|(i, &l)| Finger { a: i as f32 * pitch - h, b: (i + 1) as f32 * pitch - h, t: (i as f32 + 0.5) * pitch - h, l, w })
        .collect();
    pack(col, at + vec2(-am.sin(), am.cos()) * h, am, 1e-6, [-500., h, -500., -h], &fs)
}

/// Nowhere to be seen, and small, at `at`.
pub(crate) fn gone(col: Color32, v: &View, at: Pos2) -> Form {
    wedge(col, at, v.u * 0.02, &[v.u * 0.03; 5], &[1.], -90., 360.)
}

/// A damped spring from 0 to 1, `t` seconds in.
pub(crate) fn spring(t: f32, z: f32, w: f32) -> f32 {
    if t <= 0. {
        return 0.;
    }
    let d = w * (1. - z * z).sqrt();
    1. - (-z * w * t).exp() * ((d * t).cos() + z * w / d * (d * t).sin())
}

/// Leaves from rest and settles without a bounce.
pub(crate) fn ease(x: f32) -> f32 {
    if x <= 0. { 0. } else { 1. - (1. + x) * (-x).exp() }
}

/// A finger as it is right now.
#[derive(Clone, Copy)]
pub(crate) struct Live {
    pub foot: Pos2,
    pub tip: Pos2,
    /// Half its width.
    pub w: f32,
    /// Its length with the music in it.
    pub len: f32,
}

pub(crate) struct Hand {
    /// Which of the three: they start one after another and each hears its own part of the music.
    k: usize,
    from: Row,
    to: Form,
    now: Row,
    was: Row,
    speed: Row,
    near: bool,
    /// Seconds the morph has run.
    t: f32,
    /// 0..=1, how hard its part of the music is hitting.
    pub swell: f32,
}

impl Hand {
    pub(crate) fn new(k: usize, to: Form) -> Hand {
        Hand { k, from: to.a, now: to.a, was: to.a, to, speed: [0.; LEN], near: false, t: 9., swell: 0. }
    }

    pub(crate) fn k(&self) -> usize {
        self.k
    }

    /// Starts towards `to`. A morph cut short hands its speed to the next; a nudge on the same page (`near`) goes straight there.
    pub(crate) fn regrow(&mut self, to: Form, v: &View, dt: f32, near: bool) {
        for n in 0..LEN {
            self.speed[n] = ((self.now[n] - self.was[n]) / dt.max(1e-3)).clamp(-v.u * 4., v.u * 4.);
        }
        (self.from, self.was, self.to, self.near, self.t) = (self.now, self.now, to, near, 0.);
    }

    pub(crate) fn step(&mut self, dt: f32, still: bool) {
        self.t += dt;
        self.was = self.now;
        let (t, k, a, b) = (self.t, self.k as f32, &self.from, &self.to.a);
        let push = if still { 0. } else { t * (-t * 7.).exp() };
        let g = if still { 1. } else { spring(t - k * 0.06, 0.86, 5.6) };
        let o = &mut self.now;
        let mix = |n: usize, s: f32| a[n] + (b[n] - a[n]) * s;
        for n in 0..K0 {
            o[n] = mix(n, if n > 7 { g.clamp(0., 1.) } else { g });
        }
        let d = (b[2] - a[2] + PI).rem_euclid(TAU) - PI;
        o[2] = a[2] + d * g;
        o[0] += self.speed[0] * push;
        o[1] += self.speed[1] * push;
        for i in K0..=K0 + M {
            o[i] = mix(i, g);
        }
        // Between two discs it is the radius that changes evenly, not the curve.
        if a[3] > 1e-4 && b[3] > 1e-4 {
            o[3] = 1. / (1. / a[3] + (1. / b[3] - 1. / a[3]) * g).max(1e-3);
        }
        o[3] = o[3].min(TAU / (o[K0 + M] - o[K0]).max(1e-3));
        // Fingers pull in on the way out, then shoot up again one after another.
        for i in 0..M {
            let (n, i_) = (NT + 3 * i, i as f32);
            let p = if still { 1. } else if self.near { spring(t - i_ * 0.005, 0.55, 9.) } else { spring(t - 0.22 - i_ * 0.012 - k * 0.07, 0.66, 7.) };
            let q = if still { 0. } else if self.near { 1. - p } else { 1. - ease(t * 9.) };
            o[n] = mix(n, g);
            o[n + 1] = (a[n + 1] * q + b[n + 1] * p + self.speed[n + 1] * push).max(0.);
            o[n + 2] = mix(n + 2, g.min(1.)).max(0.);
        }
    }

    /// The point `s` along the edge and `l` out from it.
    fn loc(&self, s: f32, l: f32) -> Pos2 {
        let o = &self.now;
        let (k, q) = (o[3], o[3] * s);
        let (sin, cos) = o[2].sin_cos();
        let (f, g) = if k.abs() < 1e-5 { (-k * s * s / 2., s) } else { ((q.cos() - 1.) / k, q.sin() / k) };
        let (u, v) = (f + l * q.cos(), g + l * q.sin());
        pos2(o[0] + cos * u - sin * v, o[1] + sin * u + cos * v)
    }

    fn slot(&self, v: &View, i: usize, time: f32) -> Live {
        let n = NT + 3 * i;
        let [t, l, w] = [0, 1, 2].map(|j| self.now[n + j]);
        let (foot, mut tip) = (self.loc(t, 0.), self.loc(t, l));
        if !v.still {
            let s = (time * 0.9 + i as f32 * 1.9 + self.k as f32 * 2.).sin() * 0.007 * (v.u * 0.45 / (l + 1.)).min(1.);
            let d = tip - foot;
            tip += vec2(-d.y, d.x) * s;
        }
        let long = (tip - foot).length();
        let reach = (self.swell * v.u * 0.018).min(long * 0.12) * if i % 2 == 1 { 1. } else { 0.55 };
        Live { foot, tip, w: w * (1. + self.swell * 0.1), len: long + reach }
    }

    /// Finger `f` of the page's own count.
    pub(crate) fn finger(&self, v: &View, f: usize, time: f32) -> Live {
        self.slot(v, self.to.id.get(f).copied().unwrap_or(0), time)
    }

    /// Finger `f` of `n`, whatever page it is on its way to.
    pub(crate) fn nth(&self, v: &View, f: usize, n: usize, time: f32) -> Live {
        self.slot(v, seat(f, n), time)
    }

    /// The whole shape as one mesh with soft edges, in window points.
    pub(crate) fn mesh(&self, v: &View, time: f32, pixel: f32) -> Mesh {
        let o = &self.now;
        let col = Color32::from_rgb(o[8] as u8, o[9] as u8, o[10] as u8);
        let mut m = Mesh::default();
        let (half, at) = (pixel / 2., |p: Pos2| v.to(p));
        let (sin, cos) = o[2].sin_cos();
        let arm = |i: usize| pos2(o[0] + cos * o[i] - sin * o[i + 1], o[1] + sin * o[i] + cos * o[i + 1]);
        let mut edge: Vec<Pos2> = (0..=M).map(|i| at(self.loc(o[K0 + i], 0.))).chain([at(arm(4)), at(arm(6))]).collect();
        edge.dedup_by(|a, b| (*a - *b).length_sq() < 0.01);
        // The body: nearly always round or a box, so a fan from its middle fills it.
        if edge.len() > 2 {
            let mid = edge.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / edge.len() as f32;
            let c = m.vertices.len() as u32;
            m.colored_vertex(mid.to_pos2(), col);
            let n = edge.len() as u32;
            rim(&mut m, &edge, true, half, col);
            for i in 0..n {
                m.add_triangle(c, c + 1 + i * 2, c + 1 + (i + 1) % n * 2);
            }
        }
        let mut side = Vec::with_capacity(40);
        for i in 0..M {
            let f = self.slot(v, i, time);
            let long = (f.tip - f.foot).length();
            if f.w < 0.1 || long < 0.3 {
                continue;
            }
            let (d, l) = ((f.tip - f.foot) / long, f.len);
            let r = f.w.min(l * 0.6);
            let n = vec2(-d.y, d.x);
            let [a, b] = [i, i + 1].map(|j| self.loc(o[K0 + j], 0.) - f.foot);
            side.clear();
            // Out of the edge in a curve, up, and round at the end: the left side, then the right one back down.
            let q = |s: f32, w: f32| vec2(s, w);
            let up = |foot: Vec2, sign: f32| {
                let w = foot.dot(n) * sign;
                [q(foot.dot(d), w), q(0., (w * 0.55).max(r * 1.02)), q(l * 0.35, r * 1.25), q(l - r, r)]
            };
            let (left, right) = (up(a, -1.), up(b, 1.));
            let cap = [q(l - r, r), q(l + r * 0.33, r), q(l + r * 0.33, -r), q(l - r, -r)];
            const UP: usize = 9;
            const CAP: usize = 7;
            let put = |p: Vec2, sign: f32| at(f.foot + d * p.x + n * p.y * sign);
            // Its foot reaches a little under the edge, or a hairline shows between the two.
            side.push(at(f.foot + a - d * 1.5));
            side.extend((0..=UP).map(|j| put(bez(left, j as f32 / UP as f32), -1.)));
            side.extend((1..=CAP * 2 - 1).map(|j| put(bez(cap, j as f32 / (CAP * 2) as f32), -1.)));
            side.extend((0..=UP).rev().map(|j| put(bez(right, j as f32 / UP as f32), 1.)));
            side.push(at(f.foot + b - d * 1.5));
            let (from, n) = (m.vertices.len() as u32, side.len() as u32);
            rim(&mut m, &side, false, half, col);
            for j in 0..n / 2 - 1 {
                let [a, b, c, e] = [j, j + 1, n - 1 - j, n - 2 - j].map(|x| from + x * 2);
                m.add_triangle(a, b, c);
                m.add_triangle(b, e, c);
            }
            if n % 2 == 1 {
                let j = n / 2;
                m.add_triangle(from + (j - 1) * 2, from + j * 2, from + (j + 1) * 2);
            }
        }
        m
    }
}

fn bez([a, b, c, d]: [Vec2; 4], t: f32) -> Vec2 {
    let s = 1. - t;
    a * (s * s * s) + b * (3. * s * s * t) + c * (3. * s * t * t) + d * (t * t * t)
}

/// Two corners per point of `line`, half a pixel inside it and out, and the soft band between them. Runs clockwise or not at
/// all to its liking: which side is out is told by the turn of the whole line.
fn rim(m: &mut Mesh, line: &[Pos2], closed: bool, half: f32, col: Color32) {
    let (n, from) = (line.len(), m.vertices.len() as u32);
    let turn: f32 = (0..n).map(|i| { let (a, b) = (line[i], line[(i + 1) % n]); a.x * b.y - b.x * a.y }).sum();
    let out = if turn > 0. { 1. } else { -1. };
    let step = |i: usize, j: usize| (line[j] - line[i]).normalized();
    for i in 0..n {
        let (i0, i1) = if closed { ((i + n - 1) % n, (i + 1) % n) } else { (i.saturating_sub(1), (i + 1).min(n - 1)) };
        let d = (step(i0, i) + step(i, i1)).normalized();
        let w = vec2(d.y, -d.x) * out * half;
        for (p, c) in [(line[i] - w, col), (line[i] + w, Color32::TRANSPARENT)] {
            m.vertices.push(Vertex { pos: p, uv: eframe::egui::epaint::WHITE_UV, color: c });
        }
        if closed || i + 1 < n {
            let (a, b) = (from + i as u32 * 2, from + ((i + 1) % n) as u32 * 2);
            m.add_triangle(a, a + 1, b);
            m.add_triangle(b, a + 1, b + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing may jump on the way from any shape to any other, whenever it is sent there.
    #[test]
    fn a_morph_has_no_jumps() {
        let v = View::test(1000., 700.);
        let c = pos2(500., 350.);
        let all = || {
            vec![
                fan(Color32::RED, c, 100., &[150., 300., 200., 260.], &[9.]),
                comb(Color32::GREEN, pos2(50., 720.), -90., 90., &[200., 300., 120., 400., 80., 90., 200.], 30.),
                sun(Color32::BLUE, pos2(900., 600.), 200., 31, 300., 280., 12., -78.),
                wedge(Color32::RED, c, 110., &[200., 220., 210.], &[9.], -67., 45.),
                gone(Color32::GREEN, &v, pos2(500., 800.)),
            ]
        };
        const DT: f32 = 1. / 2000.;
        for (i, a) in all().into_iter().enumerate() {
            for (j, b) in all().into_iter().enumerate().filter(|(j, _)| *j != i) {
                let mut h = Hand::new(1, a.clone());
                let mut was: Option<Vec<Pos2>> = None;
                for n in 0..5000 {
                    // A second page comes while the first is still on its way.
                    if n == 0 || n == 700 {
                        h.regrow(if n == 0 { b.clone() } else { a.clone() }, &v, DT, false);
                    }
                    h.step(DT, false);
                    let now: Vec<Pos2> = (0..M).flat_map(|k| { let l = h.slot(&v, k, 0.); [l.foot, l.tip] }).collect();
                    if let Some(was) = was.replace(now.clone()) {
                        let far = was.iter().zip(&now).map(|(a, b)| (*a - *b).length()).fold(0., f32::max);
                        assert!(far < 12., "{i} to {j}: {far} at {n}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_morph_ends_where_it_was_sent() {
        let v = View::test(1000., 700.);
        let start = comb(Color32::RED, pos2(0., 700.), -90., 100., &[300.; 7], 20.);
        let end = fan(Color32::BLUE, pos2(500., 350.), 90., &[200.; 24], &[8.]);
        let mut h = Hand::new(1, start);
        h.regrow(end.clone(), &v, 0.016, false);
        for _ in 0..400 {
            h.step(0.016, false);
            let m = h.mesh(&v, 0., 1.);
            assert!(m.vertices.iter().all(|v| v.pos.is_finite()) && m.is_valid());
        }
        for i in 0..24 {
            let f = h.finger(&v, i, 0.);
            let c = pos2(500., 350.);
            assert!(((f.foot - c).length() - 90.).abs() < 1. && ((f.tip - c).length() - 200.).abs() < 1.5, "{i}: {:?} {:?}", f.foot, f.tip);
        }
        assert_eq!(h.now[8..11], [0., 0., 255.].map(|c: f32| c.min(Color32::BLUE.b() as f32))[..]);
    }
}
