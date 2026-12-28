//! Phone UI: push navigation for settings pages, album and artist pages. Pages slide in from the right over whatever is below (no scrim) and back pops.
//! The Android back press goes to [`Nav::back`], which says whether it consumed it.

use super::{
    corners,
    motion::{self, Spring},
    scroll,
};
use crate::theme::Theme;
use eframe::egui::{vec2, Color32, Id, Rect, Sense, Ui, UiBuilder};

/// How far the page underneath is shifted when fully covered, as a share of the width, and how dark it gets (black alpha).
pub const PARALLAX: f32 = 0.3;
pub const DIM: f32 = 110.;

/// Offset of the page underneath a slide at `x` (0 covered .. 1 revealed).
pub fn under_dx(x: f32, w: f32) -> f32 {
    -(1. - x.clamp(0., 1.)) * PARALLAX * w
}

/// The shade over the page underneath a slide at `x`.
pub fn shade(x: f32) -> Color32 {
    Color32::from_black_alpha((DIM * (1. - x.clamp(0., 1.))) as u8)
}

pub struct Nav<P> {
    pages: Vec<P>,
    /// Page sliding out after a pop.
    leaving: Option<P>,
    /// A page still leaving when another was opened: it carries on out by itself.
    ghost: Option<(P, Spring)>,
    fresh: bool,
    /// The next frame restarts the slide at rest (a pop that cut a page still leaving short).
    snap: bool,
}

impl<P> Default for Nav<P> {
    fn default() -> Self {
        Nav { pages: Vec::new(), leaving: None, ghost: None, fresh: false, snap: false }
    }
}

impl<P: PartialEq> Nav<P> {
    pub fn push(&mut self, p: P) {
        self.pages.push(p);
        self.fresh = true;
    }

    /// Pops the top page; false when the stack is empty. A page still sliding out is finished at once, so back never waits on an animation.
    pub fn pop(&mut self) -> bool {
        if self.leaving.take().is_some() {
            self.snap = true;
        }
        self.leaving = self.pages.pop();
        self.leaving.is_some()
    }

    /// Back press: true when it was consumed by a page.
    pub fn back(&mut self) -> bool {
        self.pop()
    }

    pub fn top(&self) -> Option<&P> {
        self.pages.last()
    }

    pub fn depth(&self) -> usize {
        self.pages.len()
    }

    /// Draws the root (`f` gets `None`) and the pages pushed over it. `held`: a back swipe drags the top page to this share of the width.
    pub fn show(&mut self, ui: &mut Ui, t: &Theme, id: Id, rect: Rect, held: Option<f32>, mut f: impl FnMut(&mut Ui, Option<&mut P>)) {
        let ctx = ui.ctx().clone();
        let sp = id.with("x");
        let w = rect.width();
        // A swipe during a pop finishes that page at once, as a second back press does.
        if held.is_some() && self.leaving.take().is_some() {
            self.snap = true;
        }
        let n = self.pages.len();
        // Level 0 is the root, level i the i-th page.
        let mut page = |ui: &mut Ui, level: usize, p: Option<&mut P>, dx: f32, live: bool| {
            let r = rect.translate(vec2(dx, 0.));
            let mut c = ui.new_child(UiBuilder::new().max_rect(r));
            c.set_clip_rect(r.intersect(rect));
            c.painter().rect_filled(r, 0., t.s0);
            let outer = scroll::inert(c.ctx());
            let was = scroll::set_inert(c.ctx(), outer || !live);
            scroll::mute(&mut c);
            // Registered first so the page's own widgets win, and nothing below gets the touches.
            if live {
                c.interact(r, id.with(("block", level)), Sense::click_and_drag());
            }
            f(&mut c, p);
            scroll::set_inert(c.ctx(), was);
        };
        if n == 0 && self.leaving.is_none() {
            ctx.data_mut(|d| d.remove::<Spring>(sp));
            self.snap = false;
            return page(ui, 0, None, 0., true);
        }
        if std::mem::take(&mut self.fresh) {
            // Starts off-screen unless a page was still leaving, in which case it keeps its position and turns back.
            // The page still leaving turns back if it is the one opened again; another comes in while it finishes.
            let was = ctx.data(|d| d.get_temp::<Spring>(sp)).zip(self.leaving.take());
            let x = match was {
                Some((s, p)) if self.pages.last() == Some(&p) => s.x,
                Some((s, p)) => {
                    self.ghost = Some((p, s));
                    1.
                }
                None => 1.,
            };
            ctx.data_mut(|d| d.insert_temp(sp, Spring::new(x, motion::P.0, motion::P.1)));
        }
        if std::mem::take(&mut self.snap) {
            ctx.data_mut(|d| d.insert_temp(sp, Spring::new(0., motion::P.0, motion::P.1)));
        }
        let x = motion::drag_by(&ctx, sp, held, if self.leaving.is_some() { 1. } else { 0. }, motion::PAGE);
        // The page being arrived at takes touches at once; under a finger neither does.
        let popping = self.leaving.is_some();
        // The level that is sliding, over the one below it.
        let top = if self.leaving.is_some() { n + 1 } else { n };
        if x > 0.001 {
            let under = top - 1;
            let dx = under_dx(x, w);
            page(ui, under, under.checked_sub(1).map(|i| &mut self.pages[i]), dx, popping);
            ui.painter().rect_filled(rect, 0., shade(x));
        }
        // A moving page has the screen's corners.
        let over = ui.painter().with_clip_rect(rect);
        let moved = rect.translate(vec2(x * w, 0.));
        let cut = if x > 0.001 { corners::save(&over, moved) } else { None };
        if x > 0.001 {
            crate::glass::new_layer(&ctx);
        }
        match self.leaving.as_mut() {
            Some(p) => page(ui, top, Some(p), x * w, false),
            None => page(ui, top, self.pages.last_mut(), x * w, held.is_none()),
        }
        corners::restore(&over, moved, cut);
        if x >= 0.999 && self.leaving.take().is_some() && n > 0 {
            // The page arrived at is the top one now, at rest; left where it is, the slide would bring it in again.
            ctx.data_mut(|d| d.insert_temp(sp, Spring::new(0., motion::P.0, motion::P.1)));
        }
        if let Some((p, s)) = self.ghost.as_mut() {
            s.to = 1.;
            s.step(ctx.input(|i| i.unstable_dt));
            if s.x >= 0.999 || crate::gfx::reduced_motion() {
                self.ghost = None;
            } else {
                let dx = s.x * w;
                let moved = rect.translate(vec2(dx, 0.));
                let cut = corners::save(&over, moved);
                page(ui, top + 1, Some(p), dx, false);
                corners::restore(&over, moved, cut);
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pop that ends a swipe goes on from the finger.
    #[test]
    fn a_released_swipe_slides_the_rest_of_the_way() {
        let ctx = eframe::egui::Context::default();
        let (id, mut nav, mut frame) = (Id::unique("nav-swipe"), Nav::<u8>::default(), 0.);
        let mut run = |nav: &mut Nav<u8>, held: Option<f32>| {
            frame += 1. / 60.;
            let input = eframe::egui::RawInput { time: Some(frame), screen_rect: Some(Rect::from_min_size(Default::default(), vec2(400., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| nav.show(ui, &Theme::new(30., 0.1, 0.01, true), id, Rect::from_min_size(Default::default(), vec2(400., 800.)), held, |_, _| {}));
            out.textures_delta.clear();
            ctx.data(|d| d.get_temp::<Spring>(id.with("x"))).map_or(0., |s| s.x)
        };
        nav.push(1);
        (0..200).for_each(|_| drop(run(&mut nav, None)));
        run(&mut nav, Some(0.4));
        nav.pop();
        let x = run(&mut nav, None);
        assert!(x > 0.3 && x < 0.99, "{x}");
    }

    /// Going back to a page that itself lies over another ends with it at rest, not sliding in a second time.
    #[test]
    fn popping_a_second_level_page_slides_once() {
        let ctx = eframe::egui::Context::default();
        let (id, mut nav, mut frame) = (Id::unique("nav-test"), Nav::<u8>::default(), 0.);
        let mut run = |nav: &mut Nav<u8>, frames: usize| {
            let mut xs = vec![];
            for _ in 0..frames {
                frame += 1. / 60.;
                let input = eframe::egui::RawInput { time: Some(frame), screen_rect: Some(Rect::from_min_size(Default::default(), vec2(400., 800.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| nav.show(ui, &Theme::new(30., 0.1, 0.01, true), id, Rect::from_min_size(Default::default(), vec2(400., 800.)), None, |_, _| {}));
                out.textures_delta.clear();
                xs.push(ctx.data(|d| d.get_temp::<Spring>(id.with("x"))).map_or(0., |s| s.x));
            }
            xs
        };
        nav.push(1);
        run(&mut nav, 120);
        nav.push(2);
        run(&mut nav, 120);
        nav.pop();
        let xs = run(&mut nav, 120);
        // Out to the edge, then at rest: a value on the way back down would be the page sliding in again.
        let back = xs.windows(2).find(|w| w[1] < w[0]).expect("the slide ends");
        assert_eq!(back[1], 0., "{xs:?}");
    }
}
