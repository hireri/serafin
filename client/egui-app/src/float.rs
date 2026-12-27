//! Mini player: a record sleeve in a small window of its own, run by `main` in place of the full window (palette → "Open mini
//! player"), so playback and the tray carry on as when the window is hidden. The cover is the sleeve, the disc slides out of it,
//! the tonearm is the progress bar and the title scrolls on a dot-matrix display. Design: design/mini-player-sleeve.html.
//! Wayland compositors ignore always-on-top: match the app id `serafin-mini` in a window rule instead.

use crate::app::App;
use crate::gfx::*;
use crate::theme::oklch;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Key, Mesh, Modifiers, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, ViewportCommand};
use std::{cell::Cell, rc::Rc};

const W: f32 = 396.;
const H: f32 = 182.;
const H_OPEN: f32 = 392.;
const SHADE: Vec2 = vec2(316., 64.);

pub fn viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("Serafin mini player")
        .with_app_id("serafin-mini")
        .with_inner_size([W, H])
        .with_min_inner_size([W, H])
        .with_max_inner_size([W, H])
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
}

// ---------- palette ----------

const CREAM: Color32 = Color32::from_rgb(0xec, 0xe5, 0xd3);
const INK: Color32 = Color32::from_rgb(0x23, 0x1f, 0x18);
const FAINT: Color32 = Color32::from_rgb(0x85, 0x7d, 0x69);
const KEY: Color32 = Color32::from_rgb(0xea, 0xe4, 0xd4);
const KEY_EDGE: Color32 = Color32::from_rgb(0x9d, 0x96, 0x86);
const KEY_INK: Color32 = Color32::from_rgb(0x2a, 0x26, 0x20);
const TEXT: Color32 = Color32::from_rgb(0xec, 0xe8, 0xdf);

// ---------- tonearm geometry (window points) ----------

const PIVOT: Pos2 = pos2(220., 38.);
const CENTRE: Pos2 = pos2(144., 97.);
const ARM: f32 = 78.;
const R_OUT: f32 = 56.;
const R_IN: f32 = 25.;
const REST: f32 = -2.;

fn needle(th: f32) -> Pos2 {
    let a = th.to_radians();
    pos2(PIVOT.x - ARM * a.sin(), PIVOT.y + ARM * a.cos())
}

/// The arm angle (degrees) that puts the needle on the groove at radius `r`.
fn groove_angle(r: f32) -> f32 {
    let (mut lo, mut hi) = (0f32, 80f32);
    for _ in 0..40 {
        let m = (lo + hi) / 2.;
        if needle(m).distance(CENTRE) > r { lo = m } else { hi = m }
    }
    (lo + hi) / 2.
}

// ---------- dot-matrix display ----------

const COLS: usize = 47;
const ROWS: usize = 19;
const PITCH: f32 = 3.;

/// 5x7 glyphs, one 5-bit row each.
const FONT: &[(char, [u8; 7])] = &[
    ('A', [14, 17, 17, 31, 17, 17, 17]), ('B', [30, 17, 17, 30, 17, 17, 30]), ('C', [14, 17, 16, 16, 16, 17, 14]), ('D', [28, 18, 17, 17, 17, 18, 28]),
    ('E', [31, 16, 16, 30, 16, 16, 31]), ('F', [31, 16, 16, 30, 16, 16, 16]), ('G', [14, 17, 16, 23, 17, 17, 15]), ('H', [17, 17, 17, 31, 17, 17, 17]),
    ('I', [14, 4, 4, 4, 4, 4, 14]), ('J', [7, 2, 2, 2, 2, 18, 12]), ('K', [17, 18, 20, 24, 20, 18, 17]), ('L', [16, 16, 16, 16, 16, 16, 31]),
    ('M', [17, 27, 21, 21, 17, 17, 17]), ('N', [17, 17, 25, 21, 19, 17, 17]), ('O', [14, 17, 17, 17, 17, 17, 14]), ('P', [30, 17, 17, 30, 16, 16, 16]),
    ('Q', [14, 17, 17, 17, 21, 18, 13]), ('R', [30, 17, 17, 30, 20, 18, 17]), ('S', [15, 16, 16, 14, 1, 1, 30]), ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('U', [17, 17, 17, 17, 17, 17, 14]), ('V', [17, 17, 17, 17, 17, 10, 4]), ('W', [17, 17, 17, 21, 21, 21, 10]), ('X', [17, 17, 10, 4, 10, 17, 17]),
    ('Y', [17, 17, 17, 10, 4, 4, 4]), ('Z', [31, 1, 2, 4, 8, 16, 31]),
    ('0', [14, 17, 19, 21, 25, 17, 14]), ('1', [4, 12, 4, 4, 4, 4, 14]), ('2', [14, 17, 1, 2, 4, 8, 31]), ('3', [31, 2, 4, 2, 1, 17, 14]),
    ('4', [2, 6, 10, 18, 31, 2, 2]), ('5', [31, 16, 30, 1, 1, 17, 14]), ('6', [6, 8, 16, 30, 17, 17, 14]), ('7', [31, 1, 2, 4, 8, 8, 8]),
    ('8', [14, 17, 17, 14, 17, 17, 14]), ('9', [14, 17, 17, 15, 1, 2, 12]),
    ('-', [0, 0, 0, 31, 0, 0, 0]), (':', [0, 12, 12, 0, 12, 12, 0]), ('.', [0, 0, 0, 0, 0, 12, 12]), (',', [0, 0, 0, 0, 12, 4, 8]),
    ('&', [12, 18, 20, 8, 21, 18, 13]), ('\'', [4, 4, 8, 0, 0, 0, 0]), ('!', [4, 4, 4, 4, 4, 0, 4]), ('?', [14, 17, 1, 2, 4, 0, 4]),
    ('+', [0, 4, 4, 31, 4, 4, 0]), (' ', [0; 7]),
];

const ICON_PLAY: [&str; 7] = ["X....", "XX...", "XXX..", "XXXX.", "XXX..", "XX...", "X...."];
const ICON_PAUSE: [&str; 7] = ["XX.XX"; 7];
const ICON_STAR: [&str; 7] = ["...X...", "...X...", "XXXXXXX", ".XXXXX.", "..XXX..", ".XX.XX.", ".X...X."];
const ICON_VOL: [&str; 7] = ["..X..", ".XX..", "XXX..", "XXX..", ".XX..", "..X..", "....."];

/// Upper-cases and drops accents; anything the font lacks shows as a gap.
fn norm(c: char) -> char {
    match c.to_ascii_uppercase() {
        'À'..='Å' | 'à'..='å' => 'A',
        'È'..='Ë' | 'è'..='ë' => 'E',
        'Ì'..='Ï' | 'ì'..='ï' => 'I',
        'Ò'..='Ö' | 'ò'..='ö' => 'O',
        'Ù'..='Ü' | 'ù'..='ü' => 'U',
        'Ç' | 'ç' => 'C',
        'Ñ' | 'ñ' => 'N',
        '‘' | '’' => '\'',
        '–' | '—' => '-',
        c => c,
    }
}

fn text_cols(s: &str) -> i32 {
    (s.chars().count() as i32 * 6 - 1).max(0)
}

struct Lit(Vec<f32>);

impl Lit {
    fn new() -> Self {
        Lit(vec![0.; COLS * ROWS])
    }

    fn set(&mut self, x: i32, y: i32, v: f32) {
        if (0..COLS as i32).contains(&x) && (0..ROWS as i32).contains(&y) {
            self.0[y as usize * COLS + x as usize] = v;
        }
    }

    fn text(&mut self, s: &str, x: i32, y: i32) {
        for (n, ch) in s.chars().enumerate() {
            let c = norm(ch);
            let Some((_, rows)) = FONT.iter().find(|(g, _)| *g == c) else { continue };
            for (j, row) in rows.iter().enumerate() {
                for b in 0..5 {
                    if row >> (4 - b) & 1 == 1 {
                        self.set(x + n as i32 * 6 + b, y + j as i32, 1.);
                    }
                }
            }
        }
    }

    fn bitmap(&mut self, bm: &[&str], x: i32, y: i32) {
        for (j, r) in bm.iter().enumerate() {
            for (i, ch) in r.chars().enumerate() {
                if ch == 'X' {
                    self.set(x + i as i32, y + j as i32, 1.);
                }
            }
        }
    }

    /// `s` at (x, y), scrolling left forever if it is wider than `room` columns.
    fn ticker(&mut self, s: &str, x: i32, y: i32, room: i32, t: f64) {
        let w = text_cols(s);
        if w <= room {
            return self.text(s, x, y);
        }
        let gap = 14;
        let off = -((t * 11.) as i32 % (w + gap));
        let mut tmp = Lit::new();
        tmp.text(s, off, y);
        tmp.text(s, off + w + gap, y);
        for r in 0..ROWS {
            for c in 0..room.max(0) as usize {
                if tmp.0[r * COLS + c] > 0. {
                    self.set(x + c as i32, r as i32, 1.);
                }
            }
        }
    }
}

// ---------- state ----------

#[derive(Clone, Copy, PartialEq)]
enum Sheet {
    Lyrics,
    Queue,
}

#[derive(Clone)]
struct Msg {
    text: String,
    icon: Option<&'static [&'static str; 7]>,
    bar: Option<f32>,
    from: f64,
    until: f64,
}

pub struct State {
    ang: f32,
    spin: f32,
    arm: f32,
    th_out: f32,
    th_in: f32,
    drag: Option<f32>,
    sheet: Option<Sheet>,
    shade: bool,
    rem: bool,
    pin: bool,
    zoom: f32,
    msg: Option<Msg>,
    lyr_y: f32,
    size: Option<Vec2>,
    tries: u32,
    last_try: f64,
    /// The window was just made; the first frame applies the size and zoom.
    fresh: bool,
}

impl State {
    pub fn new() -> Self {
        let (th_out, th_in) = (groove_angle(R_OUT), groove_angle(R_IN));
        State { ang: 0., spin: 0., arm: REST, th_out, th_in, drag: None, sheet: None, shade: false,
         rem: false, pin: on_top_supported(), zoom: 1., msg: None, lyr_y: 0., size: None, tries: 0, last_try: 0., fresh: true }
    }

    fn say(&mut self, now: f64, text: &str, icon: Option<&'static [&'static str; 7]>, bar: Option<f32>, secs: f64) {
        self.msg = Some(Msg { text: text.to_uppercase(), icon, bar, from: now, until: now + secs });
    }
}

/// Lends the long-lived `App` to the mini window (see `Carry` in main.rs). `show` is set when the full window is wanted.
pub struct Mini {
    pub app: crate::Shared,
    pub show: Rc<Cell<bool>>,
    st: State,
}

impl Mini {
    pub fn new(app: crate::Shared, show: Rc<Cell<bool>>) -> Self {
        Mini { app, show, st: State::new() }
    }
}

impl eframe::App for Mini {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(a) = self.app.borrow_mut().as_mut() {
            a.headless(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let Some(app) = &mut *self.app.borrow_mut() else { return };
        let ctx = ui.ctx().clone();
        let (expand, close) = draw(app, &mut self.st, ui);
        if expand || crate::tray::take_show() {
            self.show.set(true);
        }
        if expand || close || self.show.get() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

// ---------- drawing helpers ----------

fn grad(p: &Painter, r: Rect, [tl, tr, br, bl]: [Color32; 4]) {
    let mut m = Mesh::default();
    for (pos, c) in [(r.left_top(), tl), (r.right_top(), tr), (r.right_bottom(), br), (r.left_bottom(), bl)] {
        m.colored_vertex(pos, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

fn rot(v: Vec2, deg: f32) -> Vec2 {
    let (s, c) = deg.to_radians().sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

fn poly(p: &Painter, pts: [Pos2; 4], c: Color32) {
    p.add(Shape::convex_polygon(pts.to_vec(), c, Stroke::NONE));
}

/// A rectangle running `from..to` along `dir` (unit), `half` wide each side.
fn bar(p: &Painter, o: Pos2, dir: Vec2, from: f32, to: f32, half: f32, c: Color32) {
    let n = vec2(-dir.y, dir.x) * half;
    poly(p, [o + dir * from - n, o + dir * to - n, o + dir * to + n, o + dir * from + n], c);
}

/// Wayland has no protocol for always-on-top: there a window rule on the app id `serafin-mini` does it.
fn on_top_supported() -> bool {
    !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()))
}

/// The vinyl: grooves, track gaps, the label and a scratch turn with `ang`; the light on it stays put.
fn disc(p: &Painter, c: Pos2, r: f32, ang: f32, hue: f32) {
    let s = r / 64.;
    p.circle_filled(c + vec2(0., 3. * s), r, Color32::from_black_alpha(90));
    p.circle_filled(c, r, Color32::from_rgb(0x0e, 0x0e, 0x10));
    let mut k = 26.;
    while k < 61. {
        p.circle_stroke(c, k * s, Stroke::new(1. * s.max(0.6), Color32::from_rgb(0x1a, 0x1a, 0x1d)));
        k += 2.2;
    }
    for g in [54., 47., 40.] {
        p.circle_stroke(c, g * s, Stroke::new(2. * s.max(0.5), Color32::from_rgb(0x05, 0x05, 0x06)));
    }
    p.circle_stroke(c, 57. * s, Stroke::new(1., Color32::from_white_alpha(14)));
    p.circle_stroke(c, r, Stroke::new(1., Color32::BLACK));
    let at = |v: Vec2| c + rot(v * s, ang);
    // scratch
    let pts: Vec<Pos2> = (-20..=20).step_by(5).map(|d| at(rot(vec2(-33., 0.), d as f32))).collect();
    p.add(Shape::line(pts, Stroke::new(1., Color32::from_white_alpha(56))));
    // label
    p.circle_filled(c, 23. * s, oklch(0.7, 0.15, hue));
    for i in 0..20 {
        let a = i as f32 * 18.;
        p.line_segment([at(rot(vec2(18., 0.), a)), at(rot(vec2(18., 0.), a + 9.))], Stroke::new(1., Color32::from_black_alpha(70)));
    }
    for (a, b) in [(vec2(-12., -10.), vec2(3., -10.)), (vec2(-12., -5.), vec2(8., -5.)), (vec2(2., 10.), vec2(12., 10.))] {
        p.line_segment([at(a), at(b)], Stroke::new(2. * s.max(0.6), Color32::from_black_alpha(100)));
    }
    p.circle_filled(c, 3. * s.max(0.7), Color32::from_rgb(0x1c, 0x1d, 0x21));
    // sheen: two fixed wedges of light, conic angle measured clockwise from the top
    for (from, to, peak, alpha) in [(83f32, 126f32, 110f32, 26f32), (263., 306., 285., 18.)] {
        let steps = 22;
        let mut m = Mesh::default();
        for i in 0..steps {
            let (a0, a1) = (from + (to - from) * i as f32 / steps as f32, from + (to - from) * (i + 1) as f32 / steps as f32);
            let mid = (a0 + a1) / 2.;
            let k = 1. - ((mid - peak).abs() / ((to - from) / 2.)).min(1.);
            let col = Color32::from_white_alpha((alpha * k) as u8);
            let pt = |a: f32| c + vec2(a.to_radians().sin(), -a.to_radians().cos()) * r * 0.985;
            let n = m.vertices.len() as u32;
            for q in [c, pt(a0), pt(a1)] {
                m.colored_vertex(q, col);
            }
            m.add_triangle(n, n + 1, n + 2);
        }
        p.add(m);
    }
}

/// The tonearm at angle `th`; drawn once as a shadow (offset by how far it is lifted) and once for real.
fn tonearm(p: &Painter, org: Vec2, th: f32, lift: f32, hue: f32) {
    let d = vec2(-th.to_radians().sin(), th.to_radians().cos());
    let d2 = rot(d, -8.);
    let shade = |p: &Painter, o: Vec2, shadow: bool| {
        let col = |c: Color32| if shadow { Color32::from_black_alpha(((70. - 25. * lift).max(30.)) as u8) } else { c };
        let o = PIVOT + org + o;
        bar(p, o, d, -4., -20., 5., col(Color32::from_rgb(0x3a, 0x36, 0x2e)));
        bar(p, o, d, 0., ARM - 6., 1.6, col(Color32::from_rgb(0xd9, 0xd3, 0xc4)));
        let e = o + d * (ARM - 6.);
        bar(p, e, d2, -2., 11., 5.5, col(Color32::from_rgb(0x2b, 0x28, 0x22)));
        bar(p, e, d2, 8., 13., 3.5, col(oklch(0.72, 0.15, hue)));
    };
    shade(p, vec2(1. + 4. * lift, 2. + 6. * lift), true);
    shade(p, Vec2::ZERO, false);
    let (pv, n) = (PIVOT + org, vec2(d.y, -d.x));
    p.line_segment([pv - n * 0.8, pv - n * 0.8 + d * (ARM - 6.)], Stroke::new(1., Color32::from_white_alpha(120)));
    p.circle_filled(pv, 8., Color32::from_rgb(0x2b, 0x28, 0x22));
    p.circle_filled(pv, 4.6, Color32::from_rgb(0x8d, 0x87, 0x79));
    p.circle_filled(pv + vec2(-1., -1.), 1.6, Color32::from_rgb(0xd8, 0xd2, 0xc4));
}

/// The soft shadow a pin casts on the leather.
fn shade_pin(p: &Painter, c: Pos2) {
    for (r, a) in [(12., 26u8), (10.5, 34), (9., 44)] {
        p.circle_filled(c + vec2(1., 2.5), r, Color32::from_black_alpha(a));
    }
}

/// The outline of `r` with rounded corners, clockwise from the top-left, closed (last point = first).
fn rounded_path(r: Rect, radius: f32) -> Vec<Pos2> {
    let mut v = Vec::new();
    for (c, a0) in [(r.left_top() + vec2(radius, radius), 180f32), (r.right_top() + vec2(-radius, radius), 270.), (r.right_bottom() + vec2(-radius, -radius), 0.), (r.left_bottom() + vec2(radius, -radius), 90.)] {
        for i in 0..=6 {
            let a = (a0 + 15. * i as f32).to_radians();
            v.push(c + vec2(a.cos(), a.sin()) * radius);
        }
    }
    v.push(v[0]);
    v
}

/// A tileable pebbled-leather relief as dark creases and faint highlights (alpha only), made once.
fn leather(ctx: &egui::Context) -> egui::TextureId {
    let id = egui::Id::unique("mini-leather");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t.id();
    }
    const N: usize = 160;
    const CELLS: i32 = 14;
    let hash = |x: i32, y: i32, k: u32| -> f32 {
        let mut v = (x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ k.wrapping_mul(2246822519);
        v = (v ^ (v >> 13)).wrapping_mul(1274126177);
        ((v ^ (v >> 16)) & 0xffff) as f32 / 65535.
    };
    let cell = N as f32 / CELLS as f32;
    let mut pixels = vec![Color32::TRANSPARENT; N * N];
    for y in 0..N {
        for x in 0..N {
            let (cx, cy) = ((x as f32 / cell) as i32, (y as f32 / cell) as i32);
            let (mut f1, mut f2) = (f32::MAX, f32::MAX);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (gx, gy) = ((cx + dx).rem_euclid(CELLS), (cy + dy).rem_euclid(CELLS));
                    let (fx, fy) = ((cx + dx) as f32 + hash(gx, gy, 1), (cy + dy) as f32 + hash(gx, gy, 2));
                    let d = ((fx * cell - x as f32).powi(2) + (fy * cell - y as f32).powi(2)).sqrt();
                    if d < f1 {
                        f2 = f1;
                        f1 = d;
                    } else if d < f2 {
                        f2 = d;
                    }
                }
            }
            let crease = (1. - ((f2 - f1) / (cell * 0.35)).clamp(0., 1.)).powi(2) * 0.13;
            let dome = (1. - (f1 / (cell * 0.7)).clamp(0., 1.)) * 0.03;
            pixels[y * N + x] = if crease > dome { Color32::from_black_alpha((crease * 255.) as u8) } else { Color32::from_white_alpha((dome * 255.) as u8) };
        }
    }
    let opts = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR };
    let tex = ctx.load_texture("mini-leather", egui::ColorImage { size: [N, N], source_size: vec2(N as f32, N as f32), pixels }, opts);
    let tid = tex.id();
    ctx.data_mut(|d| d.insert_temp(id, tex));
    tid
}

/// The leather laid over the window's rounded shape; one texture tile covers 80 points.
fn leather_mesh(ctx: &egui::Context, win: Rect, radius: f32) -> Mesh {
    let pts = rounded_path(win, radius);
    let mut m = Mesh::with_texture(leather(ctx));
    let vertex = |pos: Pos2| egui::epaint::Vertex { pos, uv: pos2((pos.x - win.min.x) / 80., (pos.y - win.min.y) / 80.), color: Color32::WHITE };
    m.vertices.push(vertex(win.center()));
    m.vertices.extend(pts[..pts.len() - 1].iter().map(|q| vertex(*q)));
    let n = pts.len() as u32 - 1;
    for i in 0..n {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    m
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq()).clamp(0., 1.);
    p.distance(a + ab * t)
}

fn lcd(p: &Painter, rect: Rect, lit: &Lit, rows: usize, hue: f32) {
    p.rect_filled(rect, rad(6.), Color32::from_rgb(0x0b, 0x0c, 0x0e));
    p.rect_stroke(rect, rad(6.), Stroke::new(1., Color32::from_white_alpha(14)), StrokeKind::Inside);
    let o = rect.min + vec2(4. + 0., 4.5);
    let mut dim = Mesh::default();
    let h = 1.6;
    for r in 0..rows {
        for c in 0..COLS {
            let v = lit.0[r * COLS + c];
            let ctr = o + vec2(c as f32 * PITCH + 1.5, r as f32 * PITCH + 1.5);
            if v < 0.05 {
                let n = dim.vertices.len() as u32;
                for q in [ctr + vec2(-h / 2., -h / 2.), ctr + vec2(h / 2., -h / 2.), ctr + vec2(h / 2., h / 2.), ctr + vec2(-h / 2., h / 2.)] {
                    dim.colored_vertex(q, Color32::from_white_alpha(16));
                }
                dim.add_triangle(n, n + 1, n + 2);
                dim.add_triangle(n, n + 2, n + 3);
            }
        }
    }
    p.add(dim);
    let led = oklch(0.86, 0.16, hue);
    for r in 0..rows {
        for c in 0..COLS {
            let v = lit.0[r * COLS + c];
            if v >= 0.05 {
                p.circle_filled(o + vec2(c as f32 * PITCH + 1.5, r as f32 * PITCH + 1.5), 1.2, led.gamma_multiply(v.min(1.)));
            }
        }
    }
}

/// A cream plastic key. `down` holds it pressed in (a toggle that is on); returns whether it was clicked.
fn key(ui: &Ui, id: &str, rect: Rect, face: Color32, edge: Color32, down: bool, led: Option<Color32>, uri: &'static str, glyph: f32, ink: Color32) -> bool {
    let r = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    let pressed = down || r.is_pointer_button_down_on();
    let dy = if pressed { 2. } else { 0. };
    let p = ui.painter();
    shadow(p, rect.translate(vec2(0., 1.)), 8., 4, 6, 110);
    p.rect_filled(rect.translate(vec2(0., 3.)), rad(8.), edge);
    let face = if pressed { face.lerp_to_gamma(Color32::BLACK, 0.06) } else if r.hovered() { face.lerp_to_gamma(Color32::WHITE, 0.25) } else { face };
    let top = rect.translate(vec2(0., dy));
    p.rect_filled(top, rad(8.), face);
    p.line_segment([top.left_top() + vec2(6., 1.), top.right_top() + vec2(-6., 1.)], Stroke::new(1., Color32::from_white_alpha(120)));
    icon(ui, uri, top.center(), glyph, ink);
    if let Some(c) = led {
        p.circle_filled(top.right_top() + vec2(-6., 6.), 2., c);
    } else if uri == icon!("lyrf") || uri == icon!("quef") {
        p.circle_filled(top.right_top() + vec2(-6., 6.), 2., Color32::from_black_alpha(50));
    }
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r.clicked()
}

fn clock(secs: f32) -> String {
    let s = secs.max(0.) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------- the window ----------

/// Draws the mini player; returns (open the full window, close this one).
fn draw(app: &mut App, st: &mut State, ui: &mut Ui) -> (bool, bool) {
    let ctx = ui.ctx().clone();
    app.follow_track(&ctx);
    crate::gfx::trim_covers(&ctx);
    let (now, dt) = ctx.input(|i| (i.time, i.stable_dt.min(0.1)));
    let hue = app.t.hue;
    let (mut expand, mut close) = (false, false);

    // window size and scale
    // Resizes snap; a compositor that animates window size (Hyprland, niri) does so itself.
    let open = if st.sheet.is_some() { 1. } else { 0. };
    let want = if st.shade { SHADE } else { vec2(W, if st.sheet.is_some() { H_OPEN } else { H }) };
    // Some compositors (tiling ones) start the window at their own size; ask again until it is what we drew for.
    let actual = ui.max_rect().size();
    let off = (actual - want).abs().max_elem() > 1.5;
    if !off {
        st.tries = 0;
    }
    let retry = st.size == Some(want) && off && st.tries < 40 && now - st.last_try > 0.12;
    if retry {
        st.tries += 1;
        st.last_try = now;
    }
    if st.fresh || st.size != Some(want) || retry {
        if st.fresh {
            ctx.set_zoom_factor(st.zoom);
        }
        st.size = Some(want);
        st.fresh = false;
        for c in [ViewportCommand::MinInnerSize(want), ViewportCommand::MaxInnerSize(want), ViewportCommand::InnerSize(want)] {
            ctx.send_viewport_cmd(c);
        }
    }

    let full = ui.max_rect();
    let o = full.min;
    let at = |x: f32, y: f32| o + vec2(x, y);
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(at(x, y), vec2(w, h));
    let win = Rect::from_min_size(o, want);
    let p = ui.painter().clone();
    p.rect_filled(win, rad(16.), oklch(0.205, 0.02, hue));
    p.add(leather_mesh(&ctx, win, 16.));
    p.rect_stroke(win, rad(16.), Stroke::new(1., oklch(0.32, 0.025, hue)), StrokeKind::Inside);
    p.line_segment([win.left_top() + vec2(14., 1.5), win.right_top() + vec2(-14., 1.5)], Stroke::new(1., Color32::from_white_alpha(14)));
    // stitching: a dashed seam just inside the edge, each stitch with a little shadow in the leather
    let seam = rounded_path(win.shrink(5.5), 11.);
    let down: Vec<Pos2> = seam.iter().map(|q| *q + vec2(0., 1.)).collect();
    p.extend(Shape::dashed_line(&down, Stroke::new(1.3, Color32::from_black_alpha(70)), 4., 3.));
    p.extend(Shape::dashed_line(&seam, Stroke::new(1.2, oklch(0.55, 0.05, hue).gamma_multiply(0.38)), 4., 3.));

    // backdrop: window drag, double-click for the shade bar, right-click menu
    let bg = ui.interact(win, ui.scope_id().with("bg"), Sense::click_and_drag());

    // ---- state of the song ----
    let song = app.pl.song().map(|s| (s.title.clone(), s.artist_line().to_string(), s.thumbnail.clone()));
    let (title, artist, thumb) = song.clone().unwrap_or_else(|| ("Nothing playing".into(), String::new(), None));
    let dur = app.pl.dur();
    let playing = app.pl.playing;
    let shown_pos = st.drag.map_or(app.pl.pos, |th| ((th - st.th_out) / (st.th_in - st.th_out)).clamp(0., 1.) * dur);

    // ---- physics: platter spin-up and coast-down, the arm settling ----
    let target_spin = if playing { 200. } else { 0. };
    st.spin += (target_spin - st.spin) * (if target_spin > st.spin { 3.2 } else { 1.1 } * dt).min(1.);
    st.ang = (st.ang + st.spin * dt) % 360.;
    let want_arm = st.drag.unwrap_or(if playing && dur > 0. { st.th_out + (st.th_in - st.th_out) * (app.pl.pos / dur).clamp(0., 1.) } else { REST });
    if st.drag.is_none() {
        st.arm += (want_arm - st.arm) * (6. * dt).min(1.);
    } else {
        st.arm = want_arm;
    }
    let up = !playing || st.drag.is_some() || (st.arm - want_arm).abs() > 2.5;
    let lift = tween(&ctx, egui::Id::unique("mini-lift"), up as u8 as f32, 0.25, ease_out);

    // ---- strip: wordmark and window buttons ----
    if !st.shade {
        // The metal logo sits on the leather like a pin; the name is stamped in beside it, bright with a dark lip above.
        let lc = at(26., 19.);
        shade_pin(&p, lc);
        crate::logo3d::show(ui, lc, 22., 1., app.t.ax);
        let mut x = 44.;
        for ch in "SERAFIN".chars() {
            p.text(at(x, 18.), Align2::LEFT_CENTER, ch, egui::FontId::monospace(9.), Color32::from_black_alpha(210));
            let r = p.text(at(x, 19.), Align2::LEFT_CENTER, ch, egui::FontId::monospace(9.), TEXT.gamma_multiply(0.85));
            x += r.width() + 1.6;
        }
        let ic = TEXT.gamma_multiply(0.45);
        if on_top_supported() && glyph_button(ui, "mini-pin", at(302., 19.), 24., icon!("pin"), 14., if st.pin { oklch(0.86, 0.16, hue) } else { ic }).clicked() {
            st.pin = !st.pin;
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if st.pin { egui::viewport::WindowLevel::AlwaysOnTop } else { egui::viewport::WindowLevel::Normal }));
            st.say(now, if st.pin { "on top" } else { "off top" }, None, None, 1.3);
        }
        let sh = Rect::from_center_size(at(326., 19.), vec2(24., 22.));
        let r = ui.interact(sh, ui.scope_id().with("mini-shade"), Sense::click());
        let col = if r.hovered() { TEXT } else { ic };
        let c = sh.center();
        p.add(Shape::line(vec![c + vec2(-5., 2.5), c + vec2(0., -2.5), c + vec2(5., 2.5)], Stroke::new(1.8, col)));
        if r.clicked() {
            st.shade = true;
            st.sheet = None;
        }
        if glyph_button(ui, "mini-expand", at(350., 19.), 24., icon!("expand"), 14., ic).clicked() {
            expand = true;
        }
        if glyph_button(ui, "mini-close", at(374., 19.), 24., icon!("x"), 14., ic).clicked() {
            close = true;
        }
    }

    // ---- drawers: the lyric sheet and the record crate ----
    let drawer = Rect::from_min_max(at(12., 186.), at(W - 12., H_OPEN - 12.));
    if open > 0.001 && !st.shade {
        let clip = Rect::from_min_max(drawer.min, pos2(drawer.max.x, drawer.min.y + drawer.height() * open));
        let dp = p.with_clip_rect(clip);
        let live = open > 0.9;
        match st.sheet {
            Some(Sheet::Queue) => crate_view(app, ui, &dp, drawer, hue, live),
            _ => lyric_sheet(app, st, ui, &dp, drawer, hue, dt, shown_pos, live),
        }
        let (label, fill, ink) = if st.sheet == Some(Sheet::Queue) { ("UP NEXT", oklch(0.15, 0.02, hue), Color32::from_rgb(0xa5, 0x9f, 0x90)) } else { ("LYRICS", CREAM, INK) };
        let tab = rect(26., 170., 68., 16.);
        p.with_clip_rect(Rect::from_min_max(tab.min, pos2(tab.max.x, tab.max.y + 1.))).rect_filled(tab, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, fill.gamma_multiply(open));
        p.text(tab.center(), Align2::CENTER_CENTER, label, egui::FontId::monospace(9.), ink.gamma_multiply(open));
    }

    // ---- deck: disc, sleeve, display, keys ----
    let hover = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|h| rect(0., 26., 232., 144.).contains(h));
    let peek = tween(&ctx, egui::Id::unique("mini-peek"), (hover && !st.shade) as u8 as f32, 0.25, ease_out) * 8.;
    let (dc, dr) = if st.shade { (at(36., 32.), 24.) } else { (at(CENTRE.x + peek, CENTRE.y), 64.) };
    disc(&p, dc, dr, st.ang, hue);
    if !st.shade {
        let sl = rect(16., 29., 136., 136.);
        shadow(&p, sl, 4., 6, 14, 110);
        app.thumb(ui, thumb.as_deref(), sl, 4.);
        grad(&p, Rect::from_min_size(sl.min, vec2(7., sl.height())), [Color32::from_black_alpha(100), Color32::TRANSPARENT, Color32::TRANSPARENT, Color32::from_black_alpha(100)]);
        p.circle_stroke(sl.center(), 60.5, Stroke::new(3.5, Color32::from_white_alpha(14)));
        p.line_segment([sl.left_top() + vec2(4., 0.5), sl.right_top() + vec2(-4., 0.5)], Stroke::new(1., Color32::from_white_alpha(36)));
        p.rect_stroke(sl, rad(4.), Stroke::new(1., Color32::from_white_alpha(22)), StrokeKind::Inside);
    }

    // display
    let rows = if st.shade { 11 } else { ROWS };
    let lcd_rect = if st.shade { rect(70., 14., 150., 36.) } else { rect(232., 30., 150., 66.) };
    let mut lit = Lit::new();
    lit.ticker(&format!("{title} - {artist}"), 0, 1, COLS as i32, now);
    let msg = st.msg.clone().filter(|m| m.until > now);
    if !st.shade {
        match msg {
            Some(ref m) if m.bar.is_some() => {
                lit.bitmap(&ICON_VOL, 0, 11);
                let f = (m.bar.unwrap() * 36.).round() as i32;
                for i in 0..36 {
                    for j in 0..5 {
                        lit.set(9 + i, 12 + j, if i < f { 1. } else { 0.16 });
                    }
                }
            }
            Some(ref m) => {
                if let Some(ic) = m.icon {
                    lit.bitmap(ic, 0, 11);
                }
                let ox = if m.icon.is_some() { 10 } else { 0 };
                lit.ticker(&m.text, ox, 11, COLS as i32 - ox, now - m.from);
            }
            None => {
                lit.bitmap(if playing { &ICON_PLAY } else { &ICON_PAUSE }, 0, 11);
                let t = if st.rem { format!("-{}", clock(dur - shown_pos)) } else { clock(shown_pos) };
                lit.text(&t, 9, 11);
                if app.pl.liked {
                    lit.bitmap(&ICON_STAR, COLS as i32 - 7, 11);
                }
            }
        }
    }
    lcd(&p, lcd_rect, &lit, rows, hue);

    // keys
    let acc = oklch(0.8, 0.18, hue);
    let acc_edge = oklch(0.4, 0.13, hue);
    let acc_ink = oklch(0.16, 0.05, hue);
    let play_ic = if playing { icon!("pause") } else { icon!("play") };
    let play_rect = if st.shade { rect(230., 15., 40., 32.) } else { rect(284., 104., 46., 34.) };
    if key(ui, "play", play_rect, acc, acc_edge, false, None, play_ic, if st.shade { 16. } else { 18. }, acc_ink) {
        app.pl.toggle(&ctx);
    }
    if st.shade {
        let r = Rect::from_center_size(at(292., 32.), vec2(24., 22.));
        let h = ui.interact(r, ui.scope_id().with("mini-unroll"), Sense::click());
        let c = r.center();
        p.add(Shape::line(vec![c + vec2(-5., -2.5), c + vec2(0., 2.5), c + vec2(5., -2.5)], Stroke::new(1.8, if h.hovered() { TEXT } else { TEXT.gamma_multiply(0.45) })));
        if h.clicked() {
            st.shade = false;
        }
    } else {
        let (back, fwd) = (app.pl.neighbour(1.).is_some(), app.pl.neighbour(-1.).is_some());
        let ink = |on: bool| if on { KEY_INK } else { KEY_INK.gamma_multiply(0.35) };
        if key(ui, "prev", rect(232., 104., 46., 34.), KEY, KEY_EDGE, false, None, icon!("rw"), 15., ink(back)) && back {
            if app.pl.pos > 3. { app.pl.seek(0.) } else { app.pl.prev(&ctx) }
        }
        if key(ui, "next", rect(336., 104., 46., 34.), KEY, KEY_EDGE, false, None, icon!("ff"), 15., ink(fwd)) && fwd {
            app.pl.next(&ctx);
        }
        let lk = app.pl.liked;
        if key(ui, "like", rect(232., 144., 46., 24.), KEY, KEY_EDGE, false, lk.then(|| oklch(0.62, 0.2, hue)), if lk { icon!("starf") } else { icon!("star") }, 14., if lk { oklch(0.5, 0.18, hue) } else { KEY_INK }) {
            app.pl.set_like(&ctx);
            st.say(now, if app.pl.liked { "liked" } else { "unliked" }, Some(&ICON_STAR), None, 1.3);
        }
        let sheet = st.sheet;
        let on = |s: Sheet| sheet == Some(s);
        let led = |s: Sheet| on(s).then(|| oklch(0.62, 0.2, hue));
        if key(ui, "lyr", rect(284., 144., 46., 24.), KEY, KEY_EDGE, on(Sheet::Lyrics), led(Sheet::Lyrics), icon!("lyr"), 14., KEY_INK) {
            st.sheet = if on(Sheet::Lyrics) { None } else { Some(Sheet::Lyrics) };
        }
        if key(ui, "que", rect(336., 144., 46., 24.), KEY, KEY_EDGE, on(Sheet::Queue), led(Sheet::Queue), icon!("quef"), 14., KEY_INK) {
            st.sheet = if on(Sheet::Queue) { None } else { Some(Sheet::Queue) };
        }
    }

    // ---- tonearm: draggable; dropping the needle on the record plays ----
    if !st.shade {
        let tip = needle(st.arm);
        let pos = ctx.input(|i| i.pointer.interact_pos());
        let near = pos.is_some_and(|q| dist_to_segment(q, o + PIVOT.to_vec2(), o + tip.to_vec2()) < 12.);
        if near && st.drag.is_none() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if near && st.drag.is_none() && ctx.input(|i| i.pointer.primary_pressed()) {
            st.drag = Some(st.arm);
        }
        if let Some(th) = &mut st.drag {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if let Some(q) = pos {
                let v = q - (o + PIVOT.to_vec2());
                *th = (-v.x).atan2(v.y).to_degrees().clamp(REST, st.th_in);
            }
            if !ctx.input(|i| i.pointer.primary_down()) {
                let th = *th;
                st.drag = None;
                let f = (th - st.th_out) / (st.th_in - st.th_out);
                if f >= 0. {
                    app.pl.seek(f.min(1.) * dur);
                    if !app.pl.playing {
                        app.pl.toggle(&ctx);
                    }
                } else if app.pl.playing {
                    app.pl.toggle(&ctx);
                }
            }
        }
        tonearm(&p, o.to_vec2(), st.arm, lift, hue);
    }

    // ---- gestures ----
    let grabbing = st.drag.is_some();
    if bg.drag_started() && !grabbing {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if bg.double_clicked() {
        st.shade = !st.shade;
        st.sheet = None;
    }
    if ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Middle)) && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|h| win.contains(h)) {
        app.pl.set_like(&ctx);
        st.say(now, if app.pl.liked { "liked" } else { "unliked" }, Some(&ICON_STAR), None, 1.3);
    }
    let wheel = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
    if wheel != 0. {
        app.volume = (app.volume + wheel * 0.002).clamp(0., 1.);
        app.push_volume();
        st.say(now, "vol", None, Some(app.volume), 1.0);
    }
    let [space, right, left, lyr_key, que_key] = ctx.input_mut(|i| [Key::Space, Key::ArrowRight, Key::ArrowLeft, Key::L, Key::Q].map(|k| i.consume_key(Modifiers::NONE, k)));
    if space {
        app.pl.toggle(&ctx);
    }
    if right {
        app.pl.next(&ctx);
    }
    if left {
        app.pl.prev(&ctx);
    }
    if lyr_key {
        st.sheet = if st.sheet == Some(Sheet::Lyrics) { None } else { Some(Sheet::Lyrics) };
    }
    if que_key {
        st.sheet = if st.sheet == Some(Sheet::Queue) { None } else { Some(Sheet::Queue) };
    }
    bg.context_menu(|ui| {
        if on_top_supported() && ui.checkbox(&mut st.pin, "Always on top").changed() {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if st.pin { egui::viewport::WindowLevel::AlwaysOnTop } else { egui::viewport::WindowLevel::Normal }));
        }
        ui.horizontal(|ui| {
            ui.label("Size");
            for z in [1., 1.25, 1.5, 2.] {
                if ui.selectable_label(st.zoom == z, format!("{z}×")).clicked() {
                    st.zoom = z;
                    ctx.set_zoom_factor(z);
                }
            }
        });
        ui.separator();
        if ui.selectable_label(st.sheet == Some(Sheet::Lyrics), "Lyric sheet").clicked() {
            st.sheet = if st.sheet == Some(Sheet::Lyrics) { None } else { Some(Sheet::Lyrics) };
            ui.close();
        }
        if ui.selectable_label(st.sheet == Some(Sheet::Queue), "Record crate").clicked() {
            st.sheet = if st.sheet == Some(Sheet::Queue) { None } else { Some(Sheet::Queue) };
            ui.close();
        }
        if ui.selectable_label(st.shade, "Shade bar").clicked() {
            st.shade = !st.shade;
            st.sheet = None;
            ui.close();
        }
        ui.checkbox(&mut st.rem, "Show time remaining");
        ui.separator();
        if ui.button("Open main window").clicked() {
            expand = true;
            ui.close();
        }
        if ui.button("Close mini player").clicked() {
            close = true;
            ui.close();
        }
    });

    // ---- keep frames coming only while something moves ----
    if st.spin > 1. || playing || st.drag.is_some() || (st.arm - want_arm).abs() > 0.05 || msg.is_some() || open > 0.001 && open < 0.999 {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    (expand, close)
}

// ---------- drawers ----------

#[allow(clippy::too_many_arguments)]
fn lyric_sheet(app: &mut App, st: &mut State, ui: &Ui, p: &Painter, d: Rect, hue: f32, dt: f32, pos: f32, live: bool) {
    let ctx = ui.ctx().clone();
    p.rect_filled(d, rad(5.), CREAM);
    let (title, dur) = app.pl.song().map_or((String::new(), 0.), |s| (s.title.clone(), app.pl.dur()));
    trunc(p, d.min + vec2(18., 19.), d.width() - 90., &title, font_w(15., Weight::Semi), INK);
    p.text(pos2(d.max.x - 18., d.min.y + 19.), Align2::RIGHT_CENTER, clock(dur), egui::FontId::monospace(11.), FAINT);
    let area = Rect::from_min_max(d.min + vec2(0., 36.), pos2(d.max.x, d.max.y - 4.));
    let lp = p.with_clip_rect(area.intersect(p.clip_rect()));
    let mut seek = None;
    match app.pl.lyrics_now() {
        Err((msg, _)) => {
            p.text(area.center(), Align2::CENTER_CENTER, msg, font_w(15., Weight::Medium), FAINT);
        }
        Ok(l) => {
            let n = l.lines.len();
            let cur = if l.synced { (0..n).rfind(|&i| l.lines[i].0 <= pos).unwrap_or(0) } else { 0 };
            let target = if l.synced { 52. - cur as f32 * 36. } else { -(pos / dur.max(1.)).clamp(0., 1.) * (n as f32 * 36. - area.height()).max(0.) };
            st.lyr_y += (target - st.lyr_y) * (8. * dt).min(1.);
            for i in 0..n {
                let y = area.min.y + st.lyr_y + i as f32 * 36.;
                if y + 36. < area.min.y || y > area.max.y {
                    continue;
                }
                let row = Rect::from_min_size(pos2(d.min.x, y), vec2(d.width(), 36.)).intersect(area);
                let active = l.synced && i == cur;
                let k = tween(&ctx, ui.scope_id().with(("mini-lyr", i)), active as u8 as f32, 0.35, ease_out);
                let hov = live && l.synced && ui.interact(row, ui.scope_id().with(("mini-line", i)), Sense::click()).clicked_or(&mut seek, l.lines[i].0);
                let _ = hov;
                let size = 16. + 5. * k;
                let (cy, x) = (y + 18., d.min.x + 44.);
                let (text, room) = (&l.lines[i].1, d.max.x - 18. - x);
                let col = FAINT.lerp_to_gamma(INK, k);
                if i > 0 && !text.is_empty() {
                    lp.text(pos2(d.min.x + 34., cy), Align2::RIGHT_CENTER, format!("{i:02}"), egui::FontId::monospace(10.), col);
                }
                if active && !text.is_empty() {
                    let t0 = l.lines[i].0;
                    let t1 = l.lines.get(i + 1).map_or(dur, |l| l.0);
                    let prog = ((pos - t0) / ((t1 - t0) * 0.9).max(0.1)).clamp(0., 1.);
                    let tw = text_w(&lp, text, font_w(size, Weight::Semi)).min(room);
                    lp.rect_filled(Rect::from_min_max(pos2(x - 3., cy - size * 0.125), pos2(x - 3. + (tw + 6.) * prog, cy + size * 0.525)), rad(1.), oklch(0.85, 0.14, hue).gamma_multiply(0.95));
                }
                trunc(&lp, pos2(x, cy), room, text, font_w(size, if active { Weight::Semi } else { Weight::Medium }), col);
            }
            let clear = Color32::TRANSPARENT;
            grad(&lp, Rect::from_min_size(area.min, vec2(area.width(), 28.)), [CREAM, CREAM, clear, clear]);
            grad(&lp, Rect::from_min_max(pos2(area.min.x, area.max.y - 28.), area.max), [clear, clear, CREAM, CREAM]);
        }
    }
    if let Some(t) = seek {
        app.pl.seek(t);
    }
}

trait ClickedOr {
    fn clicked_or(self, slot: &mut Option<f32>, v: f32) -> bool;
}

impl ClickedOr for egui::Response {
    fn clicked_or(self, slot: &mut Option<f32>, v: f32) -> bool {
        if self.hovered() {
            self.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if self.clicked() {
            *slot = Some(v);
        }
        self.clicked()
    }
}

/// The next four records standing in a crate, the nearest in front; the others show a strip of their cover and a label.
fn crate_view(app: &mut App, ui: &Ui, p: &Painter, d: Rect, hue: f32, live: bool) {
    let ctx = ui.ctx().clone();
    p.rect_filled(d, rad(5.), oklch(0.15, 0.02, hue));
    grad(p, Rect::from_min_size(d.min, vec2(d.width(), 12.)), [Color32::from_black_alpha(130), Color32::from_black_alpha(130), Color32::TRANSPARENT, Color32::TRANSPARENT]);
    let base = app.pl.cur_index();
    if app.pl.upcoming(1).is_none() {
        p.text(d.center(), Align2::CENTER_CENTER, "Nothing queued", font_w(14., Weight::Medium), Color32::from_rgb(0xa5, 0x9f, 0x90));
        return;
    }
    let mut jump = None;
    for k in (0..4usize).rev() {
        let Some(t) = app.pl.upcoming(k + 1) else { continue };
        let top = d.max.y - 8. - 88. - k as f32 * 28.;
        let hit = Rect::from_min_size(pos2(d.min.x + 9., top), vec2(d.width() - 18., if k == 0 { 88. } else { 28. }));
        let resp = live.then(|| ui.interact(hit, ui.scope_id().with(("mini-sv", k)), Sense::click()));
        let hov = resp.as_ref().is_some_and(|r| r.hovered());
        let rise = tween(&ctx, ui.scope_id().with(("mini-sv-up", k)), hov as u8 as f32, 0.2, ease_out) * 12f32.min(top - d.min.y - 3.);
        let r = Rect::from_min_max(pos2(d.min.x + 9., top - rise), pos2(d.max.x - 9., top + 88. + 14.));
        shadow(p, r, 4., -3, 7, 120);
        let cover = t.thumbnail.as_deref().and_then(|u| crate::gfx::cover_layers(&ctx, u, vec2(336., 336.)).0);
        if cover.as_ref().is_none_or(|(_, layers)| layers.iter().all(|l| l.1 < 1.)) {
            p.rect_filled(r, rad(4.), oklch(0.3, 0.05, hue));
        }
        if let Some((aspect, layers)) = cover {
            let sq = crop_uv(aspect, 1.);
            let y0 = sq.min.y + sq.height() * 0.32;
            let uv = Rect::from_min_max(pos2(sq.min.x, y0), pos2(sq.max.x, y0 + sq.height() * (r.height() / r.width())));
            for l in crate::gfx::stack(layers) {
                egui::Image::new(egui::load::SizedTexture::new(l.tex, r.size())).fit_to_exact_size(r.size()).uv(uv).corner_radius(rad(4.)).tint(Color32::WHITE.gamma_multiply(l.share(1.))).paint_at(ui, r);
            }
        }
        p.line_segment([r.left_top() + vec2(4., 0.5), r.right_top() + vec2(-4., 0.5)], Stroke::new(1., Color32::from_white_alpha(40)));
        grad(p, Rect::from_min_size(r.min, vec2(6., r.height())), [Color32::from_black_alpha(80), Color32::TRANSPARENT, Color32::TRANSPARENT, Color32::from_black_alpha(80)]);
        // the paper label
        let (num, artist) = (format!("A{}", base + k + 2), t.artists.first().cloned().unwrap_or_default());
        let time = t.duration_sec.map(|s| clock(s as f32)).unwrap_or_default();
        let (mono, tf, af) = (egui::FontId::monospace(11.), font_w(11.5, Weight::Semi), font(11.));
        let (nw, tw, aw, mw) = (text_w(p, &num, mono.clone()), text_w(p, &t.title, tf.clone()), text_w(p, &artist, af.clone()), text_w(p, &time, mono.clone()));
        let (pad, gap, max_w) = (8., 6., r.width() - 64.);
        let with_artist = pad + nw + gap + tw + gap + aw + gap + mw + pad;
        let without = pad + nw + gap + tw + gap + mw + pad;
        let (chip_w, show_artist) = if with_artist <= max_w { (with_artist, true) } else { (without.min(max_w), false) };
        let chip = Rect::from_min_size(r.min + vec2(9., 6.), vec2(chip_w, 18.));
        shadow(p, chip, 3., 1, 2, 80);
        p.rect_filled(chip, rad(3.), CREAM);
        let cy = chip.center().y;
        let mut x = chip.min.x + pad;
        p.text(pos2(x, cy), Align2::LEFT_CENTER, &num, mono.clone(), FAINT);
        x += nw + gap;
        let room = chip.max.x - pad - mw - gap - x - if show_artist { aw + gap } else { 0. };
        let used = trunc(p, pos2(x, cy), room, &t.title, tf, INK).width();
        if show_artist {
            p.text(pos2(x + used + gap, cy), Align2::LEFT_CENTER, &artist, af, FAINT);
        }
        p.text(pos2(chip.max.x - pad, cy), Align2::RIGHT_CENTER, &time, mono, FAINT);
        if k == 0 {
            let c = pos2(r.max.x - 26., r.max.y - 26.);
            let a = crate::gfx::Calm::calm_bool_ease(&ctx, egui::Id::unique("mini-sv-go"), hov, 0.2, egui::emath::easing::cubic_out);
            p.circle_filled(c, 15., CREAM.gamma_multiply(a));
            icon(ui, icon!("play"), c, 13., INK.gamma_multiply(a));
        }
        if resp.as_ref().is_some_and(|r| r.clicked()) {
            jump = Some(k + 1);
        }
        if hov {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    if let Some(n) = jump {
        app.pl.play_upcoming(&ctx, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_draws_a_letter_and_drops_accents() {
        let mut l = Lit::new();
        l.text("é", 0, 0);
        // "E": top row is full, the second starts with a lit pixel at column 0.
        assert!((0..5).all(|x| l.0[x] == 1.));
        assert_eq!(l.0[COLS], 1.);
        assert_eq!(text_cols("AB"), 11);
    }

    #[test]
    fn ticker_scrolls_only_when_too_wide() {
        let (mut a, mut b) = (Lit::new(), Lit::new());
        a.ticker("HI", 0, 0, COLS as i32, 0.);
        b.ticker("HI", 0, 0, COLS as i32, 5.);
        assert_eq!(a.0, b.0);
        let long = "A".repeat(20);
        let (mut a, mut b) = (Lit::new(), Lit::new());
        a.ticker(&long, 0, 0, COLS as i32, 0.);
        b.ticker(&long, 0, 0, COLS as i32, 1.);
        assert_ne!(a.0, b.0);
    }

    #[test]
    fn needle_reaches_both_grooves_on_the_visible_half() {
        let (out, inn) = (groove_angle(R_OUT), groove_angle(R_IN));
        assert!(out < inn);
        assert!((needle(out).distance(CENTRE) - R_OUT).abs() < 0.5);
        assert!((needle(inn).distance(CENTRE) - R_IN).abs() < 0.5);
        assert!(needle(out).x > CENTRE.x);
    }
}
