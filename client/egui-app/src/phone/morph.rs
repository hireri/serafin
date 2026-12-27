//! Phone UI: the tapped cover flies into the new page's header while the pages slide, and back again.
//!
//! Positions are never remembered, only which card was tapped. Both pages are drawn every frame of a slide, so each draws its
//! cover as usual and notes where it landed and which shapes it was; after both, those shapes are blanked and one copy is
//! painted between the two places. So a card that has moved is followed, exactly one copy exists in every frame, and with
//! either end missing nothing is blanked and the pages simply slide.

use crate::app::App;
use crate::gfx::{cover_texture, crop_uv, shadow};
use eframe::egui::{self, layers::ShapeIdx, Color32, Context, CornerRadius, Id, Rect, Ui, Vec2};
use std::ops::Range;

/// What was tapped to open a page: the list it was in and the item.
#[derive(Clone, PartialEq)]
pub struct Origin {
    list: Id,
    item: String,
    pub url: Option<String>,
    badge: Option<&'static str>,
}

#[derive(Clone)]
struct Seen {
    list: Id,
    item: String,
    rect: Rect,
    corners: CornerRadius,
    shapes: Range<usize>,
    /// Header only: its own picture and how far that has faded in.
    over: Option<(String, f32)>,
    /// Header only: the page colour its picture dissolves into, and whether to the right as well (`dissolve`).
    into: Option<(Color32, bool)>,
}

#[derive(Clone, Default)]
struct Log {
    on: bool,
    cards: Vec<Seen>,
    hero: Option<Seen>,
}

fn key() -> Id {
    Id::NULL.with("phone-morph")
}

fn list_id(list: &str) -> Id {
    Id::NULL.with(("morph-list", list))
}

fn recording(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Log>(key())).is_some_and(|l| l.on)
}

pub(crate) fn next(ui: &Ui) -> usize {
    let layer = ui.layer_id();
    ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0))
}

/// Draws through `paint`; during a slide, also notes the shapes it added.
fn noted(ui: &Ui, paint: impl FnOnce()) -> Option<Range<usize>> {
    if !recording(ui.ctx()) {
        paint();
        return None;
    }
    let a = next(ui);
    paint();
    Some(a..next(ui))
}

/// A cover that can be flown from: `list` names the shelf or grid, so the same item elsewhere is not mistaken for it.
pub fn card(ui: &Ui, list: &str, item: &str, rect: Rect, corners: CornerRadius, paint: impl FnOnce()) {
    if let Some(shapes) = noted(ui, paint) {
        let seen = Seen { list: list_id(list), item: item.into(), rect, corners, shapes, over: None, into: None };
        ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Log>(key()).cards.push(seen));
    }
}

/// Melts the foot of the picture in `band` into `to`, and its right side too when `right`; `k` is how far that has come.
pub(super) fn dissolve(p: &egui::Painter, band: Rect, (to, right): (Color32, bool), k: f32) {
    let to = to.gamma_multiply(k);
    // Gone just above the picture's own edge, which would otherwise show as a line.
    let gone = band.max.y - band.height() * 0.06;
    crate::gfx::fade_soft(p, Rect::from_min_max(egui::pos2(band.min.x, band.min.y + band.height() * 0.35), egui::pos2(band.max.x, gone)), to, false);
    p.rect_filled(band.with_min_y(gone), 0., to);
    if right {
        crate::gfx::fade_soft(p, band.with_min_x(band.max.x - band.width() * 0.5), to, true);
    }
}

/// Corner radius of a header's cover that floats clear of the edges.
pub const FRAME_R: f32 = 16.;
/// The shadow under it.
const FRAME_SHADOW: u8 = 77;

pub fn frame_shadow(p: &egui::Painter, rect: Rect) {
    shadow(p, rect, crate::gfx::rad(FRAME_R), 12, 36, FRAME_SHADOW);
}

/// A page header's cover. `over`: its own picture and opacity, laid over the one flown in. `into`: see `dissolve`.
pub fn hero(ui: &Ui, rect: Rect, corners: CornerRadius, over: Option<(String, f32)>, into: Option<(Color32, bool)>, paint: impl FnOnce()) {
    let paint = || {
        paint();
        if let Some(i) = into {
            dissolve(ui.painter(), rect, i, 1.);
        }
    };
    if let Some(shapes) = noted(ui, paint) {
        let seen = Seen { list: Id::NULL, item: String::new(), rect, corners, shapes, over, into };
        ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Log>(key()).hero = Some(seen));
    }
}

/// Call before drawing the page underneath.
pub fn begin(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(key(), Log { on: true, ..Default::default() }));
}

/// Call between the two pages: what the one underneath drew, forgetting any header of its own.
pub struct Under(Vec<Seen>);

pub fn between(ctx: &Context) -> Under {
    ctx.data_mut(|d| {
        let l = d.get_temp_mut_or_default::<Log>(key());
        l.hero = None;
        Under(std::mem::take(&mut l.cards))
    })
}

/// The tapped card among those drawn: the same one if it is still there, else the same item wherever it moved to.
fn pick<'a, T>(all: &'a [T], list: Id, item: &str, of: impl Fn(&T) -> (Id, &str)) -> Option<&'a T> {
    all.iter().find(|c| of(c) == (list, item)).or_else(|| all.iter().find(|c| of(c).1 == item))
}

fn picture(ui: &Ui, url: &str, rect: Rect, corners: CornerRadius, size: Vec2, alpha: f32) {
    // One size for the whole flight: asking for each in-between size would fetch a dozen pictures.
    let Some(tex) = cover_texture(ui.ctx(), url, size) else { return };
    let uv = crop_uv(tex.size.x / tex.size.y, rect.width() / rect.height());
    egui::Image::new(tex).fit_to_exact_size(rect.size()).uv(uv).corner_radius(corners).tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, rect);
    crate::gfx::glint(ui, rect, corners, Color32::WHITE.gamma_multiply(alpha));
}

impl App {
    /// Call just before opening a page from a cover.
    pub(crate) fn morph_from(&mut self, list: &str, item: &str, url: Option<&str>, badge: Option<&'static str>) {
        self.next_origin = Some(Origin { list: list_id(list), item: item.into(), url: url.map(str::to_owned), badge });
    }

    /// Call after both pages are drawn. `x`: 0 the top page rests .. 1 it is gone; `under_dx`, `top_dx`: where they were drawn.
    /// `view` is what shows of the pages between the bars.
    pub(crate) fn morph_fly(&mut self, ui: &mut Ui, view: Rect, under: Under, origin: Option<&Origin>, x: f32, under_dx: f32, top_dx: f32) {
        let ctx = ui.ctx().clone();
        let hero = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Log>(key()))).hero;
        let (Some(o), Some(hero)) = (origin, hero) else { return };
        let Some(card) = pick(&under.0, o.list, &o.item, |c| (c.list, c.item.as_str())) else { return };
        let from = card.rect.translate(egui::vec2(-under_dx, 0.));
        let to = hero.rect.translate(egui::vec2(-top_dx, 0.));
        // A header scrolled away, or a card off screen, has nothing to give or take.
        if !view.contains(to.center()) || !view.intersects(from) {
            return;
        }
        let layer = ui.layer_id();
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in card.shapes.clone().chain(hero.shapes.clone()) {
                list.reset_shape(ShapeIdx(i));
            }
        });
        let k = x.clamp(0., 1.);
        let rect = Rect::from_min_max(to.min.lerp(from.min, k), to.max.lerp(from.max, k));
        let mix = |a: u8, b: u8| egui::lerp(a as f32..=b as f32, k).round() as u8;
        let (mut a, b) = (hero.corners, card.corners);
        // A full-width header's square top would cut across the sliding page's round corners; at rest the screen hides it.
        if matches!(hero.into, Some((_, false))) {
            (a.nw, a.ne) = (super::layout::corner(&ctx).round() as u8, super::layout::corner(&ctx).round() as u8);
        }
        let corners = CornerRadius { nw: mix(a.nw, b.nw), ne: mix(a.ne, b.ne), sw: mix(a.sw, b.sw), se: mix(a.se, b.se) };
        let fly = App::region(ui, view);
        let start = next(ui);
        // One hairline for the whole flight, not one from each picture laid on another.
        crate::gfx::no_glint(&ctx, true);
        if to.width() >= 64. {
            // Lifted midway; a framed cover comes to rest on the shadow it has there.
            let lifted = 80. * 4. * k * (1. - k);
            let framed = hero.into.is_none() && a == crate::gfx::rad(FRAME_R);
            let (dy, blur, rest) = if framed { (12, 36, FRAME_SHADOW as f32 * (1. - k)) } else { (8, 24, 0.) };
            shadow(fly.painter(), rect, corners, dy, blur, lifted.max(rest) as u8);
        }
        if o.badge.is_some() {
            self.thumb_l(&fly, o.url.as_deref(), rect, corners.nw as f32, false, o.badge);
        } else {
            let pic_size = to.size().max(from.size());
            self.thumb(&fly, None, rect, corners.nw as f32);
            if let Some(u) = &o.url {
                picture(&fly, u, rect, corners, pic_size, 1.);
            }
            if let Some((u, alpha)) = &hero.over {
                picture(&fly, u, rect, corners, pic_size, alpha * (1. - k));
            }
        }
        crate::gfx::no_glint(&ctx, false);
        if let Some(i) = hero.into {
            dissolve(fly.painter(), rect, i, (1. - k) * (1. - k));
        }
        // A full-width header has no edge at rest, so it comes in as the card is neared instead of on arrival.
        crate::gfx::glint(&fly, rect, corners, Color32::WHITE.gamma_multiply(if hero.into.is_some() { k } else { 1. }));
        // Into the header's own place in the page, so the title and buttons over the picture stay over it.
        if !hero.shapes.is_empty() {
            let end = next(ui);
            ctx.graphics_mut(|g| {
                let list = g.entry(layer);
                let flown = list.all_entries().skip(start).map(|c| c.shape.clone()).collect();
                (start..end).for_each(|i| list.reset_shape(ShapeIdx(i)));
                list.set(ShapeIdx(hero.shapes.start), view, egui::Shape::Vec(flown));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_tapped_card_wherever_it_went() {
        let (a, b) = (list_id("a"), list_id("b"));
        fn of<'a>(c: &'a (Id, &'static str, u8)) -> (Id, &'a str) {
            (c.0, c.1)
        }
        let all = [(b, "x", 1), (a, "y", 2), (a, "x", 3)];
        assert_eq!(pick(&all, a, "x", of).map(|c| c.2), Some(3));
        assert_eq!(pick(&all[..2], a, "x", of).map(|c| c.2), Some(1));
        assert_eq!(pick(&all, a, "gone", of).map(|c| c.2), None);
    }
}
