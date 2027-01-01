//! Generic popup menu: rounded surface with shadow, items with leading icon or trailing check, headings, dividers, segmented icon rows.
//! Caller owns the `open` flag (toggle it from the anchor button); the menu closes itself on Esc or a press outside it.
//! It stays open after a pick so radio-style menus can show the change; set `open = false` to close on pick.

#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::rfd;
use crate::tip::Tip;
use crate::app::{App, Route};
use crate::data::{self, Credit, State, Track};
use crate::gfx::*;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Area, Context, Id, Key, Order, Rect, Sense};

const W: f32 = 232.;
const ROSE: egui::Color32 = egui::Color32::from_rgb(0xff, 0x9f, 0xb4);

/// What a right-click menu is for. Set `App::ctx_menu = Some((pointer, target))` on `secondary_clicked()`; `App::context_menu` draws it.
#[derive(Clone)]
pub enum Target {
    /// A song (track row, song card, the player's current song).
    Track(Track),
    /// A song listed on a playlist page the user can edit: a song menu plus "Remove from this playlist" (the playlist's id).
    PlTrack(Track, String),
    /// An album, playlist (YouTube or Spotify) or artist; `r#type` says which.
    Item(data::Item),
    /// Entry `i` of the play queue.
    Queue(usize),
    /// Several songs picked in a table, and the editable playlist the page lists, if any.
    Tracks(Vec<Track>, Option<String>),
    /// The visualizer's style picker, from right-clicking a visualizer button.
    VizStyle,
    /// How a song list is sorted; the choice is kept in egui's memory under this id.
    Sort(egui::Id),
}

#[derive(Clone)]
pub enum Item<'a> {
    Heading(&'a str),
    Divider,
    /// (id, label, checked): radio-style row, checkmark on the right.
    Check(usize, &'a str, bool),
    /// (id, label, leading icon).
    Action(usize, &'a str, Option<&'static str>),
    /// Icon-only toggle row: (id, icon, tooltip, selected).
    Seg(&'a [(usize, &'static str, &'a str, bool)]),
    /// Strip of side-by-side actions: (id, icon, short label).
    Quick(Vec<(usize, &'static str, &'static str)>),
    /// A row with subtext, led by the picture at the URL, or the icon without one: (id, label, subtext, icon, picture).
    /// An empty URL is a picture still being looked up.
    Rich(usize, &'a str, String, &'static str, Option<String>),
    /// A row with a picture and subtext, and a tick when chosen: (id, label, subtext, picture, checked).
    Pick { id: usize, label: &'a str, sub: String, art: Option<String>, on: bool, dim: bool, round: bool },
    /// Things that can't be picked now: how many and why, beside a fan of their covers.
    Stack(String, String, Vec<Option<String>>),
    /// A choice led by its logo (at a size), with a tick when chosen; one with an `off` can't be picked, and says why.
    Source { id: usize, label: String, logo: (&'static str, f32), on: bool, off: Option<String> },
    /// A row of round choices without labels: (id, picture, icon shown without one, tooltip, destructive).
    Strip(Vec<(usize, Option<String>, &'static str, String, bool)>),
}

/// Blocking: lets the user pick an image file.
pub(crate) fn ask_image() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().set_title("Choose an image").add_filter("Image", &["jpg", "jpeg", "png", "webp"]).pick_file()
}

fn height(i: &Item) -> f32 {
    match i {
        Item::Heading(_) => 26.,
        Item::Divider => 9.,
        Item::Check(..) | Item::Action(..) | Item::Source { .. } => 35.,
        Item::Seg(_) => 46.,
        Item::Quick(_) => 56.,
        Item::Rich(..) | Item::Pick { .. } | Item::Stack(..) => 45.,
        Item::Strip(_) => 52.,
    }
}

/// Draws the menu with its top-left near `at` (clamped on screen, flipped upward if it would overflow the bottom).
/// `keep` is a rect whose presses don't count as "outside" (the anchor button, which toggles `open` itself).
/// Returns the id of the item clicked this frame.
pub fn show(ctx: &Context, t: &Theme, id: &'static str, open: &mut bool, at: egui::Pos2, keep: Rect, items: &[Item]) -> Option<usize> {
    show_sized(ctx, t, id, open, at, keep, items, W)
}

/// [`show`] at a width of its own, for menus whose few short labels would swim in the usual one.
pub fn show_sized(ctx: &Context, t: &Theme, id: &'static str, open: &mut bool, at: egui::Pos2, keep: Rect, items: &[Item], width: f32) -> Option<usize> {
    let phone = crate::phone::is_phone();
    let liquid = crate::glass::liquid_on();
    let use_morph = !phone;
    if !use_morph && !*open {
        return None;
    }
    let full = 12. + items.iter().map(height).sum::<f32>();
    let scr = ctx.content_rect();
    // A list longer than the window (many playlists) scrolls inside it.
    let h = full.min(scr.height() - 16.);
    let mut pos = at;
    if pos.y + h > scr.max.y - 8. {
        pos.y = (at.y - h - 12.).max(scr.min.y + 8.);
    }
    pos.x = pos.x.min(scr.max.x - width - 8.).max(8.);
    let rect = Rect::from_min_size(pos, vec2(width, h));
    let morph_id = Id::unique(id);
    let cache_id = morph_id.with("last_morph");
    let outer_r = if liquid { 18. } else { 14. };
    let row_r = if liquid { 12. } else { 8. };
    let morph = if use_morph {
        let anchor = if keep.is_positive() { keep } else { Rect::from_center_size(at, vec2(18., 18.)) };
        if *open {
            ctx.data_mut(|d| d.insert_temp(cache_id, (anchor, rect)));
        }
        let m = crate::liquid::popup_morph(ctx, morph_id, *open, anchor, rect, outer_r);
        if !*open && !m.live {
            return None;
        }
        Some(m)
    } else {
        None
    };
    let mut picked = None;
    if *open {
        crate::phone::scroll::block(ctx, scr, true);
        crate::modal::popup(ctx, rect);
    }
    let area_pos = morph.map_or(pos, |m| m.rect.min);
    let scroll_id = morph_id.with("scroll");
    // A press on a dialog the menu hangs from would raise that over it.
    ctx.move_to_top(egui::LayerId::new(Order::Foreground, morph_id));
    // Rows pass over the button while they fly in, so they wait until they have landed.
    let ready = *open && morph.is_none_or(|m| m.content_alpha > 0.95);
    Area::new(morph_id).order(Order::Foreground).interactable(ready).fixed_pos(area_pos).show(ctx, |ui| {
        let mut scrolled = 0.;
        if *open {
            // Where it ends up, not where it grows from: that is the button, whose next press must still reach it.
            let bg = ui.allocate_rect(rect, Sense::click_and_drag()); // swallow clicks so they don't reach widgets beneath
            let wheel = if ui.rect_contains_pointer(rect) { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0. };
            // Read before `data_mut`: it takes the context's lock too, and would wait for itself.
            let dragged = bg.drag_delta().y;
            scrolled = ctx.data_mut(|d| {
                let s = d.get_temp_mut_or_default::<f32>(scroll_id);
                *s = (*s - wheel - dragged).clamp(0., full - h);
                *s
            });
        } else {
            ctx.data_mut(|d| d.remove::<f32>(scroll_id));
        }
        let peek_a = 1. - 0.5 * crate::phone::scroll::peek(ctx);
        let mut draw_items = |ui: &mut egui::Ui, r_box: Rect| {
            if full > h {
                ui.set_clip_rect(r_box.shrink2(vec2(0., 6.)).intersect(ui.clip_rect()));
            }
            let p = ui.painter().clone();
            let on_glass = crate::liquid::is_on_glass();
            let row_hot = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s3 };
            let bar_bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
            let div_col = if on_glass { crate::liquid::SurfaceColors::glass_separator(t.dark as u8 as f32) } else { t.edge() };
            let sense = if ready { Sense::click() } else { Sense::hover() };
            let (x0, x1) = (r_box.min.x + 6., r_box.max.x - 6.);
            let mut y = r_box.min.y + 6. - scrolled;
            let hot = |ui: &egui::Ui, k: usize, r: Rect, on: bool| {
                let resp = ui.interact(r, ui.scope_id().with(k), sense);
                if *open && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let k = if on { 1. } else { ui.ctx().calm_bool_ease(resp.id.with("hot"), *open && resp.hovered(), 0.09, ease_out) };
                if k > 0.005 {
                    ui.painter().rect_filled(r, rad(row_r), row_hot.gamma_multiply(k));
                }
                resp
            };
            for (k, item) in items.iter().enumerate() {
                let hh = height(item);
                match item {
                    Item::Heading(s) => {
                        p.text(pos2(x0 + 10., y + 8. + 7.), Align2::LEFT_CENTER, s.to_uppercase(), font_w(10.5, Weight::Semi), t.tf);
                    }
                    Item::Divider => {
                        p.rect_filled(Rect::from_min_max(pos2(x0 + 4., y + 4.), pos2(x1 - 4., y + 5.)), 0., div_col);
                    }
                    Item::Check(id, label, on) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 34.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        p.text(pos2(r.min.x + 10., r.center().y), Align2::LEFT_CENTER, label, if *on { font_w(13., Weight::Medium) } else { font(13.) }, t.tx);
                        if *on {
                            icon(ui, icon!("check"), pos2(r.max.x - 18., r.center().y), 16., t.tx);
                        }
                    }
                    Item::Stack(label, sub, arts) => {
                        let c = pos2(x0 + 22., y + 22.);
                        cover_stack(ui, arts, c, 34.);
                        trunc(&p, pos2(x0 + 46., c.y - 7.5), x1 - x0 - 52., label, font(13.), t.tf);
                        trunc(&p, pos2(x0 + 46., c.y + 9.), x1 - x0 - 52., sub, font(11.), t.tf);
                    }
                    Item::Source { id, label, logo, on, off } => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 34.));
                        if let Some(why) = off {
                            let resp = ui.interact(r, ui.scope_id().with(k), Sense::hover());
                            if *open {
                                resp.tip(t, why);
                            }
                        } else if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let ink = if off.is_some() { t.tf } else { t.tx };
                        icon(ui, logo.0, pos2(r.min.x + 19., r.center().y), logo.1, ink);
                        trunc(&p, pos2(r.min.x + 40., r.center().y), r.width() - 70., label, font(13.), ink);
                        if *on {
                            icon(ui, icon!("check"), pos2(r.max.x - 18., r.center().y), 16., t.tx);
                        }
                    }
                    Item::Action(id, label, ic) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 34.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let lx = if ic.is_some() { 36. } else { 10. };
                        let red = *id == DELETE;
                        trunc(&p, pos2(r.min.x + lx, r.center().y), r.width() - lx - 6., label, font(13.), if red { ROSE } else { t.tx });
                        if let Some(ic) = ic {
                            // Serafin's mark leaves much of its box empty.
                            let size = if *ic == icon!("serafin") { 24. } else { 16. };
                            icon(ui, ic, pos2(r.min.x + 19., r.center().y), size, if red { ROSE } else { t.tm });
                        }
                    }
                    Item::Seg(segs) => {
                        let bar = Rect::from_min_size(pos2(x0 + 4., y + 2.), vec2(x1 - x0 - 8., 40.));
                        p.rect_filled(bar, rad(12.), bar_bg);
                        let inner = bar.shrink(3.);
                        let bw = (inner.width() - 2. * (segs.len() as f32 - 1.)) / segs.len() as f32;
                        for (n, (id, ic, tip, on)) in segs.iter().enumerate() {
                            let r = Rect::from_min_size(pos2(inner.min.x + n as f32 * (bw + 2.), inner.min.y), vec2(bw, 34.));
                            let resp = hot(ui, 10_000 + k * 100 + n, r, *on);
                            let resp = if *open { resp.tip(t, tip) } else { resp };
                            if resp.clicked() && *open {
                                picked = Some(*id);
                            }
                            icon(ui, ic, r.center(), 16., if *on { t.tx } else { t.tm });
                        }
                    }
                    Item::Quick(q) => {
                        let bw = (x1 - x0) / q.len() as f32;
                        for (n, (id, ic, label)) in q.iter().enumerate() {
                            let r = Rect::from_min_size(pos2(x0 + n as f32 * bw, y), vec2(bw, 54.));
                            if hot(ui, 10_000 + k * 100 + n, r, false).clicked() && *open {
                                picked = Some(*id);
                            }
                            icon(ui, ic, pos2(r.center().x, r.min.y + 19.), 18., t.tx);
                            p.text(pos2(r.center().x, r.min.y + 40.), Align2::CENTER_CENTER, label, font(10.5), t.tm);
                        }
                    }
                    Item::Strip(chips) => {
                        let mut x = x0 + 4.;
                        for (n, (id, art, ic, tip, danger)) in chips.iter().enumerate() {
                            if *danger && n > 0 {
                                p.rect_filled(Rect::from_min_size(pos2(x - 1., y + 14.), vec2(1., 24.)), 0., div_col);
                                x += 7.;
                            }
                            let r = Rect::from_min_size(pos2(x, y + 6.), vec2(40., 40.));
                            let resp = ui.interact(r, ui.scope_id().with(10_000 + k * 100 + n), sense);
                            let resp = if *open { resp.tip(t, tip) } else { resp };
                            if *open && resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let bg = if *danger { row_hot.lerp_to_gamma(ROSE, 0.16) } else { row_hot };
                            p.circle_filled(r.center(), 20., if *open && resp.hovered() { bg.lerp_to_gamma(t.tx, 0.12) } else { bg });
                            match art {
                                Some(u) => paint_cover(ui, u, r, rad(20.), egui::Color32::WHITE),
                                None => icon(ui, ic, r.center(), 20., if *danger { ROSE } else { t.tx }),
                            }
                            if *open && resp.clicked() {
                                picked = Some(*id);
                            }
                            x += 48.;
                        }
                    }
                    Item::Pick { id, label, sub, art, on, dim, round } => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 44.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let c = pos2(r.min.x + 22., r.center().y);
                        match art {
                            Some(u) => paint_slot(ui, Some(u.as_str()), Rect::from_center_size(c, vec2(32., 32.)), rad(if *round { 16. } else { 6. }), false),
                            None => icon(ui, icon!("pl"), c, 16., t.tm),
                        };
                        let (x, w) = (r.min.x + 46., r.width() - 52. - if *on { 24. } else { 0. });
                        trunc(&p, pos2(x, r.center().y - 7.5), w, label, font(13.), if *dim { t.tf } else { t.tx });
                        trunc(&p, pos2(x, r.center().y + 9.), w, sub, font(11.), if *dim { t.tf } else { t.tm });
                        if *on {
                            icon(ui, icon!("check"), pos2(r.max.x - 18., r.center().y), 16., t.tx);
                        }
                    }
                    Item::Rich(id, label, sub, ic, art) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 44.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let c = pos2(r.min.x + 22., r.center().y);
                        match art {
                            Some(u) => {
                                let a = Rect::from_center_size(c, vec2(32., 32.));
                                let corner = rad(if (ARTIST_BASE..NEW_BASE).contains(id) { 16. } else { 6. });
                                paint_slot(ui, Some(u.as_str()).filter(|u| !u.is_empty()), a, corner, false);
                            }
                            None => icon(ui, ic, c, 16., t.tm),
                        }
                        let (x, w) = (r.min.x + 46., r.width() - 52.);
                        trunc(&p, pos2(x, r.center().y - 7.5), w, label, font(13.), t.tx);
                        trunc(&p, pos2(x, r.center().y + 9.), w, sub, font(11.), t.tm);
                    }
                }
                y += hh;
            }
        };
        if let Some(m) = morph {
            surface(ui, t, &m, rect, morph_id, draw_items);
        } else {
            ui.set_opacity(peek_a);
            if !liquid {
                shadow(ui.painter(), rect, 14., 16, 40, 102);
            }
            crate::phone::player::paint_modal_bg(ui, rect, rad(outer_r), t);
            if liquid {
                crate::liquid::with_on_glass(true, || draw_items(ui, rect));
            } else {
                draw_items(ui, rect);
            }
        }
    });
    if let Some(m) = morph.filter(|_| *open) {
        stash(ctx, morph_id, m.content_offset);
    }
    if *open {
        let (esc, outside) = ctx.input(|i| (i.key_pressed(Key::Escape), i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !keep.contains(p))));
        if esc || outside {
            *open = false;
        }
    }
    picked
}

/// What a popup last looked like, for it to leave by once its caller has dropped what was in it.
type Last = std::sync::Arc<(egui::Vec2, Vec<egui::epaint::ClippedShape>)>;

/// egui hides an area in its very first frame. Spent here, while what the area `id` takes over from is still shown, it doesn't
/// blink in the next one.
pub(crate) fn first_frame(ctx: &Context, id: Id) {
    if egui::AreaState::load(ctx, id).is_none() {
        Area::new(id).order(Order::Foreground).interactable(false).fixed_pos(ctx.content_rect().min).show(ctx, |_| {});
    }
}

/// The menu `from`, drawn this frame, goes on as `to`: see [`crate::liquid::hand_over`]. Its rows stay to fade out on the way.
pub(crate) fn hand_over(ctx: &Context, from: &'static str, to: &'static str) {
    if crate::phone::is_phone() {
        return;
    }
    let (from, to) = (Id::unique(from), Id::unique(to));
    keep(ctx, from, to.with("before"), egui::Vec2::ZERO);
    crate::liquid::hand_over(ctx, from, to);
    first_frame(ctx, to);
    ctx.data_mut(|d| {
        d.remove::<(Rect, Rect)>(from.with("last_morph"));
        d.remove::<Last>(from.with("last"));
    });
}

/// Keeps what the popup `id` has just painted, `off` from where it rests. On glass it leaves as an empty drop instead.
fn stash(ctx: &Context, id: Id, off: egui::Vec2) {
    if !crate::glass::liquid_on() {
        keep(ctx, id, id.with("last"), off);
    }
}

fn keep(ctx: &Context, id: Id, under: Id, off: egui::Vec2) {
    let layer = egui::LayerId::new(Order::Foreground, id);
    let shapes = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().filter(|s| !matches!(s.shape, egui::Shape::Noop | egui::Shape::Callback(_))).cloned().collect::<Vec<_>>()));
    if let Some(v) = shapes.filter(|v| !v.is_empty()) {
        ctx.data_mut(|d| d.insert_temp::<Last>(under, std::sync::Arc::new((off, v))));
    }
}

/// Paints the popup `m`, which rests at `full`: its surface, and in it what `add` draws in the rect it is given. On glass a
/// drop that grows out of its button; without it a panel that slides and fades as one picture.
pub(crate) fn surface(ui: &mut egui::Ui, t: &Theme, m: &crate::liquid::MorphFrame, full: Rect, id: Id, add: impl FnOnce(&mut egui::Ui, Rect)) {
    let win = ui.ctx().content_rect();
    let at = full.translate(m.content_offset);
    if crate::glass::liquid_on() {
        crate::liquid::popover_bg(&ui.painter().clone().with_clip_rect(win), t, m.rect, m.radius, m.presence);
        let inside = m.rect.shrink(1.).intersect(win);
        // The page before this one, on its way out.
        let gone = 1. - (m.page / 0.45).min(1.);
        if gone > 0.01 {
            if let Some(last) = ui.ctx().data(|d| d.get_temp::<Last>(id.with("before"))) {
                let mut p = ui.painter().clone();
                p.multiply_opacity(gone);
                for s in &last.1 {
                    p.with_clip_rect(s.clip_rect.intersect(inside)).add(s.shape.clone());
                }
            }
        } else if m.page < 1. {
            ui.ctx().data_mut(|d| d.remove::<Last>(id.with("before")));
        }
        if m.content_alpha > 0.01 {
            ui.set_clip_rect(inside);
            ui.set_opacity(m.content_alpha);
            crate::liquid::with_on_glass(true, || add(ui, at));
        }
        return;
    }
    ui.set_clip_rect(win);
    ui.set_opacity(m.content_alpha);
    let slot = ui.painter().add(egui::Shape::Noop);
    shadow(ui.painter(), m.rect, m.radius, 16, 40, 102);
    crate::phone::player::paint_modal_bg(ui, m.rect, rad(m.radius), t);
    add(ui, at);
    fade_whole(ui, slot, m, id);
}

/// Ends what [`surface`] does without glass, for a popup that paints itself: `slot` was reserved before any of it.
pub(crate) fn fade_whole(ui: &egui::Ui, slot: egui::layers::ShapeIdx, m: &crate::liquid::MorphFrame, id: Id) {
    if crate::fade_gl::can(ui.ctx()) {
        let win = ui.ctx().content_rect();
        crate::fade_gl::group(&ui.painter().clone().with_clip_rect(win), slot, m.rect.expand(60.), m.presence, id);
    }
}

/// A menu's colours: a row under the pointer, and its dividers.
pub(crate) fn tones(t: &Theme) -> (egui::Color32, egui::Color32) {
    let d = t.dark as u8 as f32;
    if crate::liquid::is_on_glass() {
        (crate::liquid::SurfaceColors::glass_fill(d), crate::liquid::SurfaceColors::glass_separator(d))
    } else {
        (t.s3, t.edge())
    }
}

/// A menu-like surface of `size` under `from` (over it where there is no room), for things that are not rows. `add` draws it
/// in the rect it is given, and is told whether it has landed. True when it should close; keep calling [`closing`] after that.
pub(crate) fn popover(ctx: &Context, t: &Theme, id: &'static str, from: Rect, size: egui::Vec2, add: impl FnOnce(&mut egui::Ui, Rect, bool)) -> bool {
    let scr = ctx.content_rect().shrink(8.);
    let liquid = crate::glass::liquid_on();
    let from = if from.is_positive() { from } else { Rect::from_center_size(scr.center_top() + vec2(0., 80.), vec2(18., 18.)) };
    // From a menu's row it opens where that menu did: a point, not a button to keep clear of.
    let point = from.width() <= 18.;
    let from = if point { Rect::from_center_size(from.center(), egui::Vec2::splat(0.1)) } else { from };
    let gap = if point { 0. } else { 6. };
    let (below, above) = (scr.max.y - from.max.y - gap, from.min.y - gap - scr.min.y);
    let up = below < size.y && above > below;
    let h = size.y.min(if up { above } else { below }).max(80.);
    // Its left edge on the button's, or at the right side of the window its right edge.
    let x = if point || from.center().x < scr.center().x { from.min.x } else { from.max.x - size.x };
    let rect = Rect::from_min_size(pos2(x.clamp(scr.min.x, scr.max.x - size.x), if up { from.min.y - gap - h } else { from.max.y + gap }), vec2(size.x, h));
    let morph_id = Id::unique(id);
    ctx.data_mut(|d| d.insert_temp(morph_id.with("last_morph"), (from, rect)));
    let m = crate::liquid::popup_morph(ctx, morph_id, true, from, rect, if liquid { 18. } else { 14. });
    let ready = m.content_alpha > 0.95;
    crate::modal::popup(ctx, rect);
    ctx.move_to_top(egui::LayerId::new(Order::Foreground, morph_id));
    Area::new(morph_id).order(Order::Foreground).fixed_pos(m.rect.min).show(ctx, |ui| {
        ui.allocate_rect(rect, Sense::click_and_drag());
        surface(ui, t, &m, rect, morph_id, |ui, r| add(ui, r, ready));
    });
    stash(ctx, morph_id, m.content_offset);
    ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !from.contains(p)))
}

/// Steps the closing morph for a menu whose caller dropped its open state (`pl_pick` / `ctx_menu` became `None`).
pub(crate) fn closing(ctx: &Context, t: &Theme, id: &'static str) {
    if crate::phone::is_phone() {
        return;
    }
    let morph_id = Id::unique(id);
    let Some((anchor, rect)) = ctx.data(|d| d.get_temp::<(Rect, Rect)>(morph_id.with("last_morph"))) else {
        return;
    };
    let m = crate::liquid::popup_morph(ctx, morph_id, false, anchor, rect, 18.);
    if !m.live {
        ctx.data_mut(|d| d.remove::<Last>(morph_id.with("last")));
        return;
    }
    let scr = ctx.content_rect();
    Area::new(morph_id).order(Order::Foreground).interactable(false).fixed_pos(m.rect.min).show(ctx, |ui| {
        if !crate::glass::liquid_on() {
            let Some(last) = ctx.data(|d| d.get_temp::<Last>(morph_id.with("last"))) else { return };
            ui.set_clip_rect(scr);
            ui.set_opacity(m.content_alpha);
            let (slot, by) = (ui.painter().add(egui::Shape::Noop), m.content_offset - last.0);
            for s in &last.1 {
                let mut shape = s.shape.clone();
                shape.translate(by);
                ui.painter().with_clip_rect(s.clip_rect.translate(by)).add(shape);
            }
            return fade_whole(ui, slot, &m, morph_id);
        }
        let bg_p = ui.painter().clone().with_clip_rect(scr);
        crate::liquid::popover_bg(&bg_p, t, m.rect, m.radius, m.presence);
    });
}

const PLAY: usize = 0;
const NEXT: usize = 1;
const QUEUE: usize = 2;
const SHUFFLE: usize = 3;
const OPEN: usize = 4;
const SONG: usize = 5;
const SAVE: usize = 8;
const REMOVE: usize = 9;
const LINK: usize = 10;
pub(crate) const DELETE: usize = 11;
const ADD: usize = 12;
const REMOVE_PL: usize = 13;
const EDIT: usize = 14;
const COVER: usize = 15;
const PIN: usize = 16;
const RADIO: usize = 17;
const DOWNLOAD: usize = 18;
const COPY: usize = 19;
const FILL: usize = 20;
const COPY_OWN: usize = 25;
const RADIO_SAVE: usize = 21;
const RADIO_REFRESH: usize = 22;
const VIZ_BASE: usize = 1000;
const SORT_BASE: usize = 1100;
/// One "Go to artist" row for each credited artist, in order.
const ARTIST_BASE: usize = 1200;
const NEW_BASE: usize = 100_000;

/// Tracks and items from YouTube Music or Spotify have a public link; a server's or SoundCloud's do not (yet).
fn linkable(src: Option<&str>) -> bool {
    matches!(src, None | Some("yt" | "youtube" | "spotify"))
}

fn open_item(t: &Track) -> Item<'static> {
    match &t.album {
        Some(a) => Item::Rich(SONG, "Open", a.clone(), icon!("mnote"), None),
        None => Item::Action(SONG, "Open", Some(icon!("mnote"))),
    }
}

fn download_all_item(ts: &[Track]) -> Option<Item<'static>> {
    let ok: Vec<&Track> = ts.iter().filter(|t| crate::downloads::can(t)).collect();
    (!ok.is_empty()).then(|| if ok.iter().all(|t| crate::downloads::has(t)) { Item::Action(DOWNLOAD, "Remove downloads", Some(icon!("mtrash"))) } else { Item::Action(DOWNLOAD, "Download", Some(icon!("imp"))) })
}

fn toggle_download(t: Track) {
    if crate::downloads::has(&t) {
        crate::downloads::remove(&t);
        crate::toast::info("Download removed");
    } else {
        crate::downloads::start(t);
    }
}

pub fn track_link(t: &Track) -> String {
    if t.source == "spotify" { format!("https://open.spotify.com/track/{}", t.id.trim_start_matches("spotify:")) } else { format!("https://music.youtube.com/watch?v={}", t.id) }
}

pub(crate) fn item_link(it: &data::Item) -> String {
    if it.source.as_deref() == Some("spotify") {
        return match it.id.trim_start_matches("spotify:") {
            "liked" => "https://open.spotify.com/collection/tracks".into(),
            id => format!("https://open.spotify.com/{}/{id}", it.r#type),
        };
    }
    match it.r#type.as_str() {
        "artist" => format!("https://music.youtube.com/channel/{}", it.id),
        "playlist" => format!("https://music.youtube.com/playlist?list={}", it.id.strip_prefix("VL").unwrap_or(&it.id)),
        _ => format!("https://music.youtube.com/browse/{}", it.id),
    }
}

impl App {
    /// Opens `m`; from a menu button (`btn`) a second click closes it instead.
    pub fn toggle_menu(&mut self, btn: Option<Rect>, m: (egui::Pos2, Target)) {
        if btn.is_some() && self.ctx_menu.is_some() {
            self.ctx_menu = None;
            self.ctx_keep = Rect::NOTHING;
        } else {
            self.ctx_keep = btn.unwrap_or(Rect::NOTHING);
            self.ctx_menu = Some(m);
        }
    }

    /// Toast after "Play next" / "Add to queue"; in a party it warns about songs the room may not be able to play.
    pub(crate) fn queued_toast(&self, next: bool, tracks: &[Track]) {
        let base = if next { "Playing next" } else { "Added to queue" };
        let foreign = tracks.iter().any(|t| !matches!(t.source.as_str(), "youtube" | "yt"));
        crate::toast::info(if foreign && self.party.room.is_some() && crate::phone::is_phone() { format!("{base} · guests may not hear this song") } else { base.to_string() });
    }

    /// Whether an image can be set on `it`: a playlist the user owns on a source that allows it, or (Jellyfin only) an album or artist.
    pub fn can_image(&self, it: &data::Item) -> bool {
        let src = it.source.as_deref().unwrap_or("yt");
        if !self.sources.can(src, "image") {
            return false;
        }
        match it.r#type.as_str() {
            "playlist" => self.owns(it),
            "album" | "artist" => src.starts_with("jellyfin"),
            _ => false,
        }
    }

    /// Asks for an image file, which becomes the cover of `id`.
    pub(crate) fn pick_cover(&self, ctx: &Context, kind: &'static str, id: &str) {
        let (data, ctx, id) = (self.data.clone(), ctx.clone(), id.to_string());
        std::thread::spawn(move || {
            if let Some(path) = ask_image() {
                data.set_image(&ctx, kind, &id, path);
            }
        });
    }

    /// Whether `tracks` can go on a playlist.
    pub fn can_file(&self, tracks: &[Track]) -> bool {
        !tracks.is_empty()
    }

    /// Draws the right-click menu in `ctx_menu`, if any, and runs the picked action. On a phone it is a bottom sheet.
    pub fn context_menu(&mut self, ctx: &Context) {
        let Some((at, target)) = self.ctx_menu.clone() else {
            if crate::phone::is_phone() {
                crate::phone::player::track_sheet_leaving(self, ctx);
            } else {
                closing(ctx, &self.t, "ctx-menu");
            }
            return;
        };
        let Some((items, songs, saved)) = self.menu_items(ctx, &target) else {
            self.ctx_menu = None;
            closing(ctx, &self.t, "ctx-menu");
            return;
        };
        let picked = if crate::phone::is_phone() {
            crate::phone::player::track_sheet(self, ctx, &target, &items)
        } else {
            let mut open = true;
            let picked = show(ctx, &self.t, "ctx-menu", &mut open, at, self.ctx_keep, &items);
            if !open || picked.is_some() {
                self.ctx_menu = None;
                self.ctx_keep = Rect::NOTHING;
            }
            picked
        };
        if let Some(pick) = picked {
            if crate::phone::is_phone() {
                use crate::phone::sheet;
                match pick {
                    ADD => {
                        sheet::hand_over(ctx, "ctx-sheet", crate::playlist::PICK, false);
                        self.pl_back = Some((at, target.clone()));
                    }
                    FILL => sheet::hand_over(ctx, "ctx-sheet", "add-songs", false),
                    _ => {}
                }
            }
            match pick {
                ADD => hand_over(ctx, "ctx-menu", crate::playlist::PICK),
                FILL => hand_over(ctx, "ctx-menu", "add-songs"),
                _ => {}
            }
            self.run_pick(ctx, at, target, pick, songs, saved);
        }
    }

    /// "Go to artist" with the artist's picture.
    fn artist_item(&self, ctx: &Context, i: usize, id: &str, name: String) -> Item<'static> {
        let art = match &*self.data.detail(ctx, "artists", id).lock() {
            State::Ready(d) => d.item.thumbnail.clone(),
            State::Failed(_) => None,
            _ => Some(String::new()),
        };
        // The picture goes on from the blobs shown while its address was looked up.
        let waited = Id::unique(("artist-wait", id));
        match art.as_deref() {
            Some("") => {
                ctx.data_mut(|d| d.insert_temp(waited, true));
            }
            Some(url) if ctx.data_mut(|d| d.remove_temp::<bool>(waited)).is_some() => continue_as(ctx, None, url),
            _ => {}
        }
        Item::Rich(ARTIST_BASE + i, "Go to artist", name, icon!("martist"), art)
    }

    fn artist_items(&self, ctx: &Context, all: Vec<Credit>) -> Vec<Item<'static>> {
        all.into_iter().enumerate().filter_map(|(i, (name, id))| Some(self.artist_item(ctx, i, &id?, name))).collect()
    }

    /// A song's artists, looking a bare YouTube one (a party's, a restored queue's) up for their pages.
    fn song_credits(&self, ctx: &Context, t: &Track) -> Vec<Credit> {
        let own = t.credits();
        if own.iter().all(|c| c.1.is_some()) || !matches!(t.source.as_str(), "yt" | "youtube") || t.id.is_empty() {
            return own;
        }
        let found = self.data.song_info(ctx, &t.id).ready().map(|i| i.credits());
        found.filter(|f| f.iter().filter(|c| c.1.is_some()).count() > own.iter().filter(|c| c.1.is_some()).count()).unwrap_or(own)
    }

    /// The artists of an album card: its first song's, once the page has loaded.
    fn album_credits(it: &data::Item, songs: Option<&[Track]>) -> Vec<Credit> {
        let mut all = songs.and_then(|v| v.first()).map(Track::credits).unwrap_or_default();
        match all.first_mut() {
            Some(c) => c.1 = it.artist_id.clone().or(c.1.take()),
            None => all.push((it.sub().to_string(), it.artist_id.clone())),
        }
        all
    }

    /// The rows `target`'s menu offers, the songs an item would play (`None` while its page is loading) and whether it is saved.
    /// `None` when a queue entry is gone.
    fn menu_items(&mut self, ctx: &Context, target: &Target) -> Option<(Vec<Item<'static>>, Option<Vec<Track>>, Option<bool>)> {
        let mut items = vec![];
        // Songs an album/playlist/artist item would play; `None` while its page is still loading.
        let mut songs: Option<Vec<Track>> = None;
        let mut saved = None;
        // Any source with a radio can stand in for one without.
        let radio = (!self.sources.with_cap("radio").is_empty()).then_some(Item::Action(RADIO, "Go to radio", Some(icon!("radio"))));
        match target {
            Target::VizStyle => {
                let n = if crate::viz_pm::available() { crate::viz::STYLES.len() } else { crate::viz::STYLES.len() - 1 };
                items.push(Item::Heading("Visualizer"));
                items.extend((1..n).map(|i| Item::Check(VIZ_BASE + i, crate::viz::STYLES[i], self.opts.viz_style as usize == i)));
            }
            Target::Sort(id) => {
                let cur = ctx.data(|d| d.get_temp::<Option<(usize, bool)>>(*id)).flatten().map_or(0, |s| s.0);
                items.extend(crate::page::SORTS.iter().enumerate().map(|(i, l)| Item::Check(SORT_BASE + i, l, i == cur)));
            }
            Target::Track(tr) | Target::PlTrack(tr, _) => {
                let local = tr.source == crate::local::SOURCE;
                let mut quick = vec![(PLAY, icon!("mplay"), "Play"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue")];
                if !local && !crate::downloads::busy(tr) {
                    quick.push(if crate::downloads::has(tr) { (DOWNLOAD, icon!("mtrash"), "Remove") } else { (DOWNLOAD, icon!("imp"), "Download") });
                }
                items.extend([Item::Quick(quick), Item::Divider]);
                if !local {
                    items.extend(radio);
                    if crate::downloads::busy(tr) {
                        items.push(Item::Heading("Downloading…"));
                    }
                }
                if self.can_file(std::slice::from_ref(tr)) {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                }
                if matches!(target, Target::PlTrack(..)) {
                    items.push(Item::Action(REMOVE_PL, "Remove from this playlist", Some(icon!("mtrash"))));
                }
                items.push(Item::Divider);
                if !local {
                    items.push(open_item(tr));
                }
                items.extend(self.artist_items(ctx, self.song_credits(ctx, tr)));
            }
            Target::Item(it) => {
                if let Some((kind, _)) = crate::live::target(it) {
                    songs = match &*self.data.detail(ctx, kind, &it.id).lock() {
                        State::Ready(d) => Some(d.songs()),
                        _ => None,
                    };
                }
                match &songs {
                    Some(v) if !v.is_empty() => {
                        items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play"), (SHUFFLE, icon!("shuf"), "Shuffle"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue")]), Item::Divider]);
                        if matches!(it.r#type.as_str(), "album" | "playlist" | "spotify") {
                            items.extend(download_all_item(v));
                        }
                    }
                    Some(_) => {}
                    None => items.push(Item::Heading("Loading songs…")),
                }
                if data::is_radio(&it.id) {
                    if songs.as_ref().is_some_and(|v| !v.is_empty()) {
                        items.push(Item::Action(RADIO_SAVE, "Save playlist", Some(icon!("msave"))));
                    }
                    items.push(Item::Action(RADIO_REFRESH, "Refresh", Some(icon!("refresh"))));
                } else if matches!(it.r#type.as_str(), "album" | "artist" | "playlist") {
                    items.extend(radio);
                }
                if songs.as_ref().is_some_and(|v| self.can_file(v)) && matches!(it.r#type.as_str(), "album" | "playlist") {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                    if it.r#type == "playlist" && !data::is_own(&it.id) && !data::is_radio(&it.id) {
                        items.push(Item::Action(COPY_OWN, "Copy to Serafin", Some(icon!("serafin"))));
                    }
                }
                items.push(Item::Divider);
                // The page itself is no place to go from there.
                if !(matches!(self.route, Route::Album | Route::Artist) && self.sel.as_ref().is_some_and(|s| s.1 == it.id)) {
                    items.push(Item::Action(OPEN, match it.r#type.as_str() { "artist" => "Go to artist", "album" => "Go to album", _ => "Open playlist" }, Some(icon!("mopen"))));
                }
                if it.r#type == "album" {
                    items.extend(self.artist_items(ctx, Self::album_credits(it, songs.as_deref())));
                }
                if matches!(it.r#type.as_str(), "album" | "playlist") {
                    let lib = if it.r#type == "album" { 2 } else { 1 };
                    let in_lib = self.lib_items.iter().any(|i| i.kind == lib && i.id == it.id);
                    let on = it.saved.unwrap_or(in_lib);
                    saved = Some(on);
                    if in_lib && lib == 1 {
                        items.push(Item::Action(PIN, if self.is_pinned(&it.id) { "Unpin" } else { "Pin to top" }, Some(icon!("pin"))));
                    }
                    if lib == 1 && self.owns(it) {
                        items.push(Item::Action(FILL, "Add songs", Some(icon!("plus"))));
                        items.push(Item::Action(EDIT, "Edit playlist", Some(icon!("sliders"))));
                    } else if it.savable && !it.mine {
                        let label = if it.saved.is_some() {
                            if on { "Remove from favorites" } else { "Add to favorites" }
                        } else if on {
                            "Remove from library"
                        } else {
                            "Save to library"
                        };
                        items.push(Item::Action(SAVE, label, Some(if on { icon!("munsave") } else { icon!("msave") })));
                    }
                }
            }
            Target::Tracks(ts, pid) => {
                items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue"), (COPY, icon!("mlink"), "Copy")]), Item::Divider]);
                items.extend(download_all_item(ts));
                if self.can_file(ts) {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                }
                if pid.is_some() {
                    items.extend([Item::Divider, Item::Action(REMOVE_PL, "Remove from this playlist", Some(icon!("mtrash")))]);
                }
            }
            Target::Queue(i) => {
                let mut tr = self.pl.track_at(*i)?;
                if tr.artist_id.is_none() && matches!(tr.source.as_str(), "yt" | "youtube") && !tr.id.is_empty() {
                    if let Some(info) = self.data.song_info(ctx, &tr.id).ready() {
                        self.pl.fill_track(&info);
                        tr = self.pl.track_at(*i)?;
                    }
                }
                let cur = self.pl.is_current(&tr);
                if !cur {
                    items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play now"), (NEXT, icon!("mnext"), "Play next"), (REMOVE, icon!("x"), "Remove")]), Item::Divider]);
                }
                items.extend(radio);
                if self.can_file(std::slice::from_ref(&tr)) {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                }
                items.push(Item::Divider);
                items.push(open_item(&tr));
                items.extend(self.artist_items(ctx, self.song_credits(ctx, &tr)));
            }
        }
        if let Target::Item(it) = target {
            // A playlist's is on its edit page.
            if it.r#type != "playlist" && self.can_image(it) {
                items.push(Item::Action(COVER, "Change image…", Some(icon!("mopen"))));
            }
        }
        let link_src: Option<String> = match target {
            Target::Track(t) | Target::PlTrack(t, _) => Some(t.source.clone()),
            Target::Item(i) => i.source.clone(),
            Target::Queue(i) => self.pl.track_at(*i).map(|t| t.source),
            Target::Tracks(..) | Target::VizStyle | Target::Sort(_) => None,
        };
        if !matches!(target, Target::VizStyle | Target::Sort(_)) && linkable(link_src.as_deref()) && !matches!(target, Target::Item(i) if data::is_radio(&i.id)) {
            items.extend([Item::Divider, Item::Action(LINK, "Copy link", Some(icon!("mlink")))]);
        }
        if let Target::Item(it) = target {
            if it.r#type == "playlist" && self.owns(it) {
                items.extend([Item::Divider, Item::Action(DELETE, "Delete playlist", Some(icon!("mtrash")))]);
            }
        }
        let mut sep = true;
        items.retain(|i| !(std::mem::replace(&mut sep, matches!(i, Item::Divider)) && matches!(i, Item::Divider)));
        if sep {
            items.pop();
        }
        Some((items, songs, saved))
    }

    /// Runs `pick` (a row of `menu_items`) on `target`; `at` is where a follow-up popup opens.
    fn run_pick(&mut self, ctx: &Context, at: egui::Pos2, target: Target, pick: usize, songs: Option<Vec<Track>>, saved: Option<bool>) {
        if (ARTIST_BASE..NEW_BASE).contains(&pick) {
            let all = match &target {
                Target::Track(tr) | Target::PlTrack(tr, _) => self.song_credits(ctx, tr),
                Target::Queue(i) => self.pl.track_at(*i).map(|tr| self.song_credits(ctx, &tr)).unwrap_or_default(),
                Target::Item(it) => Self::album_credits(it, songs.as_deref()),
                Target::Tracks(..) | Target::VizStyle | Target::Sort(_) => vec![],
            };
            if let Some(id) = all.get(pick - ARTIST_BASE).and_then(|c| c.1.as_deref()) {
                self.open_artist(id);
            }
            return;
        }
        self.pl_from = match &target {
            Target::Item(it) if pick == ADD => Some(it.id.clone()),
            _ => None,
        };
        match target {
            Target::VizStyle => self.opts.viz_style = (pick - VIZ_BASE) as u8,
            // Picking the current column again turns it around.
            Target::Sort(id) => {
                let col = pick - SORT_BASE;
                ctx.data_mut(|d| {
                    let cur = d.get_temp::<Option<(usize, bool)>>(id).flatten();
                    d.insert_temp(id, (col > 0).then(|| (col, cur.is_none_or(|(c, asc)| c != col || !asc))));
                });
            }
            Target::PlTrack(tr, pid) if pick == REMOVE_PL => self.data.remove_from_playlist(ctx, &pid, &[tr]),
            Target::Tracks(ts, pid) => {
                match pick {
                    PLAY => self.pl.play_tracks(ctx, &ts, 0, false, None),
                    NEXT | QUEUE => {
                        self.pl.noted(format!("Queued {}", crate::playlist::songs(ts.len())), |pl| pl.enqueue(ctx, &ts, pick == NEXT));
                        self.queued_toast(pick == NEXT, &ts);
                    }
                    DOWNLOAD => crate::downloads::toggle_all(&ts),
                    ADD => self.pl_pick = Some((at, ts)),
                    COPY => self.copy_tracks(ctx, ts),
                    _ => {
                        if let Some(id) = pid {
                            self.data.remove_from_playlist(ctx, &id, &ts);
                            self.picked.clear();
                        }
                    }
                }
            }
            Target::Track(tr) | Target::PlTrack(tr, _) => match pick {
                ADD => self.pl_pick = Some((at, vec![tr])),
                RADIO => self.song_radio(ctx, &tr),
                DOWNLOAD => toggle_download(tr),
                PLAY => self.pl.play_tracks(ctx, std::slice::from_ref(&tr), 0, false, None),
                NEXT | QUEUE => {
                    self.pl.noted(format!("Queued {}", tr.title), |pl| pl.enqueue(ctx, std::slice::from_ref(&tr), pick == NEXT));
                    self.queued_toast(pick == NEXT, std::slice::from_ref(&tr));
                }
                SONG => self.open_song(tr),
                _ => {
                    ctx.copy_text(track_link(&tr));
                    crate::toast::info("Link copied");
                }
            },
            Target::Item(it) => {
                let v = songs.unwrap_or_default();
                match pick {
                    RADIO => self.item_radio(ctx, &it),
                    RADIO_SAVE => self.data.save_radio(ctx, &it.id),
                    RADIO_REFRESH => self.data.refresh_radio(ctx, &it.id),
                    DOWNLOAD => crate::downloads::toggle_all(&v),
                    PLAY | SHUFFLE => {
                        self.touch_lib(&it.id);
                        let from = crate::live::target(&it).map(|(kind, _)| crate::data::Origin::new(kind, it.id.clone(), it.title.clone()));
                        self.pl.play_tracks(ctx, &v, 0, pick == SHUFFLE, from);
                    }
                    NEXT | QUEUE => {
                        self.pl.noted(format!("Queued {}", crate::playlist::songs(v.len())), |pl| pl.enqueue(ctx, &v, pick == NEXT));
                        self.queued_toast(pick == NEXT, &v);
                    }
                    OPEN => {
                        if let Some((kind, route)) = crate::live::target(&it) {
                            self.open(route, Some((kind, it.id.clone())));
                        }
                    }
                    PIN => {
                        if self.pin_flipped.contains(&it.id) {
                            self.pin_flipped.retain(|id| *id != it.id);
                        } else {
                            self.pin_flipped.push(it.id.clone());
                        }
                    }
                    DELETE => self.confirm_delete(ctx, &it.id),
                    ADD => self.pl_pick = Some((at, v)),
                    COPY_OWN => {
                        self.data.copy_playlist(ctx, &it.id, &it.title, vec![]);
                    }
                    FILL => self.fill_page(&it.id, Rect::from_center_size(at, vec2(18., 18.))),
                    EDIT => self.edit_page(&it.id),
                    COVER => self.pick_cover(ctx, if it.r#type == "artist" { "artist" } else { "album" }, &it.id),
                    SAVE => {
                        if !it.editable && !it.mine {
                            let kind = if it.r#type == "album" { "albums" } else { "playlists" };
                            self.data.save(ctx, kind, &it.id, !saved.unwrap_or(false));
                        }
                    }
                    _ => {
                        ctx.copy_text(item_link(&it));
                        crate::toast::info("Link copied");
                    }
                }
            }
            Target::Queue(i) => {
                let Some(tr) = self.pl.track_at(i) else { return };
                match pick {
                    ADD => self.pl_pick = Some((at, vec![tr])),
                    PLAY => self.pl.play_index(ctx, i),
                    RADIO => self.song_radio(ctx, &tr),
                    NEXT => self.pl.noted(format!("Moved {}", tr.title), |pl| pl.move_next(i)),
                    REMOVE => {
                        self.pl.remove_with_undo(i);
                        crate::toast::info("Removed from queue");
                    }
                    SONG => self.open_song(tr),
                    _ => {
                        ctx.copy_text(track_link(&tr));
                        crate::toast::info("Link copied");
                    }
                }
            }
        }
    }
}
