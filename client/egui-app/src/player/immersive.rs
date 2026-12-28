//! The fullscreen player: the side card grows to fill the window, laid out like Apple Music or YouTube Music.
//! Both are drawn on a board 900 tall (at least 1440 wide) that scales with the window; a wider window widens the board, as the
//! mockup's flex layout would, so the top bar and the content share the same edges.
//! A window taller than it is wide uses a board 900 wide (at least 1440 tall) instead, and a taller one deepens it.

use super::*;

pub struct Immersive {
    pub on: bool,
    /// Navigation depth on entry; going somewhere else leaves fullscreen.
    pub depth: usize,
    pub(crate) lyrics: bool,
    pub(crate) queue: bool,
    /// The phone only: the desktop's fullscreen styles (Desk mode) instead of the touch layout.
    pub(crate) desk: bool,
    /// What `desk` is about to be: the contents fade out, the layout changes unseen, and they fade back in.
    pub(crate) desk_to: bool,
    /// The phone's card around the wide player while it opens or closes.
    pub(crate) card: Option<WideCard>,
    viz: bool,
    was_fullscreen: bool,
    /// Just opened: whatever changed while closed is shown as it is now, not animated into place.
    snap: bool,
    /// The covers on screen, newest on top.
    art: Dissolve,
    list: QueueScroll,
    /// The fullscreen lyrics scroll on their own, so the side card fading underneath does not fight it.
    anim: LyrAnim,
    scroll: f32,
    /// Where the queue was last open, so it fades out in place instead of sliding across what replaces it.
    queue_at: [f32; 4],
    /// Wrap width of the lyrics column while it was last open, so it does not reflow as it fades out.
    wrap: f32,
}

impl Default for Immersive {
    fn default() -> Self {
        Immersive { on: false, depth: 0, lyrics: true, queue: true, desk: false, desk_to: false, card: None, viz: false, was_fullscreen: false, snap: false, art: Default::default(), list: Default::default(), anim: Default::default(), scroll: 0., queue_at: [0.; 4], wrap: 510. }
    }
}

/// Where the fullscreen queue is scrolled to, driven by song changes, the wheel and its scrollbar.
#[derive(Default)]
struct QueueScroll {
    /// Queue position last scrolled to, so the list follows song changes but not the wheel.
    followed: Option<usize>,
    /// The row at the middle of the column (so it holds its place while the column resizes), and its follow animation
    /// (from, to, start). Kept unclamped, so a column briefly too tall for it doesn't lose the place.
    mid: f32,
    follow: Option<(f32, f32, f64)>,
    /// Where on the scrollbar's thumb it is being held.
    grab: f32,
}

impl QueueScroll {
    /// Takes this frame's input and paints the scrollbar beside `area`. Returns the row at the top of it, and the last such row.
    fn update(&mut self, ui: &mut egui::Ui, area: Rect, s: f32, row_h: f32, n: usize, cur: usize) -> (f32, f32) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let half = area.height() / row_h / 2.;
        let max = (n as f32 - 2. * half).max(0.);
        let top = |mid: f32| (mid - half).clamp(0., max);
        let target = (cur.saturating_sub(1) as f32).min(max) + half;
        match self.followed {
            None => (self.mid, self.follow) = (target, None),
            Some(f) if f != cur => self.follow = Some((top(self.mid) + half, target, now)),
            _ => {}
        }
        self.followed = Some(cur);

        // The scrollbar sits in the gutter right of the rows; its whole height takes the pointer.
        let track = Rect::from_min_max(pos2(area.max.x + 6. * s, area.min.y), pos2(area.max.x + 26. * s, area.max.y));
        let wheel = if ui.rect_contains_pointer(area.union(track)) || crate::phone::player::flinging(&ctx) { ui.input(|i| i.smooth_scroll_delta.y) } else { 0. };
        if wheel != 0. {
            self.follow = None;
            self.mid = (top(self.mid) - wheel / row_h).clamp(0., max) + half;
        }
        let th = (track.height() * 2. * half / n as f32).max(36. * s).min(track.height());
        let free = (track.height() - th).max(1.);
        let bar = (max > 0.).then(|| ui.interact(track, ui.scope_id().with("im-qbar"), Sense::click_and_drag()));
        if let Some((r, at)) = bar.as_ref().filter(|r| r.is_pointer_button_down_on()).and_then(|r| Some((r, r.interact_pointer_pos()?))) {
            let y = track.min.y + free * top(self.mid) / max;
            // A press on the thumb holds it where it was taken; one elsewhere brings its middle to the pointer.
            if r.ctx.input(|i| i.pointer.primary_pressed()) {
                self.grab = if (y..=y + th).contains(&at.y) { at.y - y } else { th / 2. };
            }
            self.follow = None;
            self.mid = ((at.y - self.grab - track.min.y) / free).clamp(0., 1.) * max + half;
        }

        if let Some((from, to, t0)) = self.follow {
            let k = if reduced_motion() { 1. } else { ((now - t0) / 0.5) as f32 };
            self.mid = lerp(from..=to, ease_out_soft(k.min(1.)));
            if k >= 1. {
                self.follow = None;
            } else {
                ctx.request_repaint();
            }
        }
        let qpos = top(self.mid);

        if let Some(r) = bar {
            let held = r.hovered() || r.is_pointer_button_down_on();
            // Only there while the pointer is on the queue.
            let a = ctx.calm_bool(r.id.with("shown"), held || ui.rect_contains_pointer(area.union(track)), 0.2);
            let w = lerp(4. ..=8., ctx.calm_bool(r.id.with("wide"), held, 0.15)) * s;
            let thumb = Rect::from_min_size(pos2(track.center().x - w / 2., track.min.y + free * qpos / max), vec2(w, th));
            ui.painter().rect_filled(thumb, w / 2., white(if held { 0.55 } else { 0.3 } * a));
        }
        (qpos, max)
    }
}

/// The design board everything is laid out on.
const BOARD: egui::Vec2 = vec2(1440., 900.);
const PORTRAIT: egui::Vec2 = vec2(900., 1440.);

fn white(a: f32) -> Color32 {
    Color32::WHITE.gamma_multiply(a)
}

/// The board's scale, size and the mapping from board coordinates to the window.
#[derive(Clone, Copy)]
struct Board {
    s: f32,
    w: f32,
    h: f32,
    origin: egui::Pos2,
}

impl Board {
    fn new(full: Rect) -> Self {
        let tall = full.height() > full.width();
        let min = if tall { PORTRAIT } else { BOARD };
        let s = (full.width() / min.x).min(full.height() / min.y);
        // Only the long side grows with the window.
        let (w, h) = if tall { (min.x, (full.height() / s).max(min.y)) } else { ((full.width() / s).max(min.x), min.y) };
        Board { s, w, h, origin: full.center() - vec2(w, h) * s / 2. }
    }
    fn rect(&self, [x, y, w, h]: [f32; 4]) -> Rect {
        Rect::from_min_size(self.origin + vec2(x, y) * self.s, vec2(w, h) * self.s)
    }
}

// Indices into `layout`.
const MEDIA: usize = 0; // x, y, w, h
const LEFT: usize = 4; // left, width of the controls
const TITLE: usize = 6; // middle, title size, artist size
const SCRUB: usize = 9;
const ROW: usize = 10;
const VOL: usize = 11; // Apple Music's own volume row
const QUEUE: usize = 12; // x, y, w, h
const HEAD: usize = 16; // left, width of the title block
const N: usize = 18;

/// Where everything sits on the board (the mockup's numbers) for one combination of open panels; all plain numbers, so
/// toggling a panel can ease between two of them. `wide` is the aspect of a video, `None` for a square cover.
/// A board taller than it is wide gets the portrait layout.
fn layout(youtube: bool, lyrics: bool, queue: bool, wide: Option<f32>, bw: f32, bh: f32) -> [f32; N] {
    let stacked = |x: f32, y: f32, w: f32, h: f32, q: [f32; 4]| {
        let end = y + h;
        [x, y, w, h, x, w, end + 40., 22., 16., end + 102., end + 158., end + 212., q[0], q[1], q[2], q[3], x, w]
    };
    if bh > bw {
        return portrait(youtube, lyrics, queue, wide, bw, bh);
    }
    if youtube {
        let (w, h, gap) = match wide {
            Some(a) => {
                let w = (495. * a).min(880.);
                (w, w / a, 40.)
            }
            None => (500., 500., 72.),
        };
        let with_queue = (bw - (w + gap + 380.)) / 2.;
        // A square cover has no room for lyrics on it, so they take the queue's column instead of sitting inside it.
        let x = if queue || (lyrics && wide.is_none_or(|a| a < 1.2)) { with_queue } else { (bw - w) / 2. };
        return stacked(x, 92., w, h, [with_queue + w + gap, 92., 380., 772.]);
    }
    // Lyrics push the queue to the right edge; on its own the queue and the cover share the middle.
    let mid = (bw - BOARD.x) / 2.;
    let q = if lyrics { [bw - 370., 202., 320., 540.] } else { [816. + mid, 130., 420., 660.] };
    if lyrics || queue {
        // Lyrics alone: the cover and the lyrics column (the same width as beside the queue, so lines do not reflow) are centred as one group.
        let x = if lyrics && !queue { ((bw - 457. - (bw - 930.)) / 2.).max(40.) } else if lyrics { 40. } else { 244. + mid };
        let w = if lyrics { 400. } else { 460. };
        let h = wide.map_or(w, |a| w / a);
        return stacked(x, 472. - (h + 186.) / 2., w, h, q);
    }
    // Controls only: the cover, then the controls (gap 64 beside a video, 96 a cover), centred as one group.
    let (w, h, gap) = match wide {
        Some(a) => (640., 640. / a, 64.),
        None => (600., 600., 96.),
    };
    let width = (bw - 192. - gap - w).min(560.);
    let x = (bw - w - gap - width) / 2.;
    let left = x + w + gap;
    [x, 472. - h / 2., w, h, left, width, 349., 40., 20., 448., 536., 609., q[0], q[1], q[2], q[3], left, width]
}

/// The portrait board: media on top, controls and panels under it (YouTube Music), or a compact header, the panel, and
/// controls pinned to the bottom (Apple Music). Content starts at 140, clear of a second top-bar line.
fn portrait(youtube: bool, lyrics: bool, queue: bool, wide: Option<f32>, bw: f32, bh: f32) -> [f32; N] {
    const TOP: f32 = 140.;
    if youtube {
        let (w, h) = wide.map_or((680., 680.), |a| {
            let w = (480. * a).min(852.);
            (w, w / a)
        });
        let x = (bw - w) / 2.;
        let y = if queue { TOP } else { ((bh - h - 186.) / 2.).max(TOP) };
        let end = y + h;
        // The queue takes what is left above the visualizer.
        let q = end + 196.;
        return [x, y, w, h, x, w, end + 40., 22., 16., end + 102., end + 158., end + 212., x, q, w, bh - 100. - q, x, w];
    }
    let (x, width) = (60., bw - 120.);
    // Lyrics and queue take turns here.
    let q = [x, 380., width, bh - 695.];
    if lyrics || queue {
        // A small cover beside the title; a video is wider and centred on the same line.
        let (w, h) = wide.map_or((200., 200.), |a| (320., 320. / a));
        let head = x + w + 28.;
        return [x, TOP + 100. - h / 2., w, h, x, width, TOP + 86., 28., 18., bh - 275., bh - 200., bh - 130., q[0], q[1], q[2], q[3], head, x + width - head];
    }
    let (w, h) = wide.map_or((720., 720.), |a| (width, width / a));
    let mx = (bw - w) / 2.;
    let y = ((bh - h - 264.) / 2.).max(TOP);
    let end = y + h;
    [mx, y, w, h, mx, w, end + 50., 32., 19., end + 118., end + 188., end + 250., q[0], q[1], q[2], q[3], mx, w]
}

/// The card the phone's wide player grows out of the mini pill in: its rect, the pill's cover, the progress, how far its
/// backdrop has faded in and whether it is on its way out.
#[derive(Clone, Copy)]
pub(crate) struct WideCard {
    pub rect: Rect,
    pub screen: Rect,
    pub from: Rect,
    pub e: f32,
    pub fade: f32,
    pub leaving: bool,
}

/// The phone's wide player, in points: cover and controls in the middle, or on the left half with the lyrics or queue beside
/// them. The rail of buttons has the right edge. `strip` is the party / lyrics strip under the transport.
fn hand_layout(panel: bool, wide: Option<f32>, w: f32, h: f32, [top, bottom]: [f32; 2], strip: f32) -> [f32; N] {
    let short = h < 600.;
    let avail = w - rail_w(h);
    let (ts, subs) = if short { (19., 13.) } else { (24., 15.) };
    let (y0, y1) = (top + 16., h - bottom - 16.);
    // Under the cover: title, scrubber, transport and the strip.
    let below = 186. + strip;
    let (side, x, y, lx, lw, cy) = if short && !panel {
        let side = (y1 - y0).min(330.);
        let lw = (avail - 56. - side - 56.).min(460.);
        let x = 56. + ((avail - 56. - side - 40. - lw) / 2.).max(0.);
        (side, x, y0 + (y1 - y0 - side) / 2., x + side + 40., lw, (y0 + y1) / 2. - 59. - strip / 2.)
    } else {
        let (lx, lw) = if panel && short {
            (56., (avail / 2. - 56.).min(360.))
        } else {
            let col = if panel { avail / 2. } else { avail };
            let lw = (col - 80.).min(500.);
            ((col - lw) / 2., lw)
        };
        let side = (y1 - y0 - below).min(lw).clamp(60., 420.);
        let y = y0 + ((y1 - y0 - side - below) / 2.).max(0.);
        (side, lx + (lw - side) / 2., y, lx, lw, y + side + 40.)
    };
    let (mw, mh) = wide.map_or((side, side), |a| (side, side / a));
    let px = if short { lx.max(56.) + (avail / 2. - 56.).min(360.) + 28. } else { avail / 2. + 20. };
    let py = y0 + if short { 0. } else { 24. };
    let pw = avail - px - if short { 0. } else { 20. };
    [x, y + (side - mh) / 2., mw, mh, lx, lw, cy, ts, subs, cy + 52., cy + 118., 0., px, py, pw, y1 - py, lx, lw]
}

/// The width the phone's button rail keeps to itself at the right edge.
pub(crate) fn rail_w(h: f32) -> f32 {
    if h < 600. {
        70.
    } else {
        96.
    }
}

/// Where a visualizer style plays in the fullscreen player, and how strongly: behind the content, across the whole window.
/// `k` is the entrance, which grows it into place.
fn stage(style: u8, full: Rect, art: Rect, k: f32) -> (Rect, f32) {
    let low = |h: f32| Rect::from_min_max(pos2(full.min.x, full.max.y - full.height() * h * k), full.max);
    match style {
        // Mirror: out from the middle line.
        2 => (Rect::from_center_size(full.center(), vec2(full.width(), full.height() * 0.8 * k)), 0.26),
        // Ring: a halo around the cover, its inner circle just past the cover's sides.
        5 => (Rect::from_center_size(art.center(), egui::Vec2::splat((art.width() * art.height()).sqrt() * 2.15 * (0.7 + 0.3 * k))), 0.4),
        4 => (low(0.65), 0.4),
        _ => (low(0.6), 0.32),
    }
}

/// A round top-bar button; `on` tints it active.
fn disc(ui: &egui::Ui, t: &Theme, key: &str, at: egui::Pos2, uri: &'static str, on: bool, s: f32) -> egui::Response {
    let rect = Rect::from_center_size(at, vec2(44., 44.) * s);
    let hit = press(ui, key, rect);
    if crate::glass::liquid_on() {
        let gel = crate::liquid::PressEffect::update(ui, &hit, 1.0);
        let body = gel.rect;
        let corner = crate::glass::capsule((body.width(), body.height()));
        let radius = body.width().min(body.height()) * 0.5;
        let tint = on.then_some((Color32::WHITE.gamma_multiply(0.36), 0.35));
        let bd = crate::liquid::surface_adaptive(
            ui.painter(),
            t,
            hit.id,
            body,
            corner,
            radius,
            crate::liquid::MaterialKind::Clear,
            ui.opacity(),
            Some(&gel),
            tint,
            true,
        );
        let ink = bd.ink_theme(t).tx;
        icon_scaled(ui, uri, body.center(), 20. * s, gel.scale, ink);
        return hit;
    }
    ui.painter().circle_filled(at, 22. * s, if on { white(0.92) } else { white(if hit.hovered() { 0.24 } else { 0.14 }) });
    icon(ui, uri, at, 20. * s, if on { Color32::from_gray(24) } else { Color32::WHITE });
    hit
}

/// YouTube's ambient mode: darkness closing in from the edges of the window, centred left of the middle like the media.
fn vignette(p: &egui::Painter, full: Rect, alpha: f32) {
    const N: u32 = 64;
    let c = pos2(full.min.x + full.width() * 0.42, full.min.y + full.height() * 0.48);
    let radii = vec2(full.width() * 0.62, full.height() * 0.7);
    let rings = [(0., 0.), (0.3, 0.2), (0.55, 0.5), (0.8, 0.78), (1., 0.94), (3., 0.94)];
    let mut m = egui::Mesh::default();
    for (k, a) in rings {
        for i in 0..N {
            let (sin, cos) = (i as f32 / N as f32 * std::f32::consts::TAU).sin_cos();
            m.colored_vertex(c + vec2(cos * radii.x, sin * radii.y) * k, Color32::from_rgba_unmultiplied(10, 7, 14, (a * alpha * 255.) as u8));
        }
    }
    for r in 1..rings.len() as u32 {
        for i in 0..N {
            let (a, b) = ((r - 1) * N + i, (r - 1) * N + (i + 1) % N);
            m.indices.extend([a, b, b + N, a, b + N, a + N]);
        }
    }
    p.add(m);
}

/// YouTube's ambient light: `tex`, an [`ambient_image`](crate::gfx::ambient_image) of the media, drawn over the media grown by
/// its blurred margin (and a little more), so light spills from every edge as a soft copy of what is next to it.
fn glow(p: &egui::Painter, tex: egui::TextureId, media: Rect, alpha: f32) {
    use crate::gfx::{GLOW_PAD, GLOW_W};
    let Some([_, th]) = p.ctx().tex_manager().read().meta(tex).map(|m| m.size) else { return };
    let (cw, ch) = (GLOW_W as f32, th.saturating_sub(2 * GLOW_PAD).max(1) as f32);
    let pad = vec2(media.width() / cw, media.height() / ch) * GLOW_PAD as f32;
    let r = media.expand2(pad);
    p.image(tex, Rect::from_center_size(r.center(), r.size() * 1.18), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), white(alpha));
}

/// Darkens the lower part of a video behind its lyrics, following the rounded bottom corners.
fn scrim(p: &egui::Painter, r: Rect, radius: f32, alpha: f32) {
    const ROWS: u32 = 48;
    let top = r.min.y + r.height() * 0.35;
    let mut m = egui::Mesh::default();
    for i in 0..=ROWS {
        // Rows bunch up towards the bottom, where the corner curves.
        let k = 1. - (1. - i as f32 / ROWS as f32).powi(2);
        let y = lerp(top..=r.max.y, k);
        let d = (radius - (r.max.y - y)).max(0.);
        let inset = radius - (radius * radius - d * d).max(0.).sqrt();
        let c = Color32::from_rgba_unmultiplied(10, 7, 14, (k * 0.82 * alpha * 255.) as u8);
        m.colored_vertex(pos2(r.min.x + inset, y), c);
        m.colored_vertex(pos2(r.max.x - inset, y), c);
        if i > 0 {
            let b = i * 2;
            m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
        }
    }
    p.add(m);
}

/// A touch screen has no wheel: dragging a list feeds it wheel delta, coasting after the finger lifts.
pub(super) fn touch_scroll(ui: &mut egui::Ui, area: Rect, key: &str) {
    if !crate::phone::is_phone() {
        return;
    }
    use crate::phone::scroll::{self, Spline};
    let ctx = ui.ctx().clone();
    let r = ui.interact(area, ui.scope_id().with(key), Sense::drag());
    let id = ui.scope_id().with((key, "fling"));
    let mut fling = ctx.data(|d| d.get_temp::<Spline>(id)).unwrap_or_default();
    let (pressed, down, dt) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), i.stable_dt.min(0.05)));
    let caught = pressed.then_some(fling.v != 0.);
    let dy = if down {
        fling = Spline::default();
        if r.dragged() { scroll::dy(&ctx) } else { 0. }
    } else {
        if r.drag_stopped() && scroll::axis(&ctx) == Some(scroll::Axis::Vertical) {
            fling = Spline::new(scroll::velocity(&ctx).y);
        }
        fling.step(dt)
    };
    if fling.v != 0. {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| {
        d.insert_temp(id, fling);
        d.insert_temp(crate::phone::player::fling_id(), dy != 0. && !down);
        if let Some(c) = caught {
            d.insert_temp(crate::phone::player::caught_id(), c);
        }
    });
    if dy != 0. {
        ctx.input_mut(|i| i.smooth_scroll_delta.y += dy);
    }
}

impl Immersive {
    /// The fullscreen lyrics' own scroll, put in the side player's place while they draw, and back again after.
    pub(super) fn swap_lyrics(&mut self, pl: &mut Player) {
        std::mem::swap(&mut pl.lyr_anim, &mut self.anim);
        std::mem::swap(&mut pl.scroll, &mut self.scroll);
    }

    /// How far the lyrics are scrolled, and the row in the middle of the queue.
    #[cfg(feature = "testctl")]
    pub(crate) fn lyrics_at(&self) -> f32 {
        self.anim.shown.first().copied().unwrap_or(self.scroll)
    }

    #[cfg(feature = "testctl")]
    pub(crate) fn queue_at_row(&self) -> f32 {
        self.list.mid
    }

    /// Lyrics and queue open on what is playing.
    pub(super) fn show_from_start(&mut self) {
        (self.list.followed, self.anim) = (None, Default::default());
    }
}

impl App {
    pub fn set_immersive(&mut self, ctx: &egui::Context, on: bool) {
        if on == self.im.on || on && !crate::phone::is_phone() && !self.has_song() {
            return;
        }
        self.im.on = on;
        if on {
            self.im.depth = self.back.len();
            self.im.list.followed = None;
            self.im.anim = Default::default();
            self.im.snap = true;
            self.im.was_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            (self.me_menu, self.party_open, self.ctx_menu, self.vol_open, self.lib_menu) = (None, None, None, false, false);
        }
        if !crate::phone::is_phone() && !self.im.was_fullscreen && (!on || !self.opts.immersive_window) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }

    /// Leaves the fullscreen player. On a phone the layout lives in the expanded player's card, so leaving slides the
    /// card down and the phone's own state clears once it is gone.
    fn close_immersive(&mut self, ctx: &egui::Context) {
        if crate::phone::is_phone() {
            self.phone.anim.close();
            return;
        }
        self.set_immersive(ctx, false);
    }

    /// `t` is the opacity: the fullscreen player crossfades with the app under it.
    pub fn immersive(&mut self, ui: &mut egui::Ui, full: Rect, t: f32) {
        self.immersive_at(ui, full, t, 0.);
    }

    /// The fullscreen layout in `full`; `round` is the corner radius of the phone's player card it sits in (0 for the
    /// desktop window), so its backdrop and corner shapes match the card while it is still growing out of the pill.
    pub(crate) fn immersive_at(&mut self, ui: &mut egui::Ui, full: Rect, t: f32, round: f32) {
        let app_theme = self.t;
        self.t = self.theme_for(true);
        let url = self.pl.song().and_then(|s| s.thumbnail.clone());
        if let Some(Some(Some(tone))) = url.as_deref().map(|u| self.g.tone(u)) {
            self.t = Theme::tinted(tone, true);
        }
        self.immersive_inner(ui, full, t, url, round);
        self.t = app_theme;
    }

    fn immersive_inner(&mut self, ui: &mut egui::Ui, full: Rect, t: f32, url: Option<String>, round: f32) {
        let ctx = ui.ctx().clone();
        let th = self.t;
        let swap = self.im.desk_to != self.im.desk;
        let gone = tween(&ctx, egui::Id::unique("im-desk"), swap as u8 as f32, if swap { 0.14 } else { 0.26 }, ease_in_out);
        if swap && gone >= 1. {
            self.im.desk = self.im.desk_to;
            (self.im.snap, self.im.list.followed, self.im.anim) = (true, None, Default::default());
        }
        // The contents' own opacity; the backdrop stays through the change.
        let (open, seen) = (t, 1. - gone);
        let t = t * seen;
        // A phone or tablet in the hand gets the touch layout, laid out in points; Desk mode there is the desktop's own.
        let hand = crate::phone::is_phone() && !self.im.desk;
        let youtube = !hand && self.opts.immersive_style == 1;
        let mut ui = App::region(ui, full);
        let ui = &mut ui;
        // The card's backdrop comes in well before its controls, and its cover never leaves.
        let card = self.im.card;
        let back = card.map_or(full, |c| c.rect);
        ui.set_opacity(card.map_or(open, |c| c.fade));
        // Nothing underneath may be clicked through it.
        ui.interact(full, ui.scope_id().with("im-block"), Sense::click_and_drag());
        let p = ui.painter().clone();
        let b = if hand { Board { s: 1., w: full.width(), h: full.height(), origin: full.min } } else { Board::new(full) };
        let s = b.s;
        let tall = !hand && b.h > b.w;
        // In portrait Apple Music only one panel fits, and so in the hand. Lyrics win, without touching the saved toggles.
        let one_panel = hand || tall && !youtube;
        let insets = if hand {
            let m = crate::phone::layout::metrics(&ctx, full);
            [m.top, m.bottom]
        } else {
            [0.; 2]
        };
        let strip = if hand { self.room_strip_h(&ctx) } else { 0. };

        // Backdrop: a new cover replaces the shown one only once its blur and size have loaded, so the media morphs to the
        // new cover's shape as the new cover crossfades in, never with the old one stretched into it.
        // Asked at the largest bucket: the media animates between sizes, and sizing the request by it would fetch and upload a
        // new copy of the cover at every 64px step, mid-animation.
        let thumb_aspect = |u: &str| cover_aspect(&ctx, u, vec2(800., 800.));
        let ready = url.as_deref().is_none_or(|u| self.g.backdrop(&ctx, u).is_some() && thumb_aspect(u).is_some());
        if ready && url.as_deref() != self.im.art.top() {
            if self.im.snap {
                self.im.art.snap(url.clone());
            } else {
                self.im.art.show(url.clone(), ctx.input(|i| i.time));
            }
        }
        // Held until the window has faded in and the cover has loaded.
        let snap = self.im.snap;
        self.im.snap &= t < 1. || !ready;
        let still = snap || reduced_motion();

        // A video's thumbnail is wide: "Video" plays it, "Song" shows the thumbnail, still wide (unless videos are set to crop).
        let is_wide = |a: Option<f32>| a.filter(|a| *a > 1.2);
        let song_wide = is_wide(url.as_deref().and_then(thumb_aspect)).is_some();
        let thumb_wide = is_wide(self.im.art.top().and_then(thumb_aspect));
        let videos = self.sources.can("yt", "video") && cfg!(feature = "video");
        let want = (videos && self.video_on && song_wide).then(|| self.pl.song().map(|s| s.vid.clone())).flatten().filter(|v| !v.is_empty());
        #[cfg(feature = "video")]
        let frame = if self.im.on { self.video_frame(&ctx, want.as_deref(), self.video_h, youtube) } else { None };
        #[cfg(not(feature = "video"))]
        let frame: Option<(egui::TextureHandle, f32)> = want.and(None);
        let square = |a: Option<f32>| a.is_none_or(|a| a < 1.2);
        let wide = frame.as_ref().map(|f| f.1).or(thumb_wide).filter(|_| self.opts.cover_style != 2);
        #[cfg(feature = "video")]
        let live_glow = self.video.as_ref().filter(|_| frame.is_some()).and_then(|v| v.glow());
        #[cfg(not(feature = "video"))]
        let live_glow: Option<egui::TextureId> = None;

        // Opening or closing a panel eases everything to its new place.
        let (lyr, que) = (self.im.lyrics, self.im.queue && !(one_panel && self.im.lyrics));
        // Motion starts quickly and settles softly; only crossfades ease in and out.
        let secs = if still { 0. } else { 0.45 };
        let lk = tween(&ctx, egui::Id::unique("im-lyr"), lyr as u8 as f32, secs, ease_out_soft);
        let qk = tween(&ctx, egui::Id::unique("im-que"), que as u8 as f32, secs, ease_out_soft);
        let at = |l, q| if hand { hand_layout(l || q, wide, b.w, b.h, insets, strip) } else { layout(youtube, l, q, wide, b.w, b.h) };
        // Every number eases on its own, so a cover turning into a video moves as smoothly as a panel opening.
        let target = at(lyr, que);
        let v: [f32; N] = std::array::from_fn(|i| tween(&ctx, egui::Id::unique(("im-v", i)), target[i], secs, ease_out_soft));
        let art = b.rect([v[MEDIA], v[MEDIA + 1], v[MEDIA + 2], v[MEDIA + 3]]);
        let framed = self.opts.cover_style == 1 || wide.is_some();
        let art = Rect::from_center_size(art.center(), art.size() * crate::player::pause_scale(&ctx, ui.scope_id().with("im-shrink"), framed && !self.pl.playing));
        // The mockup rounds a video less than a cover in Apple Music's layout.
        let r = if wide.is_some() && !youtube { 10. } else { 14. } * s;
        // Follows the eased layout, so a panel or a new media shape moves it smoothly too.
        if que || self.im.queue_at[2] == 0. {
            self.im.queue_at = std::array::from_fn(|i| v[QUEUE + i]);
        }
        if lyr && !hand {
            self.im.wrap = if tall { b.w - 120. } else { b.w - 930. };
        }
        // A panel is only visible once the rest has mostly moved out of its way, and gone before it moves back.
        let shown = |k: f32| ((k - 0.4) / 0.6).clamp(0., 1.);
        let (la, qa) = (shown(lk), shown(qk));

        let covers: Vec<(String, f32)> = self.im.art.layers(&ctx, if still { 0. } else { ART_FADE }).into_iter().filter_map(|(u, k)| Some((u?, k))).collect();
        let blurs: Vec<_> = covers.iter().filter_map(|(u, k)| Some((self.g.backdrop(&ctx, u)?, *k))).collect();
        let cur = covers.last().and_then(|(u, _)| self.g.backdrop(&ctx, u));
        // The visualizer rises in rather than cutting in: MilkDrop fades over the backdrop, the others grow into their stage.
        let vk = tween(&ctx, egui::Id::unique("im-viz"), (self.im.viz && self.opts.viz_style > 0) as u8 as f32, if still { 0. } else { 0.6 }, ease_out);
        let milk_k = if self.opts.viz_style == crate::viz::MILKDROP { vk } else { 0. };
        let milk = milk_k > 0.;
        // The two styles light the room differently: that eases across too.
        let yk = tween(&ctx, egui::Id::unique("im-yt"), youtube as u8 as f32, if reduced_motion() { 0. } else { 0.4 }, ease_in_out);
        p.rect_filled(back, rad(round), th.s1.lerp_to_gamma(Color32::from_rgb(12, 9, 16), yk));
        for (tex, a) in blurs {
            // The texture comes dimmed to 150/255; ambient mode wants 55% of the undimmed cover.
            let tint = white(a).lerp_to_gamma(Color32::from_rgba_premultiplied((238. * a) as u8, (238. * a) as u8, (238. * a) as u8, (140. * a) as u8), yk);
            egui::Image::new(sized(tex, 1.)).fit_to_exact_size(back.size()).uv(backdrop_uv(fill_anchor(full), back)).corner_radius(rad(round)).tint(tint).paint_at(ui, back);
        }
        if yk > 0. && milk_k < 1. {
            vignette(&p, full, (1. - milk_k) * yk);
        }
        if youtube && milk_k < 1. {
            // Ambient mode follows a playing video live: the room takes its colours and its edges spill out of it as it plays.
            let lv = tween(&ctx, egui::Id::unique("im-live"), live_glow.is_some() as u8 as f32, if still { 0. } else { 0.8 }, ease_in_out);
            // The live copy goes with its video, so it only fades in; the cover's light fades back in under it when it stops.
            let live = live_glow;
            let room = (1. - milk_k) * seen;
            for (u, a) in covers.iter().map(|(u, k)| (u.as_str(), *k)) {
                let k = crate::gfx::cover_shown(&ctx, u, art.size());
                if let Some(tex) = ambient_cover(&ctx, u, art.size()) {
                    glow(&p, tex, art, k * a * room * (1. - lv));
                }
            }
            if let Some(tex) = live {
                glow(&p, tex, art, lv * room);
            }
        }
        if milk {
            crate::viz_pm::paint(ui, full, &crate::viz::pcm(&self.pl.engine), open * milk_k, 0.);
            p.rect_filled(full, 0., Color32::from_black_alpha((90. * milk_k) as u8));
        }
        if milk {
            crate::viz::repaint(&ctx, &crate::viz::levels(&ctx, &self.pl.engine));
        } else if vk > 0. && self.opts.viz_style > 0 {
            let lv = crate::viz::levels(&ctx, &self.pl.engine);
            crate::viz::repaint(&ctx, &lv);
            let (area, a) = stage(self.opts.viz_style, full, art, vk);
            crate::viz::draw(&p, self.opts.viz_style, area, &lv, white(a * vk * seen));
        }

        // Opening from the mini pill the cover grows out of the pill's own, as on the upright card.
        let mut r = r;
        let art = match card.filter(|c| c.e < 0.999) {
            Some(c) => {
                let (rise, grow) = self.phone.anim.flight(c.e, c.leaving, 0.);
                // `full` rides the card: the flight ends where the cover rests.
                let dest = art.translate(vec2(0., c.screen.min.y - full.min.y));
                r = lerp(crate::phone::mini::ART_R as f32..=r, grow);
                Rect::from_min_size(
                    pos2(lerp(c.from.min.x..=dest.min.x, grow), lerp(c.from.min.y..=dest.min.y, rise)),
                    vec2(lerp(c.from.width()..=dest.width(), grow), lerp(c.from.height()..=dest.height(), grow)),
                )
            }
            None => art,
        };
        ui.set_opacity(if card.is_some() { seen } else { t });
        // In flight the cover is not cut off by the shrinking card.
        let clip = ui.clip_rect();
        if card.is_some_and(|c| c.e < 0.999) {
            ui.set_clip_rect(ctx.content_rect());
        }
        shadow(&ui.painter().clone(), art, r, 12, 40, (110. * card.map_or(t, |c| c.fade)) as u8);
        match covers.split_last() {
            Some(((u, k), under)) => {
                for (u, k) in under {
                    paint_cover(ui, u, art, rad(r), Color32::WHITE.gamma_multiply(ease_in_out(*k)));
                }
                paint_cover(ui, u, art, rad(r), white(if under.is_empty() { 1. } else { ease_in_out(*k) }));
            }
            None => {
                p.rect_filled(art, rad(r), th.s3);
                icon(ui, icon!("song"), art.center(), 96. * s, th.tf);
            }
        }
        let vf = ctx.calm_bool_ease(ui.scope_id().with("im-vid"), frame.is_some(), if still { 0. } else { ART_FADE }, ease_in_out);
        if let Some((tex, a)) = &frame {
            egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(art.size()).uv(crop_uv(*a, art.width() / art.height())).corner_radius(rad(r)).tint(white(vf)).paint_at(ui, art);
        }
        #[cfg(feature = "video")]
        if self.im.on && want.is_some() && self.video.as_ref().is_some_and(|v| v.waiting(self.pl.heard(), self.pl.dur())) {
            p.rect_filled(art, rad(r), Color32::from_black_alpha((90. * t) as u8));
            crate::page::spinner(&p, art.center(), 22. * s, ctx.input(|i| i.time) as f32, white(t));
        }
        ui.set_clip_rect(clip);
        ui.set_opacity(t);
        let p = ui.painter().clone();
        let mut menu = None;
        let cover_hit = ui.interact(art, ui.scope_id().with("im-cover"), Sense::click());
        if let (true, Some(pos), Some(song)) = (cover_hit.secondary_clicked(), cover_hit.interact_pointer_pos(), self.pl.song()) {
            menu = Some((None, (pos, Target::Track(song.track()))));
        }

        // Lyrics: their own column (Apple Music), or over the media (YouTube Music), as a strip along the bottom of a video.
        if la > 0. {
            {
                // Over the media (YouTube Music) the lyrics are the same component as everywhere else, in a strip along the
                // bottom of a video or across a dimmed cover.
                // A square cover moves its lyrics between a column beside it and over it; they fade out and back in around the switch.
                let swap = if youtube && square(wide) && !tall { ((qk - 0.5) * 2.).abs() } else { 1. };
                let la = la * swap;
                let (body, clip, size) = if youtube && square(wide) && !tall && qk < 0.5 {
                    let body = b.rect([v[QUEUE], 92., v[QUEUE + 2], 772.]);
                    (body, body.expand2(vec2(GLOW_ROOM, 0.)), s)
                } else if youtube {
                    let body = if !square(wide) {
                        scrim(&p, art, r, la);
                        Rect::from_min_max(pos2(art.min.x + 40. * s, lerp(art.min.y..=art.max.y, 0.35)), pos2(art.max.x - 40. * s, art.max.y))
                    } else {
                        p.rect_filled(art, rad(r), Color32::from_rgba_unmultiplied(10, 7, 14, (140. * la) as u8));
                        art.shrink2(vec2(36. * s, 0.))
                    };
                    (body, art, s)
                } else if hand {
                    // The target, not the animation, so lines do not reflow while the cover moves over.
                    let q = at(true, false);
                    let body = b.rect([q[QUEUE], q[QUEUE + 1], q[QUEUE + 2], q[QUEUE + 3]]);
                    (body, body.expand2(vec2(GLOW_ROOM, 0.)), if b.h < 600. { 1. } else { 1.5 })
                } else {
                    // The wrap width follows the target, not the animation, so lines do not reflow while panels move.
                    let body = b.rect(if tall { [60., 370., self.im.wrap, b.h - 685.] } else { [v[LEFT] + v[LEFT + 1] + 57., 90., self.im.wrap, 750.] });
                    (body, body.expand2(vec2(GLOW_ROOM, 0.)), 1.4 * s)
                };
                touch_scroll(ui, body, "im-lyr-drag");
                let mut region = App::region(ui, clip);
                region.set_opacity(t * la);
                let edge = cur.filter(|_| !youtube && vk == 0.).map(|tex| (tex, full, fill_anchor(full)));
                self.im.swap_lyrics(&mut self.pl);
                self.lyrics_view(&mut region, body, clip, th, t * la, size, true, edge);
                self.im.swap_lyrics(&mut self.pl);
            }
        }

        // Title, scrubber and transport.
        let (title, artist) = self.pl.song().map_or_else(|| ("Nothing playing".to_string(), "Pick a song to start listening".to_string()), |s| (s.title.clone(), s.artist_line().to_string()));
        let artist_id = self.pl.song().and_then(|s| s.artist_id.clone());
        let empty = self.pl.song().is_none();
        let l = b.rect([v[LEFT], v[TITLE], v[LEFT + 1], 0.]);
        let (x0, x1) = (l.min.x, l.max.x);
        let w = x1 - x0;
        let at_y = |y: f32| b.origin.y + y * s;
        let head = b.rect([v[HEAD], v[TITLE], v[HEAD + 1], 0.]);
        let (hx, hx1) = (head.min.x, head.max.x);
        let cy = at_y(v[TITLE]);
        let (ts, subs) = (v[TITLE + 1] * s, v[TITLE + 2] * s);
        let tw = (head.width() - 100. * s).max(0.);
        let title_r = title_trunc(ui, &p, pos2(hx, cy - ts * 0.15), tw, &title, font_w(ts, Weight::Bold), white(1.), None);
        let ay = cy + ts * 0.5 + subs * 0.8;
        let mark = self.pl.song().filter(|_| self.sources.multi()).map_or(0., |s| crate::live::source_mark_at(ui, &th, &s.source, &self.sources.name(&s.source), hx, ay, subs, white(0.72)));
        let artist_r = trunc(&p, pos2(hx + mark, ay), tw - mark, &artist, font(subs), white(0.72));
        let (mut open_title, mut open_artist) = (false, None);
        if !empty {
            let resp = ui.interact(title_r, ui.scope_id().with("im-title"), Sense::click());
            link_hover(&ctx, &p, &resp, title_r, white(1.));
            open_title = resp.clicked();
            if let Some(s) = self.pl.song() {
                for (r, i, id) in super::artist_spans(&p, artist_r, font(subs), &s.artist.split(", ").collect::<Vec<_>>(), &s.artist_ids, artist_id.as_deref()) {
                    let resp = ui.interact(r, ui.scope_id().with(("im-artist", i)), Sense::click());
                    link_hover(&ctx, &p, &resp, r, white(0.72));
                    if resp.clicked() {
                        open_artist = Some(id);
                    }
                }
            }
            let icons_y = cy + 5. * s;
            if glyph_button(ui, "im-fav", pos2(hx1 - 74. * s, icons_y), 44. * s, if self.pl.liked { icon!("starf") } else { icon!("star") }, 22. * s, if self.pl.liked { th.ax } else { white(1.) }).clicked() {
                self.pl.set_like(&ctx);
            }
            let more = Rect::from_center_size(pos2(hx1 - 22. * s, icons_y), vec2(44., 44.) * s);
            if glyph_button(ui, "im-more", more.center(), 44. * s, icon!("more"), 22. * s, white(1.)).clicked() {
                if let Some(song) = self.pl.song() {
                    menu = Some((Some(more), (pos2(more.min.x - 200., more.max.y + 6.), Target::Track(song.track()))));
                }
            }
        }

        let fade_k = self.fade();
        let pl = &mut self.pl;
        let dur = pl.dur();
        let scrub = Rect::from_center_size(pos2((x0 + x1) / 2., at_y(v[SCRUB])), vec2(w, 6. * s));
        if let Some(f) = bar(ui, "im-scrub", scrub, white(0.25), white(1.), pl.frac(), true, &pl.engine.cached(dur)) {
            pl.pos = f * dur;
            pl.scrub = true;
        } else if pl.scrub {
            pl.scrub = false;
            pl.seek(pl.pos);
        }
        p.text(pos2(x0, scrub.max.y + 15. * s), Align2::LEFT_CENTER, clock(pl.pos), font(12. * s), white(0.7));
        p.text(pos2(x1, scrub.max.y + 15. * s), Align2::RIGHT_CENTER, format!("−{}", clock((dur - pl.pos).max(0.))), font(12. * s), white(0.7));

        // YouTube Music keeps volume left of the transport and the modes right; Apple Music frames the transport with the modes.
        let row = at_y(v[ROW]);
        let centre = (x0 + x1) / 2.;
        let (xs, gap) = if youtube { ([x1 - 74. * s, x1 - 22. * s], 58. * s) } else { ([x0 + 22. * s, x1 - 22. * s], w * 0.22) };
        let buffering = pl.buffering();
        for (i, (ic, size)) in [(icon!("rw"), 28.), ("", 38.), (icon!("ff"), 28.)].into_iter().enumerate() {
            let at = pos2(centre + (i as f32 - 1.) * gap, row);
            if i == 1 && buffering {
                crate::page::spinner(&p, at, 14. * s, ctx.input(|i| i.time) as f32, white(1.));
            }
            let col = if i == 1 && buffering { Color32::TRANSPARENT } else { white(if empty { 0.5 } else { 1. }) };
            if (i == 0 && pl.neighbour(1.).is_none()) || (i == 2 && pl.neighbour(-1.).is_none()) {
                icon(ui, ic, at, size * s, white(0.3));
                continue;
            }
            let hit = if i == 1 { play_button(ui, ("im-tr", i), at, 56. * s, size * s, col, pl.playing) } else { glyph_button(ui, ("im-tr", i), at, 56. * s, ic, size * s, col) };
            if hit.clicked() {
                match i {
                    0 => pl.prev(&ctx),
                    1 => pl.toggle(&ctx),
                    _ => pl.next(&ctx),
                }
            }
        }
        let liquid = crate::glass::liquid_on();
        if liquid {
            crate::glass::new_layer(ui.ctx());
        }
        let modes = [(icon!("shuf"), pl.shuffle), (if pl.repeat == 2 { icon!("rep1") } else { icon!("rep") }, pl.repeat != 0)];
        for (i, (ic, on)) in modes.into_iter().enumerate().filter(|_| !hand) {
            let at = pos2(xs[i], row);
            if liquid {
                let rect = Rect::from_center_size(at, vec2(44., 44.) * s);
                let hit = press(ui, ("im-pm", i), rect);
                let gel = crate::liquid::PressEffect::update(ui, &hit, 1.0);
                let body = gel.rect;
                let corner = crate::glass::capsule((body.width(), body.height()));
                let radius = body.width().min(body.height()) * 0.5;
                let tint = on.then_some((Color32::WHITE.gamma_multiply(0.36), 0.35));
                let bd = crate::liquid::surface_adaptive(
                    ui.painter(),
                    &th,
                    hit.id,
                    body,
                    corner,
                    radius,
                    crate::liquid::MaterialKind::Clear,
                    ui.opacity(),
                    Some(&gel),
                    tint,
                    true,
                );
                let ink_t = bd.ink_theme(&th);
                let ink = if on { ink_t.tx } else { ink_t.tx.gamma_multiply(0.82) };
                icon_scaled(ui, ic, body.center(), 20. * s, gel.scale, ink);
                if hit.clicked() {
                    match i {
                        0 => pl.toggle_shuffle(),
                        _ => pl.toggle_repeat(),
                    }
                }
            } else {
                if on {
                    p.circle_filled(at, 20. * s, white(0.18));
                }
                if glyph_button(ui, ("im-pm", i), at, 44. * s, ic, 20. * s, white(if on { 1. } else { 0.75 })).clicked() {
                    match i {
                        0 => pl.toggle_shuffle(),
                        _ => pl.toggle_repeat(),
                    }
                }
            }
        }
        // (left, right, middle)
        let (a, z, vy) = if youtube {
            let bar_w = if wide.is_some() { 110. } else { 64. };
            (x0, x0 + (bar_w + 56.) * s, row)
        } else {
            (x0, x1, at_y(v[VOL]))
        };
        let vol_rect = if hand { Rect::NOTHING } else { Rect::from_min_max(pos2(a + 28. * s, vy - 2.5 * s), pos2(z - 28. * s, vy + 2.5 * s)) };
        if !hand {
            icon(ui, icon!("vlo"), pos2(a + 9. * s, vy), 20. * s, white(0.85));
            icon(ui, icon!("vhi"), pos2(z - 9. * s, vy), 20. * s, white(0.85));
            if let Some(v) = bar(ui, "im-vol", vol_rect, white(0.25), white(1.), self.volume, false, &[]) {
                self.volume = v;
                pl.engine.set_volume(v * fade_k);
            }
        }
        // The scrubber and volume rows, so the phone's card knows a press there is the slider's and not a swipe.
        ui.ctx().data_mut(|d| {
            d.insert_temp(crate::phone::player::bars_id(), [scrub.expand2(vec2(0., 14.)), vol_rect.expand2(vec2(0., 14.)), Rect::NOTHING])
        });
        if let Some(e) = &pl.error {
            trunc(&p, pos2(x0, row.max(vy) + 42. * s), w, e, font(12. * s), white(0.8));
        }
        // The lyrics view has no footer here, so their provider joins the quality line.
        let by = match &self.pl.lyr {
            Lyr::Done(Some(l)) => Some(format!("Lyrics by {}", l.provider)),
            _ => None,
        };
        let by_alts = self.pl.has_alt_lyrics();
        let mut cycle = None;
        let q = self.pl.quality_label();
        // In the hand it sits under the lyrics, the one place with room.
        if (q.is_some() || by.is_some()) && (!hand || self.im.lyrics) {
            let ic = q.as_ref().map(|q| q.0);
            let label = [q.map(|q| q.1), by].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let f = font(12. * s);
            let pad = if ic.is_some() { 20. * s } else { 0. };
            let mid = if hand { b.rect([v[QUEUE], 0., v[QUEUE + 2], 0.]).center().x } else { full.center().x };
            let x = mid - (text_w(&p, &label, f.clone()) + pad) / 2.;
            let y = full.max.y - 20. * s - if hand { insets[1] / 2. } else { 0. };
            if let Some(ic) = ic {
                icon(ui, ic, pos2(x + 7. * s, y), 13. * s, white(0.65));
            }
            let end = x + pad + text_w(&p, &label, f.clone());
            p.text(pos2(x + pad, y), Align2::LEFT_CENTER, label, f, white(0.65));
            if by_alts && self.im.lyrics {
                cycle = chevron_pair(ui, "im-lyr-prov", pos2(end + 14. * s, y), pos2(end + 38. * s, y), 12. * s, white(0.65));
            }
        }
        if let Some(fwd) = cycle {
            self.pl.cycle_lyrics(fwd);
        }

        if qa > 0. {
            let area = b.rect(self.im.queue_at).translate(vec2(48. * s * (1. - qk), 0.));
            touch_scroll(ui, area, "im-queue-drag");
            let mut q = App::region(ui, full);
            q.set_opacity(t * qa);
            if let Some(m) = self.immersive_queue(&mut q, area, s, youtube) {
                menu = Some((None, m));
            }
        } else {
            // Only once it has faded out, so it does not jump while closing.
            self.im.list.followed = None;
        }

        // The party / lyrics strip sits under the transport, drawn by the phone's own code.
        if hand && strip > 0. {
            self.room_strip(ui, Rect::from_min_size(pos2(x0, at_y(v[ROW]) + 40.), vec2(w, crate::phone::party_ui::ROOM_H)));
        }

        // Top bar: leave, song/video, then the panel toggles.
        let top = full.min.y + 50. * s;
        let edge = 62. * s;
        // Fullscreen inside the window leaves the titlebar covered, so its buttons come along.
        if self.opts.custom_titlebar && !crate::phone::is_phone() && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            self.window_controls(ui, Rect::from_min_size(full.min, vec2(full.width(), 30.)));
        }
        if liquid {
            crate::glass::new_layer(ui.ctx());
        }
        let leave;
        if hand {
            leave = self.hand_rail(ui, full, insets[0], videos && song_wide);
        } else {
        // Across a desk the top buttons fade away once nobody has touched the screen for a while.
        if crate::phone::is_phone() {
            let (id, now) = (ui.scope_id().with("im-idle"), ctx.input(|i| i.time));
            let touched = ctx.input(|i| i.pointer.any_down());
            let last = ctx.data(|d| d.get_temp::<f64>(id)).filter(|_| !touched && !snap).unwrap_or(now);
            ctx.data_mut(|d| d.insert_temp(id, last));
            let awake = now - last < 5.;
            if awake {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(5. - (now - last)));
            }
            ui.multiply_opacity(ctx.calm_bool(id.with("k"), awake, 0.4));
        }
        leave = disc(ui, &th, "im-leave", pos2(full.min.x + edge, top), icon!("shrink"), false, s).tip(&th, "Leave fullscreen (Esc)").clicked();
        if videos && song_wide {
            // A party pill leaves no room beside it on the narrow board: take a second line.
            let y = if tall && self.party.room.is_some() { top + 52. * s } else { top };
            let pill = Rect::from_center_size(pos2(full.center().x, y), vec2(176., 44.) * s);
            // The selection slides along the track; the quality pill slides out from under the switch as one surface with it,
            // its label fading in once it is clear.
            let mk = tween(&ctx, egui::Id::unique("im-media-k"), self.video_on as u8 as f32, if still { 0. } else { 0.3 }, ease_out_soft);
            let label = format!("{}p", self.video_h);
            let qw = text_w(&p, &label, font_w(14. * s, Weight::Semi)) + 28. * s;
            let q = Rect::from_min_size(pos2(lerp(pill.max.x - qw..=pill.max.x + 8. * s, mk), pill.min.y), vec2(qw, 44. * s));
            let hit = press(ui, "im-vq", q.intersect(Rect::everything_right_of(pill.max.x))).tip(&th, "Video quality (right-click for lower)");
            let live = mk > 0.9;
            let inactive_ink = if liquid {
                let pill_bd = crate::liquid::surface_adaptive(
                    &p,
                    &th,
                    ui.scope_id().with("im-media-pill"),
                    pill,
                    crate::glass::capsule((pill.width(), pill.height())),
                    pill.height() * 0.5,
                    crate::liquid::MaterialKind::Clear,
                    ui.opacity(),
                    None,
                    None,
                    true,
                );
                if mk > 0.35 && q.max.x > pill.max.x + 1.0 {
                    let q_alpha = ui.opacity() * ((mk - 0.35) / 0.65).clamp(0., 1.);
                    let gel = crate::liquid::PressEffect::update(ui, &hit, if live { 1.0 } else { 0.0 });
                    let body = gel.rect;
                    let q_bd = crate::liquid::surface_adaptive(
                        &p,
                        &th,
                        hit.id,
                        body,
                        crate::glass::capsule((body.width(), body.height())),
                        body.height() * 0.5,
                        crate::liquid::MaterialKind::Clear,
                        q_alpha,
                        Some(&gel),
                        None,
                        true,
                    );
                    let q_ink = q_bd.ink_theme(&th).tx.gamma_multiply(((mk - 0.5) / 0.5).clamp(0., 1.));
                    p.text(body.center(), Align2::CENTER_CENTER, &label, font_w(14. * s * gel.scale, Weight::Semi), q_ink);
                }
                pill_bd.ink_theme(&th).tx
            } else {
                crate::gfx::pill_union(&p, &[pill, q], white(0.14));
                if live && hit.hovered() {
                    p.rect_filled(q, rad(22. * s), white(0.1));
                }
                p.text(q.center(), Align2::CENTER_CENTER, &label, font_w(14. * s, Weight::Semi), white(((mk - 0.5) / 0.5).clamp(0., 1.)));
                Color32::WHITE
            };
            let hs = crate::app::VIDEO_HEIGHTS;
            let i = hs.iter().position(|h| *h == self.video_h).unwrap_or(0);
            if live && hit.clicked() {
                self.video_h = hs[(i + 1) % hs.len()];
            } else if live && hit.secondary_clicked() {
                self.video_h = hs[(i + hs.len() - 1) % hs.len()];
            }
            p.rect_filled(Rect::from_min_size(pill.min + vec2(3. + mk * 85., 3.) * s, vec2(85., 38.) * s), rad(19. * s), white(0.92));
            for (i, name) in ["Song", "Video"].into_iter().enumerate() {
                let r = Rect::from_min_size(pill.min + vec2(3. + i as f32 * 85., 3.) * s, vec2(85., 38.) * s);
                let on = 1. - (mk - i as f32).abs().min(1.);
                p.text(r.center(), Align2::CENTER_CENTER, name, font_w(14. * s, Weight::Semi), mix(inactive_ink, Color32::from_gray(24), on));
                let missing = i == 1 && crate::app::ffmpeg_missing();
                let hit = press(ui, ("im-media", i), r);
                if missing {
                    hit.tip(&th, "Videos are disabled: ffmpeg was not found. Install it and restart");
                } else if hit.clicked() {
                    self.video_on = i == 1;
                }
            }
        }
        let mut right = full.max.x - edge;
        let step = 52. * s;
        if disc(ui, &th, "im-queue", pos2(right, top), icon!("que"), que, s).tip(&th, "Queue").clicked() {
            self.im.queue = !que;
            self.im.lyrics &= !(one_panel && !que);
        }
        right -= step;
        if disc(ui, &th, "im-controls", pos2(right, top), icon!("sliders"), !lyr && !que, s).tip(&th, "Controls only").clicked() {
            (self.im.lyrics, self.im.queue) = (false, false);
        }
        right -= step;
        if disc(ui, &th, "im-lyrics", pos2(right, top), icon!("lyr"), lyr, s).tip(&th, "Lyrics").clicked() {
            self.im.lyrics = !lyr;
            self.im.queue &= !(one_panel && !lyr);
        }
        right -= step;
        if self.opts.viz_style > 0 {
            let r = disc(ui, &th, "im-viz", pos2(right, top), icon!("viz"), self.im.viz, s).tip(&th, "Visualizer");
            if let (true, Some(pos)) = (r.secondary_clicked(), r.interact_pointer_pos()) {
                self.ctx_menu = Some((pos, Target::VizStyle));
            }
            if r.clicked() {
                self.im.viz = !self.im.viz;
            }
            right -= step;
        }
        if self.party.room.is_some() {
            // The titlebar's party pill, scaled up as a whole to the top bar's buttons; its own layer carries the scale, so
            // its faces, springs and hit areas all stay as they are.
            let anchor = pos2(right + 22. * s, top);
            let k = 44. * s / (2. * crate::party_bubbles::R);
            let tf = egui::emath::TSTransform::from_translation(anchor.to_vec2()) * egui::emath::TSTransform::from_scaling(k) * egui::emath::TSTransform::from_translation(-anchor.to_vec2());
            let layer = egui::LayerId::new(egui::Order::Middle, ui.scope_id().with("im-party"));
            ctx.set_transform_layer(layer, tf);
            let mut pu = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(tf.inverse() * full));
            pu.set_clip_rect(tf.inverse() * full);
            self.party_button(&mut pu, anchor.x, anchor.y, true);
            self.party_btn = tf * self.party_btn;
        }
        }

        if leave && crate::phone::is_phone() && !hand {
            // Back to the touch player, not all the way out.
            self.im.desk_to = false;
        } else if leave {
            self.close_immersive(&ctx);
        }
        if open_title {
            if let Some(tr) = self.pl.song().map(Song::track) {
                self.close_immersive(&ctx);
                self.open_song(tr);
            }
        }
        if let Some(id) = &open_artist {
            self.close_immersive(&ctx);
            self.open_artist(id);
        }
        if let Some((btn, m)) = menu {
            self.toggle_menu(btn, m);
        }
    }

    /// The phone's wide player: the card's grab handle on top, and everything that is not transport in a rail under the right thumb.
    /// Returns whether leave was tapped.
    fn hand_rail(&mut self, ui: &mut egui::Ui, full: Rect, top: f32, video: bool) -> bool {
        let grab = pos2(full.center().x, full.min.y + top + 10.);
        ui.painter().rect_filled(Rect::from_center_size(grab, vec2(40., 5.)), rad(2.5), white(0.4));
        let leave = press(ui, "im-leave", Rect::from_center_size(grab, vec2(120., 28.))).clicked();
        let (lyr, que) = (self.im.lyrics, self.im.queue && !self.im.lyrics);
        let repeat = if self.pl.repeat == 2 { icon!("rep1") } else { icon!("rep") };
        let mut items = vec![(0, icon!("lyr"), lyr), (1, icon!("que"), que), (2, icon!("shuf"), self.pl.shuffle), (3, repeat, self.pl.repeat != 0)];
        if video {
            items.push((4, icon!("vid"), self.video_on));
        }
        if video && self.video_on {
            items.push((7, icon!("expand"), false));
        }
        if self.opts.viz_style > 0 {
            items.push((5, icon!("viz"), self.im.viz));
        }
        // Desk mode needs a screen big enough to watch from across a room.
        if full.width().min(full.height()) >= 600. {
            items.push((6, icon!("tv"), false));
        }
        let size: f32 = if full.height() < 600. { 46. } else { 56. };
        let x = full.max.x - rail_w(full.height()) / 2. - 4.;
        let pill = Rect::from_center_size(pos2(x, full.center().y), vec2(size + 10., items.len() as f32 * size + 12.));
        let p = ui.painter().clone();
        p.rect_filled(pill, rad(pill.width() / 2.), white(0.09));
        p.rect_stroke(pill, rad(pill.width() / 2.), egui::Stroke::new(1., white(0.11)), egui::StrokeKind::Inside);
        for (n, (key, ic, on)) in items.into_iter().enumerate() {
            let at = pos2(x, pill.min.y + 6. + size * (n as f32 + 0.5));
            if on {
                p.circle_filled(at, size / 2. - 3., white(0.2));
            }
            if !glyph_button(ui, ("im-rail", key), at, size, ic, 22., white(if on { 1. } else { 0.8 })).clicked() {
                continue;
            }
            match key {
                0 => (self.im.lyrics, self.im.queue) = (!lyr, false),
                1 => (self.im.lyrics, self.im.queue) = (false, !que),
                2 => self.pl.toggle_shuffle(),
                3 => self.pl.toggle_repeat(),
                4 => self.video_on = !self.video_on,
                5 => self.im.viz = !self.im.viz,
                7 => self.set_cinema(ui.ctx(), true),
                _ => self.im.desk_to = true,
            }
        }
        leave
    }

    /// The contents of a tablet's card, around the cover the mini player draws: title, scrubber, transport, and either the
    /// cover or the queue above them. `a` is their opacity.
    pub(crate) fn phone_card(&mut self, ui: &mut egui::Ui, rect: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let app_theme = self.t;
        self.t = self.theme_for(true);
        let mut ui = App::region(ui, rect);
        let ui = &mut ui;
        ui.set_opacity(a);
        let p = ui.painter().clone();
        let q = crate::app::anim(&ctx, "card-queue", self.phone.anim.card_queue);
        let at = |x: f32, y: f32| rect.min + vec2(x, y);
        p.rect_filled(Rect::from_center_size(at(rect.width() / 2., 10.), vec2(40., 5.)), rad(2.5), white(0.4));

        let (title, artist) = self.pl.song().map_or_else(Default::default, |s| (s.title.clone(), s.artist_line().to_string()));
        let tx = at(lerp(28.0..=92., q), lerp(286.0..=42., q));
        let tw = rect.max.x - 28. - tx.x;
        trunc(&p, tx, tw, &title, font_w(lerp(19.0..=16., q), Weight::Bold), white(1.));
        trunc(&p, tx + vec2(0., 23.), tw, &artist, font(13.), white(0.7));

        let mut menu = None;
        if q > 0.5 {
            let area = Rect::from_min_max(at(20., 96.), at(rect.width() - 20., 312.));
            touch_scroll(ui, area, "card-q-drag");
            let mut list = App::region(ui, area);
            list.set_opacity(a * (2. * q - 1.));
            menu = self.immersive_queue(&mut list, area, 0.9, true);
        }

        let dur = self.pl.dur();
        let scrub = Rect::from_min_size(at(28., 334.), vec2(rect.width() - 56., 6.));
        if let Some(f) = bar(ui, "card-scrub", scrub, white(0.25), white(1.), self.pl.frac(), true, &self.pl.engine.cached(dur)) {
            self.pl.pos = f * dur;
            self.pl.scrub = true;
        } else if self.pl.scrub {
            self.pl.scrub = false;
            self.pl.seek(self.pl.pos);
        }
        let row = |x: f32, y: f32| at(rect.width() / 2. + x, y);
        if glyph_button(ui, "card-prev", row(-84., 376.), 52., icon!("rw"), 26., white(1.)).clicked() {
            self.pl.prev(&ctx);
        }
        if play_button(ui, "card-play", row(0., 376.), 56., 34., white(1.), self.pl.playing).clicked() {
            self.pl.toggle(&ctx);
        }
        if glyph_button(ui, "card-next", row(84., 376.), 52., icon!("ff"), 26., white(1.)).clicked() {
            self.pl.next(&ctx);
        }
        if glyph_button(ui, "card-lyr", row(-140., 416.), 40., icon!("lyr"), 20., white(0.85)).clicked() {
            // Lyrics need the room: straight to the full screen with them.
            (self.im.lyrics, self.im.queue, self.view) = (true, false, PlayerView::Lyrics);
            self.phone.anim.open();
        }
        if self.phone.anim.card_queue {
            p.circle_filled(row(0., 416.), 17., white(0.2));
        }
        if glyph_button(ui, "card-que", row(0., 416.), 40., icon!("que"), 20., white(0.85)).clicked() {
            self.phone.anim.card_queue = !self.phone.anim.card_queue;
        }
        if glyph_button(ui, "card-full", row(140., 416.), 40., icon!("expand"), 20., white(0.85)).clicked() {
            self.view = PlayerView::Art;
            self.phone.anim.open();
        }
        self.t = app_theme;
        if let Some(m) = menu {
            self.toggle_menu(None, m);
        }
    }

    /// The whole queue with the current song highlighted. Returns the menu to open, if one was asked for.
    /// `youtube`: the recommendations column, which hangs from the top instead of centring.
    /// Rows are one size whatever is playing, so the list never rescales under the reader. Scrolled by hand rather
    /// than by a `ScrollArea`, so a song change glides to the new song.
    // ponytail: no drag-to-reorder here; the side player's queue has it.
    pub(super) fn immersive_queue(&mut self, ui: &mut egui::Ui, area: Rect, s: f32, youtube: bool) -> Option<(egui::Pos2, Target)> {
        let (n, cur) = (self.pl.queue.len(), self.pl.cur);
        if n == 0 {
            ui.painter().text(area.left_top() + vec2(8., 20.), Align2::LEFT_CENTER, "Nothing in the queue", font(14. * s), white(0.7));
            return None;
        }
        let ctx = ui.ctx().clone();
        let row_h = 60. * s;
        let thumb = vec2(44., 44.) * s;
        let pad = if youtube { 10. } else { 12. } * s;
        // A short queue sits in the middle of its column (Apple Music) or at its top (YouTube Music).
        let area = if youtube { area } else { Rect::from_center_size(area.center(), vec2(area.width(), area.height().min(n as f32 * row_h))) };
        let (qpos, max) = self.im.list.update(ui, area, s, row_h, n, cur);

        let ui = &mut App::region(ui, area);
        let (layer, start) = (ui.layer_id(), ui.ctx().graphics(|g| g.get(ui.layer_id()).map_or(0, |l| l.next_idx().0)));
        let (mut play, mut menu) = (None, None);
        let pl = &self.pl;
        let names = (self.sources.multi() && crate::sources::mixed(pl.queue.iter().map(Song::source))).then(|| self.sources.names());
        let first = qpos.floor() as usize;
        let last = ((qpos + area.height() / row_h).ceil() as usize + 1).min(n);
        for i in first..last {
            let song = &pl.queue[i];
            let r = Rect::from_min_size(pos2(area.min.x, area.min.y + (i as f32 - qpos) * row_h), vec2(area.width(), row_h));
            let resp = ui.interact(r, ui.scope_id().with(("im-q", i)), Sense::click());
            let mut p = ui.painter().clone();
            // Read off the pointer, not `resp`, so the row stays lit under its own button.
            if i == cur || ui.rect_contains_pointer(r) {
                p.rect_filled(r, rad(10. * s), white(if i == cur { 0.16 } else { 0.08 }));
            }
            // Each cover keeps its own shape inside the row's thumbnail slot.
            let slot = Rect::from_center_size(pos2(r.min.x + pad + thumb.x / 2., r.center().y), thumb);
            let art = match song.thumbnail.as_deref().and_then(|u| cover_aspect(&ctx, u, thumb)) {
                Some(a) if a > thumb.x / thumb.y => Rect::from_center_size(slot.center(), vec2(thumb.x, thumb.x / a)),
                Some(a) => Rect::from_center_size(slot.center(), vec2(thumb.y * a, thumb.y)),
                None => slot,
            };
            // Nothing can play it: grey and dim.
            let dead = pl.off_of(song).is_some();
            let dim = if dead { 0.4 } else { 1. };
            p.multiply_opacity(dim);
            match &song.thumbnail {
                Some(u) if dead => paint_cover_gray(ui, u, art, rad(6. * s), white(dim)),
                Some(u) => paint_cover(ui, u, art, rad(6. * s), Color32::WHITE),
                None => {
                    p.rect_filled(art, rad(6. * s), white(0.12));
                }
            }
            let tx = slot.max.x + 12. * s;
            let tw = (r.max.x - 52. * s - tx).max(0.);
            title_trunc(ui, &p, pos2(tx, r.center().y - 9. * s), tw, &song.title, font_w(14. * s, Weight::Semi), Color32::WHITE, song.explicit.then_some((14., white(0.65))));
            let mark = names.as_ref().map_or(0., |n| {
                let sid = if song.source() == "youtube" { "yt" } else { song.source() };
                let name = n.iter().find(|(i, _)| i == sid).map_or(sid, |(_, nm)| nm.as_str());
                crate::live::source_mark_at(ui, &self.t, sid, name, tx, r.center().y + 9. * s, 12., white(0.65))
            });
            trunc(&p, pos2(tx + mark, r.center().y + 9. * s), tw - mark, song.artist_line(), font(12. * s), white(0.65));
            let end = pos2(r.max.x - 22. * s, r.center().y);
            let target = || if i > cur { Target::Queue(i) } else { Target::Track(song.track()) };
            if i == cur {
                icon(ui, icon!("vhi"), end, 18. * s, Color32::WHITE);
            } else if glyph_button(ui, ("im-qm", i), end, 32. * s, icon!("more"), 16. * s, white(0.7)).clicked() {
                menu = Some((end + vec2(-200., 16.), target()));
            }
            if let (true, Some(pos)) = (resp.secondary_clicked(), resp.interact_pointer_pos()) {
                menu = Some((pos, target()));
            }
            if resp.clicked() && i != cur && !crate::phone::player::caught(&ctx) {
                play = Some(i);
            }
        }
        // The mockup's mask: an edge with more queue past it fades to nothing over 12% of the column, as a true gradient.
        let fade = area.height() * 0.12;
        let (above, below) = ((qpos * row_h / fade).clamp(0., 1.), (((max - qpos) * row_h) / fade).clamp(0., 1.));
        if above > 0. || below > 0. {
            let edge = |d: f32, k: f32| 1. - k * (1. - (d / fade).clamp(0., 1.));
            crate::gfx::fade_painted(&ctx, layer, start, &[area.min.y, area.min.y + fade, area.max.y - fade, area.max.y], |p| edge(p.y - area.min.y, above) * edge(area.max.y - p.y, below));
        }
        if let Some(i) = play {
            self.pl.play_at(&ctx, i, 0.);
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_scrollbar_drag_then_wheel_stays_put() {
        use egui::{Event, Modifiers, PointerButton, TouchPhase};
        let ctx = egui::Context::default();
        let area = Rect::from_min_size(pos2(100., 100.), vec2(300., 600.));
        let mut list = QueueScroll::default();
        let (mut time, mut at) = (0., 0.);
        let mut frame = |events: Vec<Event>| {
            time += 1. / 60.;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 800.))), events, ..Default::default() };
            let mut out = 0.;
            ctx.run_ui(input, |ui| out = list.update(ui, area, 1., 60., 50, 0).0).textures_delta.clear();
            out
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let wheel = |y| Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., y), phase: TouchPhase::Move, modifiers: Modifiers::NONE, source: egui::MouseWheelSource::Wheel };
        // The thumb starts at the top of the gutter right of the rows; take it and pull it down.
        let (from, to) = (pos2(416., 110.), pos2(416., 410.));
        frame(vec![]);
        frame(vec![Event::PointerMoved(from)]);
        frame(vec![button(from, true)]);
        frame(vec![Event::PointerMoved(to)]);
        let dragged = frame(vec![button(to, false)]);
        assert!(dragged > 15., "drag moved to row {dragged}");
        frame(vec![Event::PointerMoved(pos2(250., 400.))]);
        // A wheel notch moves on from there instead of jumping elsewhere.
        frame(vec![wheel(-40.)]);
        for _ in 0..30 {
            at = frame(vec![]);
        }
        assert!(at > dragged && at < dragged + 2., "wheel went from {dragged} to {at}");
    }

    #[test]
    fn layout_matches_the_mockup() {
        let media = |youtube, lyrics, queue, wide| layout(youtube, lyrics, queue, wide, BOARD.x, BOARD.y)[..4].to_vec();
        assert_eq!(media(true, true, true, None), [244., 92., 500., 500.]);
        assert_eq!(media(true, true, true, Some(16. / 9.)), [70., 92., 880., 495.]);
        assert_eq!(media(true, true, true, Some(4. / 3.)), [180., 92., 660., 495.]);
        assert_eq!(media(false, true, true, None), [40., 179., 400., 400.]);
        assert_eq!(media(false, false, false, None), [96., 172., 600., 600.]);
        // Controls only is centred at any width, and a wider window moves the queue with the right edge.
        for (wide, bw) in [(None, BOARD.x), (None, 1600.), (Some(16. / 9.), BOARD.x), (Some(16. / 9.), 1920.)] {
            let v = layout(false, false, false, wide, bw, BOARD.y);
            assert_eq!(v[MEDIA], bw - v[LEFT] - v[LEFT + 1]);
        }
        assert_eq!(layout(false, true, true, None, 1600., BOARD.y)[QUEUE], 1230.);
    }

    #[test]
    fn the_hand_layout_fits_its_screen() {
        for (w, h) in [(915., 411.), (1280., 800.), (800., 600.)] {
            for (panel, strip) in [(false, 0.), (true, 0.), (false, 52.), (true, 52.)] {
                let v = hand_layout(panel, None, w, h, [24., 24.], strip);
                assert!(v[MEDIA] >= 0. && v[MEDIA] + v[MEDIA + 2] <= w - rail_w(h), "{w}x{h} {panel} cover");
                assert!(v[ROW] + 28. + strip <= h, "{w}x{h} {panel} transport {}", v[ROW]);
                assert!(!panel || v[LEFT] + v[LEFT + 1] <= v[QUEUE], "{w}x{h} overlap");
                assert!(v[QUEUE] + v[QUEUE + 2] <= w - rail_w(h));
            }
        }
    }

    #[test]
    fn portrait_layout_fits_the_board() {
        // 1080x1920, 1200x1920, a very tall window, and one barely taller than wide.
        for (w, h) in [(1080., 1920.), (1200., 1920.), (1080., 2560.), (1000., 1001.)] {
            let b = Board::new(Rect::from_min_size(pos2(0., 0.), vec2(w, h)));
            assert!(b.h > b.w && b.w * b.s <= w + 0.5 && b.h * b.s <= h + 0.5);
            for (youtube, lyrics, queue, wide) in (0..16).map(|i| (i & 1 > 0, i & 2 > 0, i & 4 > 0, (i & 8 > 0).then_some(16. / 9.))) {
                let v = layout(youtube, lyrics, queue, wide, b.w, b.h);
                assert!(v[MEDIA] >= 0. && v[MEDIA] + v[MEDIA + 2] <= b.w && v[MEDIA + 1] >= 140.);
                assert!(v[MEDIA + 1] + v[MEDIA + 3] < v[SCRUB] && v[SCRUB] < v[ROW] && v[ROW] < b.h - 60.);
                assert!(v[HEAD + 1] > 300. && v[HEAD] + v[HEAD + 1] <= b.w);
                // The queue holds at least five rows.
                if queue {
                    assert!(v[QUEUE + 3] >= 300. && v[QUEUE + 1] + v[QUEUE + 3] <= b.h);
                }
            }
        }
    }
}
