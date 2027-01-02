//! Serafin Wrapped: the year in review, over the whole window. Ported from `client/design/wrapped-flow.html`.
//!
//! A card in the app looks into the dark stage. Opening it, that hole grows over the window while the app flies apart around
//! it, the lights go out, and the first four notes bring them back. Every page regrows the same three flat shapes.

mod air;
pub(crate) mod banner;
pub(crate) mod facts;
mod gl;
mod overview;
mod pages;
mod shapes;
mod share;
mod sound;
mod tune;

use crate::app::App;
use crate::gfx::*;
use air::{Air, Ask, Foil, Scrap};
use eframe::egui::{self, pos2, vec2, Color32, Context, Id, Key, Modifiers, Painter, Pos2, Rect, Sense, Ui, Vec2};
use facts::Facts;
use gl::{Kind, Stage};
use pages::Page;
use shapes::{ease, gone, spring, Form, Hand};
use sound::{Mix, Sound, BAR, HITS};
use std::sync::Arc;

pub(crate) const fn hex(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub(crate) const PURPLE: Color32 = hex(0xA24BFF);
pub(crate) const ORANGE: Color32 = hex(0xFF5B2E);
pub(crate) const PINK: Color32 = hex(0xFFC4EC);
pub(crate) const INK: Color32 = hex(0x160427);
pub(crate) const PALE: Color32 = hex(0xFFE6F7);

/// What a page stands on, lit: the pool of light, the plain colour, the corners.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ground {
    Purple,
    Orange,
    Pink,
    Ink,
    Navy,
    /// The banner's: as good as flat.
    Poster,
}

impl Ground {
    fn lit(self) -> gl::Lit {
        match self {
            Ground::Purple => [0xb56bff, 0x8133e6, 0x1c0647],
            Ground::Orange => [0xff7c48, 0xe23e1e, 0x54091d],
            Ground::Pink => [0xfff0fb, 0xffc4ec, 0xcf68b5],
            Ground::Ink => [0x4c1889, 0x250848, 0x08000f],
            Ground::Poster => [0xae5dff, 0x9f45fb, 0x8a2eea],
            Ground::Navy => [0x5a72ff, 0x2436ad, 0x060926],
        }
        .map(hex)
    }
}

/// Where the page is in the window, and its own measures. Pages are laid out from 0, 0.
#[derive(Clone, Copy)]
pub(crate) struct View {
    at: Pos2,
    k: f32,
    pub w: f32,
    pub h: f32,
    /// The shorter side.
    pub u: f32,
    pub phone: bool,
    pub still: bool,
    /// What a camera in the screen takes up at the top.
    pub top: f32,
}

impl View {
    pub(crate) fn new(full: Rect, still: bool) -> View {
        let (w, h) = (full.width().max(1.), full.height().max(1.));
        View { at: full.min, k: 1., w, h, u: w.min(h), phone: w < h * 0.9, still, top: 0. }
    }

    #[cfg(test)]
    pub(crate) fn test(w: f32, h: f32) -> View {
        View::new(Rect::from_min_size(Pos2::ZERO, vec2(w, h)), false)
    }

    /// A page's point in the window.
    pub(crate) fn to(&self, p: Pos2) -> Pos2 {
        self.at + p.to_vec2() * self.k
    }

    pub(crate) fn from(&self, p: Pos2) -> Pos2 {
        ((p - self.at) / self.k).to_pos2()
    }

    pub(crate) fn rect(&self) -> Rect {
        Rect::from_min_size(self.at, vec2(self.w, self.h) * self.k)
    }

    /// The middle of a page's picture, beside or under its words, and how large it is.
    pub(crate) fn stand(&self) -> (Pos2, f32) {
        if self.phone {
            (pos2(self.w * 0.5, self.h * 0.64), (self.w * 1.08).min(self.h * 0.58))
        } else {
            (pos2(self.w * 0.69, self.h * 0.52), self.h.min(self.w * 0.62))
        }
    }
}

/// How a page is lit, and its ink.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub ground: Ground,
    pub fg: Color32,
    /// Where the pool of light is, in shares of the page.
    pub light: Pos2,
    /// Which corners a beam comes from: left, right.
    pub beams: [bool; 2],
}

pub(crate) struct Scene {
    pub hands: [Form; 3],
    pub air: Vec<Ask>,
}

/// How a page's words come and go: seconds since it came, or how far it has gone.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    pub t: f32,
    pub out: f32,
    pub fg: Color32,
}

impl Ink {
    /// The `n`th block of words: its opacity and how far below its place it is.
    pub(crate) fn up(&self, n: usize, v: &View) -> (f32, f32) {
        let gone = 1. - self.out;
        if v.still {
            return (gone, 0.);
        }
        let s = spring(self.t - 0.42 - n as f32 * 0.12, 0.8, 7.);
        (s.clamp(0., 1.) * gone, 44. * (1. - s) - 20. * self.out)
    }

    /// Something that only fades in, from `from` seconds on.
    pub(crate) fn fade(&self, from: f32, v: &View) -> f32 {
        (if v.still { 1. } else { ease((self.t - from) * 6.5) }) * (1. - self.out)
    }
}

/// Seconds the card takes to become the window, and the window the card.
const DIVE: f32 = 0.95;
const RISE: f32 = 0.72;
/// The card's corners.
const CORNER: f32 = 22.;
/// A page's words leave in this long.
const OUT: f32 = 0.26;

#[derive(Clone, Copy, PartialEq)]
enum Act {
    /// The banner grows over the window, and its lights go out.
    Dive,
    /// How many of the four notes have sounded.
    Intro(usize),
    On,
    /// From the overview back to the start, since: everything goes and the lights with it, then the notes again.
    Again(f64),
    /// Back into the card, since.
    Closing(f64),
}

/// A playlist of the year, and how far it is on its way into the library.
#[derive(Clone)]
pub(crate) struct Gift {
    pub item: crate::data::Item,
    pub busy: bool,
    pub kept: bool,
}

pub(crate) struct Show {
    pub facts: Arc<Facts>,
    pages: Vec<Page>,
    at: usize,
    act: Act,
    /// When it was opened, and from which card.
    born: f64,
    from: Rect,
    /// What the card shows through, when the page around it is scrolled.
    clip: Rect,
    /// How far a pointer had moved the card's picture when it was pressed.
    over: f32,
    /// The window, and what a camera takes up at its top.
    full: Rect,
    top: f32,
    /// How far a back gesture that is still held has come, and where the page was when it closed: its rect and corners.
    peek: f32,
    left: (Rect, f32),
    /// The year was seen to its end before: it opens on the overview.
    known: bool,
    /// The playlists there are to keep, and the one just asked for.
    pub gifts: Vec<Gift>,
    pub claim: Option<usize>,
    /// When the page came, and the one it took over from.
    since: f64,
    prev: Option<(Page, f64)>,
    last: f64,
    hands: [Hand; 3],
    air: Vec<Air>,
    bits: Vec<Scrap>,
    /// The ground now, and the one on its way over it, since when and from which side.
    ground: Ground,
    wipe: Option<(Ground, f64, bool)>,
    light: (Pos2, Vec2),
    /// How strong the two beams are.
    beam: [f32; 2],
    dark: f32,
    /// The guess: whether the song was found, which covers are gone, and the wrong tries.
    pub won: Option<f64>,
    pub wrong: Vec<usize>,
    pub say: Option<(String, String)>,
    pub puffs: usize,
    /// Taps wait until then, so that popping something fast never skips what it shows.
    lock: f64,
    down: Option<(Pos2, Option<(usize, Vec2)>)>,
    size: Vec2,
    sound: Sound,
    /// When the first note falls, by the window's clock.
    note: Option<f64>,
    tune: tune::Tune,
    muted: bool,
    /// The app's own volume, which the slider here moves too.
    volume: f32,
    share: Option<share::Share>,
    /// Drawn for a picture: nothing to press on it.
    pub card: bool,
    was_playing: bool,
}

fn gone_below(k: usize, v: &View) -> Form {
    gone([ORANGE, PINK, INK][k], v, pos2(v.w / 2., v.h * 1.15))
}

/// Where the logo waits for the first note, and its size.
fn logo(v: &View) -> (Pos2, f32) {
    (pos2(v.w / 2., v.h * if v.phone { 0.72 } else { 0.68 }), if v.phone { v.w * 0.52 } else { v.h * 0.34 } * 1.7)
}

fn beams(v: &View, light: Pos2, time: f32) -> [(Pos2, Vec2); 2] {
    [-1., 1.].map(|s| {
        let o = pos2(v.w * (0.5 + s * if v.phone { 0.5 } else { 0.42 }), -v.h * 0.12);
        let sway = if v.still { 0. } else { (time * 0.35 + s).sin() * 0.035 };
        (o, egui::emath::Rot2::from_angle(sway) * ((light - o) * 1.55))
    })
}

impl Show {
    pub(crate) fn new(ctx: &Context, facts: Arc<Facts>, from: Rect, device: &str, volume: f32, was_playing: bool) -> Show {
        let mut kinds = vec![Kind::Logo];
        kinds.extend(pages::year(facts.year));
        kinds.extend([Kind::Party, Kind::Moon]);
        kinds.extend(pages::digits(facts.hours_all.round() as i32));
        gl::warm(kinds);
        Show::with(facts, ctx, from, Sound::new(device, volume.powi(3)), tune::Tune::new(ctx, device, volume), was_playing)
    }

    fn with(facts: Arc<Facts>, ctx: &Context, from: Rect, sound: Sound, tune: tune::Tune, was_playing: bool) -> Show {
        let now = ctx.input(|i| i.time);
        let v = View::new(ctx.content_rect(), reduced_motion());
        let pages = pages::of(&facts);
        let hands = [0, 1, 2].map(|k| Hand::new(k, gone_below(k, &v)));
        let l = pages::dim();
        Show {
            facts, pages, at: 0, act: if v.still { Act::On } else { Act::Dive }, born: now, from, since: f64::MAX, prev: None, last: now, hands, air: vec![],
            clip: Rect::EVERYTHING, over: 0., full: ctx.content_rect(), top: 0., peek: 0., left: (from, 0.), known: false, gifts: vec![], claim: None, beam: [0.; 2],
            bits: vec![], ground: l.ground, wipe: None, light: (l.light, Vec2::ZERO), dark: 0., won: None, wrong: vec![], say: None, puffs: 0, lock: 0.,
            down: None, size: vec2(v.w, v.h), sound, note: None, tune, muted: false, volume: 1., share: None, card: false, was_playing,
        }
    }

    fn page(&self) -> Page {
        self.pages[self.at]
    }

    /// Whether the page is still waiting for an answer: then a tap beside it does nothing.
    fn asks(&self) -> bool {
        match self.page() {
            Page::Quiz => self.won.is_none(),
            Page::Kind => self.puffs < 3,
            _ => false,
        }
    }

    /// Whether nothing of the app shows around it.
    fn covers(&self, now: f64) -> bool {
        !matches!(self.act, Act::Closing(_)) && (now - self.born) as f32 >= DIVE || reduced_motion()
    }

    fn rebuild(&mut self, v: &View, dt: f32, near: bool, now: bool) {
        let scene = pages::scene(self, v, self.page());
        for (h, f) in self.hands.iter_mut().zip(scene.hands) {
            if now { *h = Hand::new(h.k(), f) } else { h.regrow(f, v, dt, near) }
        }
        if !near {
            self.air.iter_mut().for_each(|b| b.leave(v));
            if now {
                self.air.clear();
            }
            self.air.extend(scene.air.into_iter().enumerate().map(|(n, a)| Air::new(a, n, v, &self.hands, now)));
        }
    }

    pub(crate) fn go(&mut self, to: usize, v: &View, now: f64, dt: f32) {
        let to = to.min(self.pages.len() - 1);
        if to == self.at && self.since < f64::MAX {
            return;
        }
        let fwd = to >= self.at;
        if self.since < f64::MAX {
            self.prev = Some((self.page(), now));
        }
        (self.at, self.since, self.act) = (to, now, Act::On);
        self.rebuild(v, dt, false, false);
        if let Some((g, ..)) = self.wipe.take() {
            self.ground = g;
        }
        let g = pages::look(self, self.page()).ground;
        if v.still { self.ground = g } else { self.wipe = Some((g, now, fwd)) }
        self.tuned(now);
    }

    /// Puts the page's own music on: a song it is about, or its share of the theme.
    fn tuned(&mut self, now: f64) {
        let (mix, song) = pages::music(self, self.page());
        self.tune.want(song.cloned(), now);
        self.sound.mix(if self.tune.on() { Mix::OFF } else { mix });
    }

    /// Back to the first page, with everything unguessed.
    pub(crate) fn again(&mut self, v: &View, now: f64, dt: f32) {
        (self.won, self.say, self.puffs) = (None, None, 0);
        self.wrong.clear();
        if v.still {
            return self.go(0, v, now, dt);
        }
        (self.prev, self.since, self.act) = (Some((self.page(), now)), f64::MAX, Act::Again(now));
        if let Some((g, ..)) = self.wipe.take() {
            self.ground = g;
        }
        self.air.iter_mut().for_each(|b| b.leave(v));
        self.note = None;
        self.tune.want(None, now);
        self.sound.mix(Mix::OFF);
    }

    /// Sets the music off so that its first note falls just after the window is filled, and then clears the dark stage.
    fn dive(&mut self, v: &View, now: f64) {
        let gone = (now - self.born) as f32;
        if self.known {
            if gone >= DIVE {
                // Nothing to open up to: the overview comes out of the dark.
                self.dark = 1.;
                (self.ground, self.act) = (pages::look(self, Page::All).ground, Act::On);
                self.sound.open(0.);
                self.sound.jump();
                self.go(self.pages.len() - 1, v, now, 0.016);
            }
            return;
        }
        if self.note.is_none() && self.sound.ready() {
            let lead = (DIVE + 0.05 - gone).max(0.08);
            self.sound.open(lead);
            self.sound.mix(Mix::FULL);
            self.note = Some(now + lead as f64);
        }
        if gone >= DIVE {
            self.curtain(v);
        }
    }

    /// The dark, empty stage that the notes begin on.
    fn curtain(&mut self, v: &View) {
        self.act = Act::Intro(0);
        self.ground = pages::dim().ground;
        self.dark = 1.;
        for (k, h) in self.hands.iter_mut().enumerate() {
            *h = Hand::new(k, gone_below(k, v));
        }
        let (at, size) = logo(v);
        // It fills up out of the dark.
        let mut logo = Air::new(Ask::new(Kind::Logo, Foil::Purple, at, size), 0, v, &self.hands, false).burst_in();
        logo.at = logo.to;
        self.air = vec![logo];
    }

    /// Lets the overview and its music die away before the start comes again.
    fn rewind(&mut self, v: &View, now: f64, since: f64) {
        let gone = (now - since) as f32;
        // What is left of the music has to be silent when it is set back.
        self.sound.mute(self.muted || gone > 0.7);
        if gone < 1.1 {
            return;
        }
        (self.at, self.known) = (0, false);
        self.curtain(v);
        self.sound.open(0.35);
        self.sound.mix(Mix::FULL);
        self.sound.mute(self.muted);
        self.note = Some(now + 0.35);
    }

    /// The four notes and the beat they lead up to.
    fn intro(&mut self, v: &View, now: f64, step: usize) {
        if self.note.is_none() && (self.sound.ready() || (now - self.born) as f32 > 1.6) {
            // The sound was late. It still gets its opening.
            self.sound.open(0.08);
            self.sound.mix(Mix::FULL);
            self.note = Some(now + 0.08);
        }
        let Some(note) = self.note else { return };
        // The picture follows the sound where there is one.
        let t = self.sound.clock().filter(|c| (c - (now - note) as f32).abs() < 1.).unwrap_or((now - note) as f32);
        let mut step = step;
        let digits = pages::hello_digits(self, v);
        while step < 4 && t >= HITS[step] - 0.05 {
            let n = self.air.len();
            let mut b = Air::new(digits[step], n, v, &self.hands, false).burst_in();
            b.at.y = b.to.y + v.u * 0.06;
            self.air.push(b);
            if let Some(l) = self.air.iter_mut().find(|b| b.ask.kind == Kind::Logo) {
                l.squash.1 = 2.;
            }
            step += 1;
        }
        self.act = Act::Intro(step);
        let eighth = BAR / 8.;
        if let Some(l) = self.air.iter_mut().find(|b| b.ask.kind == Kind::Logo) {
            l.ask.puff = 1. + 0.25 * ((t - HITS[3] - eighth) / (2. * eighth)).clamp(0., 1.).powi(2);
        }
        if t >= BAR - 0.02 {
            self.burst(v, now);
        }
    }

    /// The lights come on, and the first page with them.
    fn burst(&mut self, v: &View, now: f64) {
        let Act::Intro(step) = self.act else { return };
        self.dark = self.dark.min(0.3);
        for (n, a) in pages::hello_digits(self, v).into_iter().enumerate().skip(step) {
            self.air.push(Air::new(a, n, v, &self.hands, false).burst_in());
        }
        let keep = std::mem::take(&mut self.air);
        self.go(0, v, now, 0.016);
        // The balloons are up already.
        let to = logo_up(v);
        self.air = keep;
        for b in &mut self.air {
            b.squash.1 += 3.;
            if b.ask.kind == Kind::Logo {
                (b.ask.puff, b.squash.1, b.zoom.1, b.to) = (1., 6., 1. / 1.7, to);
            }
        }
    }

    /// Skips the rest of the opening.
    fn poke(&mut self, v: &View, now: f64) {
        if self.note.is_some_and(|n| now > n - 0.2) {
            self.burst(v, now);
            self.sound.jump();
        }
    }

    pub(crate) fn close(&mut self, ctx: &Context, now: f64) {
        if matches!(self.act, Act::Closing(_)) {
            return;
        }
        self.sound.close();
        self.tune.stop();
        let (page, round, _) = self.hole(self.full, now);
        (self.left, self.act) = ((page, round), Act::Closing(now));
        (self.share, self.down, self.over) = (None, None, 0.);
        crate::onboarding::land(ctx, now, self.full);
    }

    fn open_share(&mut self, ctx: &Context, now: f64) {
        self.down = None;
        self.share = Some(share::Share::new(ctx, self, now));
    }

    /// A right or wrong guess: cover `i` of the quiz.
    fn guess(&mut self, i: usize, v: &View, now: f64, dt: f32) {
        let Some(quiz) = self.facts.clone().quiz.as_ref().map(|q| q.iter().map(|s| (s.track.title.clone(), s.plays)).collect::<Vec<_>>()) else { return };
        let best = (0..quiz.len()).max_by_key(|&j| quiz[j].1).unwrap_or(0);
        let Some(b) = self.air.iter().position(|b| b.here() && b.ask.hangs.is_some_and(|h| h.0 == i)) else { return };
        let times = |n: usize| if n == 1 { "1 play".to_string() } else { format!("{n} plays") };
        if i != best {
            self.wrong.push(i);
            self.pop(b, v);
            self.say = Some(("Not this one.".into(), format!("{} has {}. Try another.", quiz[i].0, times(quiz[i].1))));
        } else {
            let second = (0..quiz.len()).filter(|&j| j != best).map(|j| quiz[j].1).max().unwrap_or(0);
            let head = if self.wrong.is_empty() { "First try." } else { "That’s the one." };
            self.say = Some((head.into(), format!("{} of {}. Second place has {second}.", times(quiz[best].1), quiz[best].0)));
            self.won = Some(now);
            for j in 0..self.air.len() {
                if j != b && self.air[j].here() {
                    self.pop(j, v);
                }
            }
            let (to, zoom) = pages::winner(v);
            let b = &mut self.air[b];
            (b.squash.1, b.to, b.zoom.1) = (5., to, zoom);
            self.rebuild(v, dt, true, false);
            self.tuned(now);
        }
        self.lock = now + 0.5;
    }

    fn pop(&mut self, b: usize, v: &View) {
        self.sound.burst();
        let bits = self.air[b].pop(v);
        if !v.still {
            self.bits.extend(bits);
        }
    }

    /// One more breath into the balloon that says who you are.
    fn puff(&mut self, b: usize, v: &View, now: f64, dt: f32) {
        self.puffs += 1;
        if self.puffs < 3 {
            let b = &mut self.air[b];
            b.ask.puff = 1. + self.puffs as f32 * 0.14;
            b.squash.1 = 4.;
        } else {
            self.pop(b, v);
            self.lock = now + 1.6;
            self.since = now - 0.3;
        }
        self.rebuild(v, dt, true, false);
        self.tuned(now);
    }

    fn step(&mut self, v: &View, now: f64, dt: f32) {
        let time = now as f32;
        match self.act {
            Act::Dive => self.dive(v, now),
            Act::Intro(n) => self.intro(v, now, n),
            Act::Again(t) => self.rewind(v, now, t),
            _ => {}
        }
        if self.tune.tick(now) {
            self.tuned(now);
        }
        if let Some(s) = self.tune.heard() {
            self.sound.hear(&s);
        }
        let ear = if v.still { [0.; 3] } else { self.sound.ear(dt) };
        for (h, e) in self.hands.iter_mut().zip(ear) {
            h.swell = e;
            h.step(dt, v.still);
        }
        let n = (dt / 0.006).ceil().max(1.);
        for _ in 0..n as usize {
            self.air.iter_mut().for_each(|b| b.step(dt / n, time, v, &self.hands));
        }
        self.air.retain(|b| !b.gone(v));
        self.bits.retain_mut(|b| b.step(dt, v));
        // The light glides to what the page is about.
        let l = self.look();
        let (p, s) = &mut self.light;
        *s += ((l.light - *p) * 16. - *s * 8.) * dt;
        *p += *s * dt;
        if v.still {
            *p = l.light;
        }
        let lum = if l.fg == INK { 0.3 } else { 0.34 };
        for (b, on) in self.beam.iter_mut().zip(l.beams) {
            let to = if on { lum } else { 0. };
            *b = if v.still { to } else { *b + (to - *b) * (1. - (-dt * 5.).exp()) };
        }
        let (to, rate) = match self.act {
            Act::Dive => ((((now - self.born) as f32 - DIVE * 0.48) / (DIVE * 0.48)).clamp(0., 1.), 60.),
            // Every note turns them up a little.
            Act::Intro(n) => ([1., 0.8, 0.6, 0.42, 0.26][n], 12.),
            Act::On => (0., if self.known { 6. } else { 22. }),
            Act::Again(_) => (1., 5.),
            Act::Closing(_) => (self.dark, 0.),
        };
        self.dark += (to - self.dark) * (1. - (-dt * rate).exp());
    }

    fn look(&self) -> Look {
        match self.act {
            Act::On | Act::Closing(_) if self.since < f64::MAX => pages::look(self, self.page()),
            _ => pages::dim(),
        }
    }

    fn stage(&mut self, v: &View, now: f64) -> Stage {
        let light = pos2(self.light.0.x * v.w, self.light.0.y * v.h);
        let mut wipe = None;
        if let Some((g, t0, fwd)) = self.wipe {
            let q = (now - t0) as f32 / 1.2;
            if q >= 1. {
                (self.ground, self.wipe) = (g, None);
            } else {
                // A stroke shoots across, then swells over everything.
                let (d, z) = (v.w.hypot(v.h), ((q - 0.14) / 0.82).clamp(0., 1.));
                let (a, b) = if fwd { (pos2(-d * 0.1, v.h * 1.05), pos2(v.w, -v.h * 0.05)) } else { (pos2(v.w + d * 0.1, v.h * 1.05), pos2(0., -v.h * 0.05)) };
                wipe = Some((g.lit(), [a, a + (b - a) * ease(q * 13.)], v.u * 0.08 + d * 0.95 * z * z * (3. - 2. * z)));
            }
        }
        Stage { light, a: self.ground.lit(), wipe, beams: beams(v, light, now as f32), lum: self.beam, dark: self.dark, shade: 0.5 }
    }

    /// Where the page is: the whole window, a little smaller under a held back gesture, and from where it was when it closes.
    fn page_rect(&self, full: Rect) -> Rect {
        match self.act {
            Act::Closing(_) => self.left.0,
            _ => Rect::from_center_size(full.center(), full.size() * (1. - 0.12 * self.peek)),
        }
    }

    /// The hole in the window it is seen through, its corners, and what of it the page around the card lets through.
    fn hole(&self, full: Rect, now: f64) -> (Rect, f32, Rect) {
        let between = |a: Rect, b: Rect, k: f32| Rect::from_min_max(a.min.lerp(b.min, k), a.max.lerp(b.max, k));
        let card = self.clip.intersect(full);
        match self.act {
            Act::Dive => {
                // Gathers itself, then goes at once, and has all the time in the world to arrive.
                let k = bezier(0.62, 0., 0.12, 1., ((now - self.born) as f32 / DIVE).clamp(0., 1.));
                (between(self.from, full, k), CORNER * (1. - smooth((k - 0.6) / 0.4)), between(card, full, k))
            }
            Act::Closing(t) => {
                let k = bezier(0.5, 0., 0.15, 1., ((now - t) as f32 / RISE).clamp(0., 1.));
                (between(self.left.0, self.from, k), egui::lerp(self.left.1..=CORNER, smooth(k * 5.)), between(full, card, k))
            }
            _ => (self.page_rect(full), 32. * smooth(self.peek * 6.), full),
        }
    }

    /// The picture, without words or buttons.
    fn paint(&mut self, p: &Painter, v: &View, hole: Rect, now: f64) {
        let (time, s) = (now as f32, self.stage(v, now));
        gl::stage(p, v, hole, s, false);
        banner::shapes(p, v, &self.hands, time);
        gl::stage(p, v, hole, s, true);
        let fg = self.look().fg;
        for b in self.air.iter().filter(|b| b.ask.kind == Kind::Party && !b.popped && !b.ask.big && b.grown > 0.1) {
            let (a, size) = (b.knot(), b.size());
            let pts = if b.ask.hangs.is_some() {
                let c = b.card + vec2(0., 2.);
                [a, a + (c - a) * 0.5, c, c]
            } else {
                let l = size * 1.05;
                [a, a + vec2(0., l * 0.4), a + vec2((time + b.to.x).sin() * size * 0.12, l * 0.6), a + vec2(size * 0.05, l)]
            };
            p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts.map(|q| v.to(q)), false, Color32::TRANSPARENT, egui::Stroke::new((v.u * 0.0028).max(1.5), fg)));
        }
        for b in &self.bits {
            let r = Rect::from_center_size(v.to(b.at), vec2(b.long + 2. * b.w, 2. * b.w) * v.k);
            p.add(egui::epaint::RectShape::filled(r, rad(b.w * v.k), b.color).with_angle(b.turn));
        }
        gl::balloons(p, v, self.air.iter().filter_map(|b| b.look(v, time)).collect());
    }

    /// Everything, for one frame. True once it is over.
    fn show(&mut self, ui: &mut Ui, full: Rect) -> bool {
        let (ctx, now) = (ui.ctx().clone(), ui.input(|i| i.time));
        let real = now - self.last;
        let dt = (real as f32).clamp(0.001, 0.12);
        self.last = now;
        // A frame that took long holds the way in and out up instead of cutting a piece out of it.
        let lost = if real > 0.05 { real - 0.02 } else { 0. };
        let mut over = false;
        match &mut self.act {
            Act::Dive if lost > 0. => {
                self.born += lost;
                crate::onboarding::part(&ctx, self.born, full, self.from.center());
            }
            Act::Closing(t) => {
                if lost > 0. {
                    *t += lost;
                    crate::onboarding::land(&ctx, *t, full);
                }
                // The last frame is drawn as well: the card has its place back only from the next one on.
                over = (now - *t) as f32 >= RISE || reduced_motion();
            }
            _ => {}
        }
        self.full = full;
        let flat = View { top: self.top, ..View::new(full, reduced_motion()) };
        if self.size != vec2(flat.w, flat.h) {
            self.size = vec2(flat.w, flat.h);
            if self.act == Act::On && self.since < f64::MAX {
                self.rebuild(&flat, dt, false, true);
            }
        }
        if self.act == Act::On && self.since == f64::MAX {
            // Nothing moves here: no opening either.
            self.sound.open(0.);
            self.sound.jump();
            self.go(0, &flat, now, dt);
        }
        let peek = crate::phone::scroll::peek(&ctx) * (self.act == Act::On && self.share.is_none()) as u8 as f32;
        self.peek += (peek - self.peek) * (1. - (-dt * 30.).exp());
        if self.peek < 1e-3 {
            self.peek = 0.;
        }
        let (hole, round, clip) = self.hole(full, now);
        self.step(&flat, now, dt);
        ctx.request_repaint();
        // Nothing underneath may be pressed through it.
        let ground = ui.interact(full, ui.scope_id().with("wrapped"), Sense::click());
        let mut inner = App::region(ui, hole.intersect(clip));
        let ui = &mut inner;
        let edge = ui.painter().clone();
        gl::rounded(&edge, hole, round, || self.seen(ui, &flat, hole, &ground, (now, dt)));
        if let Some(mut s) = self.share.take() {
            let ground = self.stage(&flat, now).a[1];
            self.share = (!s.show(ui, full, ground, self.top, now)).then_some(s);
        }
        over
    }

    /// What is seen through the hole: the banner, the page, or on the way out the one over the other.
    fn seen(&mut self, ui: &mut Ui, flat: &View, hole: Rect, ground: &egui::Response, (now, dt): (f64, f32)) {
        let (ctx, flat, full) = (ui.ctx().clone(), *flat, self.full);
        if let Act::Dive = self.act {
            let t = (now - self.born) as f32 / DIVE;
            let pose = banner::Pose { over: egui::lerp(self.over..=1., smooth(t / 0.4)), go: t * t, dark: self.dark, air: 1. - smooth((t - 0.42) / 0.3), words: 1. - t / 0.3, wide: banner::wideness(self.from), ..banner::REST };
            banner::paint(ui, hole, self.facts.year, pose);
            return;
        }
        // The page keeps its layout whatever the hole does; a held back gesture shrinks it as one.
        let page = self.page_rect(full);
        let k = page.width() / full.width();
        self.paint(ui.painter(), &View { at: page.min, k, ..flat }, hole, now);
        let v = View { at: page.min, ..flat };
        let (start, closing) = (mark(ui), matches!(self.act, Act::Closing(_)));
        // Shrinking them takes what they are clipped to along.
        let clip = ui.clip_rect();
        ui.set_clip_rect(Rect::from_min_max(page.min + (clip.min - page.min) / k, page.min + (clip.max - page.min) / k));
        if closing {
            ui.visuals_mut().disabled_alpha = 1.;
            ui.disable();
        }
        if let Some((page, t0)) = self.prev {
            let out = (now - t0) as f32 / OUT;
            if out >= 1. || v.still {
                self.prev = None;
            } else {
                let ink = Ink { t: 9., out: out * out, fg: pages::look(self, page).fg };
                pages::draw(ui, self, &v, page, ink);
            }
        }
        if self.since < f64::MAX && (closing || self.act == Act::On) {
            let ink = Ink { t: (now - self.since) as f32, out: 0., fg: pages::look(self, self.page()).fg };
            if let Some(go) = pages::draw(ui, self, &v, self.page(), ink) {
                match go {
                    pages::Go::To(p) => self.go(self.pages.iter().position(|q| *q == p).unwrap_or(self.at), &v, now, dt),
                    pages::Go::Again => self.again(&v, now, dt),
                    pages::Go::Guess(i) => self.guess(i, &v, now, dt),
                    pages::Go::Share => self.open_share(&ctx, now),
                    pages::Go::Claim(i) => {
                        self.claim = Some(i);
                        self.sound.burst();
                    }
                }
            }
        }
        if !closing && self.share.is_none() {
            self.input(&ctx, ground, &v, now, dt);
        }
        self.controls(ui, &v, now, dt);
        squish(ui, start, page.min, k);
        ui.set_clip_rect(clip);
        if let (true, Act::Closing(t)) = (closing, self.act) {
            // Its ground comes up over the page, and everything else out of that.
            let q = (now - t) as f32 / RISE;
            // With the pointer there already, it lands the way that leaves it.
            let on = !crate::phone::is_phone() && ui.rect_contains_pointer(self.from);
            self.over += (on as u8 as f32 - self.over) * (1. - (-dt * 9.).exp());
            let pose = banner::Pose { over: self.over, ground: smooth(q / 0.3), grown: ((q - 0.26) / 0.74).max(0.), words: smooth((q - 0.55) / 0.35), wide: banner::wideness(self.from), ..banner::REST };
            banner::paint(ui, hole, self.facts.year, pose);
        }
    }

    fn input(&mut self, ctx: &Context, ground: &egui::Response, v: &View, now: f64, dt: f32) {
        let on = self.act == Act::On;
        let at = ctx.input(|i| i.pointer.interact_pos()).map(|p| v.from(p));
        let held = ctx.input(|i| i.pointer.primary_down());
        let under = |s: &Show, p: Pos2| s.air.iter().rposition(|b| b.hit(p));
        if let (true, Some(p)) = (ground.is_pointer_button_down_on() && self.down.is_none(), at) {
            let b = under(self, p).map(|b| (b, self.air[b].at - p));
            self.down = Some((p, b));
            if let Some((b, _)) = b.filter(|b| !self.air[b.0].ask.big) {
                self.air[b].squash.1 += 2.;
            }
        }
        if ground.hovered() && at.is_some_and(|p| under(self, p).is_some()) {
            ctx.set_cursor_icon(if self.down.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        if let (Some((from, b)), Some(p)) = (self.down, at) {
            let b = b.filter(|b| self.air.get(b.0).is_some_and(Air::here));
            if held {
                if let Some((b, off)) = b.filter(|b| on && (self.air[b.0].grab.is_some() || (p - from).length() > 6.)) {
                    self.air[b].grab = Some(p + off);
                }
            } else {
                self.down = None;
                let d = p - from;
                let dragged = b.is_some_and(|(b, _)| self.air[b].grab.take().is_some());
                if !dragged {
                    self.tap(b.map(|b| b.0), d, v, now, dt);
                }
            }
        }
        if at.is_none() && !held {
            self.down = None;
        }
        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::Escape) || key(Key::BrowserBack) {
            return self.close(ctx, now);
        }
        if key(Key::M) {
            self.mute();
        }
        if on && self.page() == Page::All {
            // The board scrolls with the rest of the keys.
            if key(Key::ArrowLeft) {
                self.go(self.at.saturating_sub(1), v, now, dt);
            }
            return;
        }
        let fwd = [Key::ArrowRight, Key::ArrowDown, Key::Space, Key::Enter, Key::PageDown].into_iter().any(key);
        let back = [Key::ArrowLeft, Key::ArrowUp, Key::PageUp].into_iter().any(key);
        if !on {
            if fwd {
                self.poke(v, now);
            }
        } else if fwd {
            self.go(self.at + 1, v, now, dt);
        } else if back {
            self.go(self.at.saturating_sub(1), v, now, dt);
        } else if key(Key::Home) {
            self.go(0, v, now, dt);
        } else if key(Key::End) {
            self.go(self.pages.len() - 1, v, now, dt);
        }
    }

    fn tap(&mut self, b: Option<usize>, d: Vec2, v: &View, now: f64, dt: f32) {
        if now < self.lock {
            self.lock = self.lock.max(now + 0.7);
            return;
        }
        if self.act != Act::On {
            if d.length() < 45. {
                self.poke(v, now);
            }
            return;
        }
        if now - self.since < 0.35 {
            return;
        }
        if let Some(b) = b {
            if self.air[b].ask.big {
                return self.puff(b, v, now, dt);
            }
            if let (Some((i, ..)), None, Page::Quiz) = (self.air[b].ask.hangs, self.won, self.page()) {
                return self.guess(i, v, now, dt);
            }
            // Only a nudge.
            return;
        }
        if d.x.abs() > 45. && d.x.abs() > d.y.abs() {
            self.go(if d.x < 0. { self.at + 1 } else { self.at.saturating_sub(1) }, v, now, dt);
        } else if d.length() < 10. && !self.asks() && self.page() != Page::All {
            self.go(self.at + 1, v, now, dt);
        }
    }

    fn mute(&mut self) {
        self.muted = !self.muted;
        self.sound.mute(self.muted);
        self.tune.mute(self.muted);
    }

    /// The app's volume, beside the button that mutes. The wheel moves it as well.
    fn slider(&mut self, ui: &mut Ui, r: Rect, fg: Color32) {
        let hit = ui.interact(r, ui.scope_id().with("wrapped-volume"), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let track = Rect::from_center_size(r.center(), vec2(r.width() - 16., 6.));
        let mut to = self.volume;
        if let (true, Some(p)) = (hit.is_pointer_button_down_on(), hit.interact_pointer_pos()) {
            to = (p.x - track.min.x) / track.width();
        } else if hit.hovered() {
            to += ui.input(|i| i.smooth_scroll_delta.y) / 1000.;
        }
        let to = to.clamp(0., 1.);
        if to != self.volume {
            self.volume = to;
            if self.muted {
                self.mute();
            }
        }
        let level = if self.muted { 0. } else { self.volume };
        let x = egui::lerp(track.x_range(), level);
        let big = tween(ui.ctx(), hit.id.with("over"), (hit.hovered() || hit.dragged()) as u8 as f32, 0.2, ease_out);
        ui.painter().rect_filled(track, rad(3.), fg.gamma_multiply(0.3));
        ui.painter().rect_filled(track.with_max_x(x), rad(3.), fg);
        ui.painter().circle_filled(pos2(x, track.center().y), 7. + 2. * big, fg);
    }

    /// The chapters, and the buttons around the page.
    fn controls(&mut self, ui: &mut Ui, v: &View, now: f64, dt: f32) {
        let on = self.since < f64::MAX;
        let ctx = ui.ctx().clone();
        let seen = tween(&ctx, Id::unique("wrapped-controls"), on as u8 as f32, 0.3, ease_out);
        let all = (on || matches!(self.act, Act::Again(_))) && self.page() == Page::All;
        // They change colour and place with the page, not at once.
        let fg = pages::look(self, self.page()).fg;
        let light = tween(&ctx, Id::unique("wrapped-light"), (fg != INK || !on) as u8 as f32, 0.4, ease_out);
        let fg = INK.lerp_to_gamma(if fg == INK { PINK } else { fg }, light);
        let moved = tween(&ctx, Id::unique("wrapped-moved"), all as u8 as f32, if v.still { 0. } else { 0.5 }, |x| x);
        let (side, low) = if v.phone { (16., v.h - 18. - 24.) } else { ((v.w * 0.026).max(20.), v.h - (v.h * 0.034).max(18.) - 23.) };
        // Out again at any time, also from the opening.
        let x = v.to(if v.phone { pos2(v.w - 36., v.top + 64.) } else { pos2(v.w - 34., 34.) });
        if all {
            lifted(ui, x);
        }
        if round(ui, "wrapped-x", x, icon!("x"), light, 0.5 + 0.5 * seen) {
            return self.close(&ctx, now);
        }
        if seen <= 0. {
            return;
        }
        if !on {
            // On their way out.
            ui.visuals_mut().disabled_alpha = 1.;
            ui.disable();
        }
        ui.set_opacity(seen);
        let mut sound = pos2(side + if v.phone { 20. } else { 7. }, low);
        let place = if v.still || v.phone { 1. } else { smooth((moved * 2. - 1.).abs()) };
        if moved > 0.5 && !v.phone {
            // Down there are the cards.
            sound = v.from(overview::buttons(ui, v, Vec2::ZERO).1[0].left_center()) - vec2(overview::SOUND - 20., 0.);
        }
        ui.set_opacity(seen * place);
        if all && v.phone {
            lifted(ui, v.to(sound));
        } else if all {
            // The slider needs a ground of its own over the cards.
            let r = Rect::from_min_max(v.to(sound - vec2(20., 20.)), v.to(sound + vec2(134., 20.)));
            shadow(ui.painter(), r, rad(20.), 6, 20, 150);
            ui.painter().rect_filled(r, rad(20.), INK);
        }
        if round(ui, "wrapped-mute", v.to(sound), if self.muted || self.volume <= 0. { icon!("vmute") } else if self.volume < 0.35 { icon!("vlo") } else { icon!("vhi") }, light, 1.) {
            self.mute();
        }
        if !crate::phone::is_phone() && !(v.phone && self.page() == Page::All) {
            self.slider(ui, Rect::from_center_size(v.to(sound + vec2(82., 0.)), vec2(100., 32.)), fg);
        }
        let more = 1. - moved;
        ui.set_opacity(seen * more);
        if more > 0. {
            let label = if self.asks() { "Skip" } else { "Next" };
            let size = if v.phone { 18. } else { (v.u * 0.024).clamp(16., 22.) };
            let w = tween(&ctx, Id::unique("wrapped-next-w"), text_w(ui.painter(), label, font_w(size, Weight::Bold)) + size * 2.7, 0.25, ease_out);
            let r = Rect::from_min_size(v.to(pos2(v.w - side - w, low - size * 1.2)), vec2(w, size * 2.4));
            if pill(ui, "wrapped-next", r, label, size, light) && !all {
                self.go(self.at + 1, v, now, dt);
            }
            let share = tween(&ctx, Id::unique("wrapped-share-in"), (self.at > 0 && !self.asks()) as u8 as f32, 0.25, ease_out);
            ui.set_opacity(seen * more * share);
            if share > 0. {
                let w = text_w(ui.painter(), "Share", font_w(size, Weight::Bold)) + size * 2.7;
                if pill(ui, "wrapped-share-page", Rect::from_min_size(pos2(r.min.x - 10. - w, r.min.y), vec2(w, r.height())), "Share", size, light) && !all && share > 0.5 {
                    self.open_share(&ctx, now);
                }
            }
        }
        ui.set_opacity(seen);
        let n = self.pages.len();
        for i in 0..n {
            let r = if v.phone {
                let w = (v.w - 24.) / n as f32;
                Rect::from_min_size(v.to(pos2(12. + w * i as f32, v.top + 4.)), vec2(w, 40.))
            } else {
                Rect::from_min_size(v.to(pos2(0., v.h / 2. + (i as f32 - n as f32 / 2.) * 25.)), vec2(44., 25.))
            };
            let hit = press(ui, ("wrapped-dot", i), r);
            let k = tween(&ctx, hit.id.with("on"), (i == self.at) as u8 as f32, 0.45, ease_out);
            let over = if hit.hovered() { 0.3 } else { 0. };
            let c = fg.gamma_multiply((0.4 + over + 0.6 * k).min(1.));
            let bar = if v.phone {
                Rect::from_center_size(r.center(), vec2(6. + 12. * k, 6. + 2. * k))
            } else {
                Rect::from_min_size(pos2(r.min.x + 12., r.center().y - 3. - 1.5 * k), vec2(10. + 14. * k, 6. + 3. * k))
            };
            ui.painter().rect_filled(bar, rad(5.), c);
            if hit.clicked() {
                self.go(i, v, now, dt);
            }
        }
    }
}

/// Where the logo sits on the first page.
fn logo_up(v: &View) -> Pos2 {
    pos2(v.w / 2., if v.phone { v.h - 172. - v.w * 0.13 } else { v.h * 0.715 })
}

/// A button in the page's own two colours; `light` on a dark page.
pub(crate) fn pill(ui: &Ui, key: &str, r: Rect, label: &str, size: f32, light: f32) -> bool {
    let (hit, from) = (press(ui, key, r), mark(ui));
    let (bg, fg) = (INK.lerp_to_gamma(PINK, light), PINK.lerp_to_gamma(INK, light));
    ui.painter().rect_filled(r, rad(r.height() / 2.), bg.lerp_to_gamma(fg, if hit.hovered() { 0.1 } else { 0. }));
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, font_w(size, Weight::Bold), fg);
    squish(ui, from, r.center(), 1. - 0.06 * held(ui, &hit));
    hit.clicked()
}

/// The shadow under a round button that the board scrolls below.
fn lifted(ui: &Ui, c: Pos2) {
    shadow(ui.painter(), Rect::from_center_size(c, vec2(40., 40.)), rad(20.), 6, 20, 150);
}

fn round(ui: &Ui, key: &str, c: Pos2, uri: &'static str, light: f32, a: f32) -> bool {
    let r = Rect::from_center_size(c, vec2(44., 44.));
    let (hit, from) = (press(ui, key, r), mark(ui));
    let (bg, fg) = (INK.lerp_to_gamma(PINK, light), PINK.lerp_to_gamma(INK, light));
    let a = if hit.hovered() { 1. } else { a };
    ui.painter().circle_filled(c, 20., bg.gamma_multiply(a));
    icon(ui, uri, c, 18., fg.gamma_multiply(a));
    squish(ui, from, c, 1. - 0.08 * held(ui, &hit));
    hit.clicked()
}

// ---- In the app ----

type Ready = Arc<std::sync::OnceLock<Option<Arc<Facts>>>>;

/// The facts of the year a recap opened today is about, worked out once per log on a thread.
#[derive(Default)]
pub(crate) struct Recap {
    pub(crate) show: Option<Show>,
    facts: Option<(usize, Ready)>,
    /// The last year seen to its end.
    pub(crate) seen: i32,
    /// The last year its banner was seen or a notification sent for.
    pub(crate) told: i32,
    gifts: Arc<std::sync::OnceLock<Vec<crate::data::Item>>>,
}

impl Recap {
    pub(crate) fn new(seen: i32, told: i32) -> Recap {
        Recap { seen, told, ..Default::default() }
    }
}

/// Whether it is time to say that the year is ready: in its season, by day, and only if `known` is not that year yet.
fn due(now: chrono::NaiveDateTime, known: i32) -> bool {
    use chrono::{Datelike, Timelike};
    matches!(now.month(), 12 | 1) && (10..21).contains(&now.hour()) && known < facts::year_of(now.date())
}

impl App {
    /// The year's facts, once they are known and there is enough to tell.
    pub(crate) fn wrapped_facts(&mut self, ctx: &Context) -> Option<Arc<Facts>> {
        self.data.ensure_history(ctx);
        let log = self.data.history.ready()?;
        let key = Arc::as_ptr(&log) as usize;
        if self.recap.facts.as_ref().is_none_or(|f| f.0 != key) {
            let (slot, ctx) = (Ready::default(), ctx.clone());
            self.recap.facts = Some((key, slot.clone()));
            std::thread::spawn(move || {
                let year = facts::year_of(chrono::Local::now().date_naive());
                let _ = slot.set(Facts::new(&log, year).map(Arc::new));
                ctx.request_repaint();
            });
        }
        self.recap.facts.as_ref().and_then(|f| f.1.get()).cloned().flatten()
    }

    /// One quiet notification a year, for whoever has the app in the background and has not come across the banner.
    pub(crate) fn wrapped_notice(&mut self, ctx: &Context) {
        let front = !self.headless && ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if front || !self.opts.notify_events || !due(chrono::Local::now().naive_local(), self.recap.seen.max(self.recap.told)) {
            return;
        }
        let Some(facts) = self.wrapped_facts(ctx) else { return };
        self.recap.told = facts.year;
        crate::notify::send_quiet(&format!("Your {} Wrapped is ready", facts.year), "It's on Home whenever you feel like it.");
    }

    /// The banner, `w` wide from `x` on, once there is enough to tell; on Home (`season`) only while the year is fresh.
    pub(crate) fn wrapped_banner(&mut self, ui: &mut Ui, x: f32, w: f32, season: bool) {
        use chrono::Datelike;
        if season && !matches!(chrono::Local::now().month(), 12 | 1) {
            return;
        }
        let Some(facts) = self.wrapped_facts(ui.ctx()) else { return };
        let h = if crate::phone::is_phone() { (w * 0.5).min(260.) } else { (w * 0.25).clamp(190., 320.) };
        let gap = if crate::phone::is_phone() { 20. } else { 28. };
        let (_, r) = ui.allocate_space(vec2(w, h + gap));
        let r = Rect::from_min_size(pos2(x, r.min.y), vec2(w, h));
        if let Some(s) = &mut self.recap.show {
            // It is out of its place until it has come all the way back, to wherever that is by now.
            if matches!(s.act, Act::Closing(_)) {
                (s.from, s.clip) = (r, ui.clip_rect());
                tween_set(ui.ctx(), banner::hover_id(ui), s.over);
            }
            return;
        }
        if !ui.is_rect_visible(r) {
            return;
        }
        if ui.input(|i| i.viewport().focused.unwrap_or(true)) {
            self.recap.told = facts.year;
        }
        if let Some((over, scale)) = banner::card(ui, r, CORNER, facts.year) {
            let (ctx, clip) = (ui.ctx().clone(), ui.clip_rect());
            self.wrapped_open(&ctx, facts, Rect::from_center_size(r.center(), r.size() * scale));
            if let Some(s) = &mut self.recap.show {
                (s.over, s.clip) = (over, clip);
            }
        }
    }

    /// Opens it out of the card at `from`.
    pub(crate) fn wrapped_open(&mut self, ctx: &Context, facts: Arc<Facts>, from: Rect) {
        if self.recap.show.is_some() {
            return;
        }
        let was = self.pl.playing;
        if was {
            self.pl.toggle(ctx);
        }
        let device = self.opts.output.clone();
        let known = self.recap.seen == facts.year;
        self.recap.gifts = self.data.wrapped_lists(ctx, facts.year);
        let mut show = Show::new(ctx, facts, from, &device, self.engine_volume(), was);
        show.known = known;
        self.recap.show = Some(show);
        tween_set(ctx, Id::unique("wrapped-controls"), 0.);
        if !reduced_motion() {
            crate::onboarding::part(ctx, ctx.input(|i| i.time), ctx.content_rect(), from.center());
        }
    }

    /// Whether it has the screen to itself, or is about to: then the system's bars are away, and back closes it.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) fn wrapped_bare(&self) -> bool {
        self.recap.show.as_ref().is_some_and(|s| !matches!(s.act, Act::Closing(_)))
    }

    #[cfg(feature = "testctl")]
    pub(crate) fn wrapped_test(&mut self, ctx: &Context, what: &str) -> String {
        let (now, v) = (ctx.input(|i| i.time), View::new(ctx.content_rect(), reduced_motion()));
        let Some(facts) = self.wrapped_facts(ctx) else { return "no facts".into() };
        if self.recap.show.is_none() {
            let r = ctx.content_rect();
            self.wrapped_open(ctx, facts, Rect::from_center_size(r.center(), vec2(r.width() * 0.7, 170.)));
        }
        let Some(s) = &mut self.recap.show else { return "none".into() };
        match what {
            "close" => s.close(ctx, now),
            "share" => s.share = Some(share::Share::new(ctx, s, now)),
            "win" => {
                let best = s.facts.quiz.as_ref().and_then(|q| q.iter().position(|q| q.track.id == s.facts.top[0].track.id));
                s.guess(best.unwrap_or(0), &v, now, 0.016);
            }
            "puff" => {
                if let Some(b) = s.air.iter().position(|b| b.ask.big) {
                    s.puff(b, &v, now, 0.016);
                }
            }
            "jolt" => s.hands.iter_mut().for_each(|h| h.swell = 1.),
            n => {
                if let Ok(n) = n.parse() {
                    s.born = f64::MIN;
                    s.go(n, &v, now, 0.016);
                }
            }
        }
        format!("{:?} of {:?}", s.page(), s.pages)
    }

    /// Whether the app itself needs no drawing.
    pub(crate) fn wrapped_covers(&self, ctx: &Context) -> bool {
        let now = ctx.input(|i| i.time);
        self.recap.show.as_ref().is_some_and(|s| s.covers(now))
    }

    pub(crate) fn wrapped(&mut self, ui: &mut Ui, full: Rect) {
        let Some(mut s) = self.recap.show.take() else { return };
        crate::finish::note_solid(full);
        let level = self.engine_volume();
        s.volume = self.volume;
        s.sound.set_volume(level.powi(3));
        s.tune.set_volume(level);
        s.top = if crate::phone::is_phone() { crate::phone::layout::cutout(ui.ctx())[1] } else { 0. };
        if s.act == Act::On && s.page() == Page::All {
            if s.since < f64::MAX {
                self.recap.seen = s.facts.year;
            }
            s.gifts = self.recap.gifts.get().map_or(vec![], |l| l.iter().map(|i| { let (busy, kept) = self.data.claimed(i); Gift { item: i.clone(), busy, kept } }).collect());
        }
        let over = s.show(ui, full);
        if let Some(g) = s.claim.take().and_then(|i| s.gifts.get(i)) {
            self.data.claim(ui.ctx(), &g.item);
        }
        if s.volume != self.volume {
            self.volume = s.volume;
            self.apply_volume();
        }
        if over {
            if s.was_playing && !self.pl.playing {
                self.pl.toggle(ui.ctx());
            }
        } else {
            self.recap.show = Some(s);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_notification_waits_for_the_season_the_day_and_news() {
        let due = |d: &str, known| super::due(format!("{d}:00:00").parse().unwrap(), known);
        assert!(due("2026-12-01T12", 2025) && due("2027-01-20T12", 2025) && due("2027-12-01T12", 2026));
        // Out of season, at night, or known already.
        assert!(!due("2026-11-30T12", 2025) && !due("2026-12-01T02", 2025) && !due("2026-12-01T12", 2026) && !due("2027-01-20T12", 2026));
    }
}
