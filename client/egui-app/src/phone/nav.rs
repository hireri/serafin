//! Phone UI: push navigation for settings pages, album and artist pages. Pages slide in from the right over whatever is below (no scrim) and back pops.
//! The Android back press goes to [`Nav::back`], which says whether it consumed it.

use super::motion::{self, Spring};
use crate::theme::Theme;
use eframe::egui::{vec2, Id, Rect, Sense, Ui, UiBuilder};

pub struct Nav<P> {
    pages: Vec<P>,
    /// Page sliding out after a pop.
    leaving: Option<P>,
    fresh: bool,
    /// The next frame restarts the slide at rest (a pop that cut a page still leaving short).
    snap: bool,
}

impl<P> Default for Nav<P> {
    fn default() -> Self {
        Nav { pages: Vec::new(), leaving: None, fresh: false, snap: false }
    }
}

impl<P> Nav<P> {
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

    pub fn depth(&self) -> usize {
        self.pages.len()
    }

    pub fn top(&self) -> Option<&P> {
        self.pages.last()
    }

    /// Draws the open pages over `rect` (nothing when empty). `f` paints one page into its ui.
    pub fn show(&mut self, ui: &mut Ui, t: &Theme, id: Id, rect: Rect, mut f: impl FnMut(&mut Ui, &mut P)) {
        let ctx = ui.ctx().clone();
        let sp = id.with("x");
        if self.pages.is_empty() && self.leaving.is_none() {
            ctx.data_mut(|d| d.remove::<Spring>(sp));
            self.snap = false;
            return;
        }
        if std::mem::take(&mut self.fresh) {
            // Starts off-screen unless a page was still leaving, in which case it keeps its position and turns back.
            let x = ctx.data(|d| d.get_temp::<Spring>(sp)).filter(|_| self.leaving.is_some()).map_or(1., |s| s.x);
            ctx.data_mut(|d| d.insert_temp(sp, Spring::new(x, motion::P.0, motion::P.1)));
        }
        if std::mem::take(&mut self.snap) {
            ctx.data_mut(|d| d.insert_temp(sp, Spring::new(0., motion::P.0, motion::P.1)));
        }
        let x = motion::tick(&ctx, sp, if self.leaving.is_some() { 1. } else { 0. }, motion::P);
        let w = rect.width();
        let page = |ui: &mut Ui, p: &mut P, dx: f32, f: &mut dyn FnMut(&mut Ui, &mut P)| {
            let r = rect.translate(vec2(dx, 0.));
            let mut c = ui.new_child(UiBuilder::new().max_rect(r));
            c.set_clip_rect(r.intersect(rect));
            c.painter().rect_filled(r, 0., t.s0);
            // Registered first so the page's own widgets win, and nothing below gets the touches.
            c.interact(r, id.with("block"), Sense::click_and_drag());
            f(&mut c, p);
        };
        if x > 0.001 || self.leaving.is_some() {
            let n = self.pages.len();
            if self.leaving.is_some() && n > 0 {
                page(ui, &mut self.pages[n - 1], 0., &mut f);
            } else if n >= 2 {
                page(ui, &mut self.pages[n - 2], 0., &mut f);
            }
        }
        if let Some(p) = self.leaving.as_mut() {
            page(ui, p, x * w, &mut f);
            if x >= 0.999 {
                self.leaving = None;
            }
        } else if let Some(p) = self.pages.last_mut() {
            page(ui, p, x * w, &mut f);
        }
    }
}
