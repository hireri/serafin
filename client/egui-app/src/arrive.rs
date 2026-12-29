//! How the settings window comes and goes while liquid glass, which has a motion of its own, is off: it grows in, and shrinks
//! back a little quicker. It says where it is after drawing itself, and what it drew is scaled and faded as shapes, so nothing
//! is laid out again. One that stops drawing is played out from its last picture,
//! which takes no clicks: the app under it is live at once.

use crate::phone::motion::{Spring, PAGE, SNAPPY};
use eframe::egui::{emath::TSTransform, epaint::{shape_transform::adjust_colors, ClippedShape}, layers::ShapeIdx, Context, LayerId, Pos2, Ui, Vec2, ViewportId};
use std::cell::RefCell;

struct Popup {
    layer: LayerId,
    /// The first shape of the popup itself; what comes before it (a scrim) only fades.
    from: usize,
    origin: Pos2,
    /// How small it starts.
    small: f32,
    /// 0 gone .. 1 there.
    k: Spring,
    screen: Vec2,
    /// Drawn this frame, and what it drew then.
    live: bool,
    last: Vec<ClippedShape>,
}

thread_local! {
    static POPUPS: RefCell<Vec<Popup>> = const { RefCell::new(Vec::new()) };
}

/// A popup has drawn itself on `ui`'s layer from the shape `from` on; it grows out of `origin`, starting at `small` of its size.
pub fn popup(ui: &Ui, from: ShapeIdx, origin: Pos2, small: f32) {
    if crate::glass::liquid_on() || crate::phone::is_phone() || ui.ctx().viewport_id() != ViewportId::ROOT {
        return;
    }
    let (layer, screen) = (ui.layer_id(), ui.ctx().content_rect().size());
    POPUPS.with_borrow_mut(|all| {
        let i = all.iter().position(|p| p.layer == layer).unwrap_or_else(|| {
            all.push(Popup { layer, from: 0, origin, small, k: Spring::new(0., PAGE.0, PAGE.1), screen, live: false, last: Vec::new() });
            all.len() - 1
        });
        let p = &mut all[i];
        // The same menu asked for somewhere else is a new one.
        if p.screen == screen && p.origin.distance(origin) > 24. {
            p.k = Spring::new(0., PAGE.0, PAGE.1);
        }
        (p.from, p.origin, p.small, p.screen, p.live) = (from.0, origin, small, screen, true);
    });
}

/// Once a frame, after everything is drawn.
pub fn finish(ctx: &Context) {
    if ctx.viewport_id() != ViewportId::ROOT {
        return;
    }
    let dt = ctx.input(|i| i.stable_dt).min(0.032);
    POPUPS.with_borrow_mut(|all| {
        if crate::glass::liquid_on() || crate::gfx::reduced_motion() {
            return all.clear();
        }
        let mut moving = false;
        all.retain_mut(|p| {
            let live = std::mem::take(&mut p.live);
            p.k.to = live as u8 as f32;
            (p.k.k, p.k.c) = if live { PAGE } else { SNAPPY };
            p.k.step(dt);
            let k = p.k.x.clamp(0., 1.);
            moving |= !p.k.settled();
            if !live && k < 0.01 {
                return false;
            }
            let tf_want = ctx.graphics_mut(|g| {
                let list = g.entry(p.layer);
                if live {
                    p.last.clear();
                    p.last.extend(list.all_entries().cloned());
                } else {
                    for s in &p.last {
                        list.add(s.clip_rect, s.shape.clone());
                    }
                }
                if k < 1. {
                    let end = list.next_idx();
                    let s = p.small + (1. - p.small) * k;
                    let from = p.from.min(end.0);
                    let tf = TSTransform::new(p.origin.to_vec2() * (1. - s), s);
                    list.transform_after_rounding_range(ShapeIdx(from), end, tf);
                    // Solid well before it is full size, so the growth reads as the thing itself moving.
                    let a = (k * 1.5).min(1.);
                    for i in 0..end.0 {
                        list.mutate_shape(ShapeIdx(i), |c| adjust_colors(&mut c.shape, move |col| *col = col.gamma_multiply(a)));
                    }
                    Some((from..end.0, tf))
                } else {
                    None
                }
            });
            if let Some((range, tf)) = tf_want {
                crate::glass::transform_want(ctx, p.layer, range, tf);
            }
            true
        });
        if moving {
            ctx.request_repaint();
        }
    });
}
