//! Phone UI: layout metrics and the size tokens from the mockup (CSS px = points here).

use crate::gfx::{font, font_w, Weight};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Context, Rect, Ui};

/// Smallest comfortable touch target (Material: 48dp).
pub const MIN_TOUCH: f32 = 48.;
/// Screen-side padding of pages and sheets.
pub const PAD: f32 = 16.;
/// Rows in lists and sheets.
pub const ROW_H: f32 = 56.;
pub const SHEET_R: f32 = 28.;
/// Presses this close to the left/right edge belong to the system back gesture.
pub const EDGE: f32 = 24.;

/// Type scale: sheet/page title, body, secondary line, caption.
pub const TITLE: f32 = 20.;
pub const BODY: f32 = 16.;
pub const SMALL: f32 = 13.;
pub const CAPTION: f32 = 12.;

/// Pages at least this wide (tablets, phones on their side) put lists in columns.
pub const WIDE: f32 = 700.;

/// `r` no wider than `max`, centred: what keeps the dock, sheets and single-column pages in reach on a tablet.
pub fn column(r: Rect, max: f32) -> Rect {
    Rect::from_center_size(r.center(), vec2(r.width().min(max), r.height()))
}

/// Where a sideways-scrolling `row` shows: across the whole page, past the column it lines up with.
pub fn across(ui: &Ui, row: Rect) -> Rect {
    Rect::from_x_y_ranges(ui.clip_rect().x_range(), row.y_range())
}

/// The next `h` points down the page, as wide as and in line with `col`: what `allocate_space` gives starts at the page's
/// edge, which on a tablet is not the column's.
pub fn strip(ui: &mut Ui, col: Rect, h: f32) -> Rect {
    let (_, r) = ui.allocate_space(vec2(col.width(), h));
    Rect::from_min_size(pos2(col.min.x, r.min.y), r.size())
}

/// Held sideways (phone or tablet): the tabs stand in a rail on the left.
pub fn rail(full: Rect) -> bool {
    full.width() > full.height()
}

/// A phone held sideways has no navigation bar, and no status bar over the player; a tablet has room for both either way.
pub fn fullscreen(full: Rect) -> bool {
    rail(full) && !tablet(full)
}

/// Big enough for the player to have a card between the pill and the full screen.
pub fn tablet(full: Rect) -> bool {
    full.width().min(full.height()) >= 600.
}

/// The width the rail takes from the pages.
pub const RAIL_W: f32 = 103.;

/// `r`, part of a page, with the ground under the rail added: pages paint and scroll on beneath the glass and only keep
/// their text and buttons clear of it.
pub fn bleed(ctx: &Context, r: Rect) -> Rect {
    if rail(screen(ctx)) { r.with_min_x(r.min.x - RAIL_W) } else { r }
}

/// Where a page starting at `left` centres its back button of width `w`, and where the title beside it starts: with a rail
/// the button heads the rail's column and the title keeps the page's own edge.
pub fn back_x(ctx: &Context, left: f32, w: f32, gap: f32) -> (f32, f32) {
    if rail(screen(ctx)) { (left - RAIL_W + super::shell::DOCK_SIDE + 36., left + PAD) } else { (left + PAD + w / 2., left + PAD + w + gap) }
}

/// [`App::region`](crate::app::App::region) for a page: laid out in `r`, clipped to [`bleed`].
pub fn page_region(ui: &mut Ui, r: Rect) -> Ui {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
    child.set_clip_rect(bleed(ui.ctx(), r).intersect(ui.clip_rect()));
    child
}

/// The strip the dock and mini player live in: a centred column, or the bottom-right corner beside a rail.
pub fn dock_span(full: Rect) -> Rect {
    if rail(full) {
        Rect::from_min_max(pos2(full.max.x - 360. - 2. * super::shell::DOCK_SIDE, full.min.y), full.max)
    } else {
        column(full, super::shell::DOCK_MAX)
    }
}

/// System-bar insets and size of the phone screen, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Status bar.
    pub top: f32,
    /// Gesture / navigation bar.
    pub bottom: f32,
    pub w: f32,
    pub h: f32,
}

/// The phone screen in points: the whole window, on Android and on the desktop's dev phone alike (`phone::frame`).
pub fn screen(ctx: &Context) -> Rect {
    ctx.content_rect()
}

/// `full` is the rect from `phone::frame`. The status bar's room stays while it is hidden, so the pages don't jump.
pub fn metrics(ctx: &Context, full: Rect) -> Metrics {
    let (mut top, mut bottom) = insets(ctx);
    if fullscreen(full) {
        bottom = 0.;
    }
    // In a window without a bar, a tablet's title and buttons would sit on the edge and in its round corners: this and the room
    // they have in their own row make the pages' side padding.
    if rail(full) && tablet(full) {
        top = top.max(PAD - 4.);
    }
    Metrics { top, bottom, w: full.width(), h: full.height() }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn insets(ctx: &Context) -> (f32, f32) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static C: Mutex<Option<(Instant, [f32; 4])>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if c.is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1)) {
        *c = Some((Instant::now(), crate::host::insets_px()));
    }
    let k = ctx.pixels_per_point();
    let [_, t, _, b] = c.unwrap().1;
    (t / k, b / k)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn insets(_: &Context) -> (f32, f32) {
    (34., 24.)
}

/// The display cutout (notch, camera hole) in points as the system reports it: how far it reaches in from the left, top, right and
/// bottom of the window. Nothing on the desktop.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn cutout(ctx: &Context) -> [f32; 4] {
    crate::host::cutout_px().map(|p| p / ctx.pixels_per_point())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn cutout(_: &Context) -> [f32; 4] {
    [0.; 4]
}

/// The radius of the screen's corners in points, 0 when square. Cached like the insets.
#[cfg(target_os = "android")]
pub fn corner(ctx: &Context) -> f32 {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static C: Mutex<Option<(Instant, f32)>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if c.is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1)) {
        *c = Some((Instant::now(), crate::android::corner_px()));
    }
    c.unwrap().1 / ctx.pixels_per_point()
}

/// The dev phone's (Pixel 9).
#[cfg(not(target_os = "android"))]
pub fn corner(_: &Context) -> f32 {
    38.
}

/// Visual check of everything in this module, shown with `SERAFIN_PHONE_GALLERY=layout`.
pub fn gallery(ui: &mut Ui, t: &Theme, full: Rect) {
    let m = metrics(ui.ctx(), full);
    let p = ui.painter();
    p.rect_filled(Rect::from_min_size(full.min, vec2(m.w, m.top)), 0., t.s1);
    p.text(pos2(full.center().x, full.min.y + m.top / 2.), Align2::CENTER_CENTER, format!("status bar {}", m.top), font(CAPTION), t.tm);
    p.rect_filled(Rect::from_min_max(pos2(full.min.x, full.max.y - m.bottom), full.max), 0., t.s1);
    p.text(pos2(full.center().x, full.max.y - m.bottom / 2.), Align2::CENTER_CENTER, format!("gesture bar {}", m.bottom), font(CAPTION), t.tm);
    let mut y = full.min.y + m.top + 24.;
    for (name, size, w) in [("Title 20", TITLE, Weight::Bold), ("Body 16", BODY, Weight::Medium), ("Small 13", SMALL, Weight::Medium), ("Caption 12", CAPTION, Weight::Medium)] {
        p.text(pos2(full.min.x + PAD, y), Align2::LEFT_TOP, name, font_w(size, w), t.tx);
        y += size + 10.;
    }
    y += 12.;
    let touch = Rect::from_min_size(pos2(full.min.x + PAD, y), vec2(MIN_TOUCH, MIN_TOUCH));
    p.rect_filled(touch, MIN_TOUCH / 2., t.s3);
    p.text(touch.right_center() + vec2(12., 0.), Align2::LEFT_CENTER, "MIN_TOUCH 48", font(SMALL), t.tm);
    y += MIN_TOUCH + 16.;
    let row = Rect::from_min_size(pos2(full.min.x + PAD, y), vec2(m.w - 2. * PAD, ROW_H));
    p.rect_filled(row, 16., t.s2);
    p.text(row.left_center() + vec2(12., 0.), Align2::LEFT_CENTER, "Row 56 / radius 16", font_w(BODY, Weight::Medium), t.tx);
    y += ROW_H + 16.;
    let sheet = Rect::from_min_size(pos2(full.min.x, y), vec2(m.w, 120.));
    p.rect_filled(sheet, egui::CornerRadius { nw: SHEET_R as u8, ne: SHEET_R as u8, sw: 0, se: 0 }, t.s2);
    p.text(sheet.center_top() + vec2(0., 20.), Align2::CENTER_CENTER, "Sheet radius 28", font(SMALL), t.tm);
}
