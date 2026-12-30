//! Phone UI: the mini player pill and the animation state it shares with the expanded player (`PlayerAnim`).
//! Mockup: `#pl` (GEO.s, `layout()`), the pointer handlers (`TH_OPEN`, `TH_CLOSE`, `RES`, `HTH`) and `swipeTrack`.

use super::gesture::{haptic, Haptic, PULL_CLOSE, PULL_OPEN};
use super::layout::EDGE;
use super::motion::{Spring, H, M, P};
use super::scroll::Axis;
use crate::app::App;
use crate::gfx::{bezier, font, font_w, icon, rad, shadow, tween, trunc, Weight};
use eframe::egui::{self, lerp, pos2, vec2, Context, CornerRadius, Id, Pos2, Rect, Ui};

/// Mini pill geometry in points (BitChord's): 56 tall, as wide as the dock, `BOTTOM` above the screen's bottom edge (the dock sits under it).
pub const H_MINI: f32 = 56.;
pub const BOTTOM: f32 = 100.;
/// The cover's side, its insets in the pill and its corner.
pub(crate) const ART: f32 = 40.;
const ART_AT: egui::Vec2 = vec2(12., 8.);
pub(crate) const ART_R: f32 = 8.;
/// Horizontal swipe distance that arms prev/next.
const HTH: f32 = 62.;
const FLICK: f32 = 300.;
const LEAN: f32 = 56.;

/// The player's open/close and mode springs, kept in `App::phone.anim`. The mini pill and the expanded player (phone/player.rs)
/// are one morphing element: the mini sets `p` (pull up / tap), the player draws the whole thing for `p > 0` and may close it.
pub struct PlayerAnim {
    /// 0 mini pill .. 1 fully open. Interruptible; keeps the finger's velocity.
    pub p: Spring,
    /// 0 cover view .. 1 lyrics / queue view (the player sets `m.to`).
    pub m: Spring,
    /// Horizontal jelly of the mini pill (-1 left .. 1 right).
    pub h: Spring,
    /// Continuous track-swipe offset in song-widths (`0` at rest): the title rows in the pill and player slide by
    /// `k.x * pitch`, so stacked swipes shift `k.x` by `-dir` on commit and glide to `0` without snapping.
    pub k: Spring,
    /// Points the player's framed cover leans after a sideways drag: it trails the finger and tops out at [`LEAN`].
    pub lean: Spring,
    /// Whether there is a next and a previous song, and the screen width a drag is measured against.
    can: [bool; 2],
    width: f32,
    drag: Option<Drag>,
    /// The finger is on the pill and drives `p` / `h` / `k` (their springs do not step).
    hold_p: bool,
    hold_h: bool,
    hold_k: bool,
    /// 0 the pill .. 1 the card a tablet has between the pill and the full screen. The full player grows out of either.
    pub c: Spring,
    /// The card shows the queue instead of the cover.
    pub card_queue: bool,
    /// When the card was last touched; left alone it goes back to the pill.
    used: f64,
    hold_c: bool,
    /// Extra space under the dock when the system's gesture bar is taller than the mockup's; set by the shell each frame.
    pub lift: f32,
    /// 0 floating above the dock .. 1 docked between the collapsed circles; set by the shell each frame.
    pub dock_k: f32,
    /// Last at rest fully open (not as the pill): the cover flies back on its closing curve.
    pub leaving: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    o: egui::Pos2,
    /// 0 undecided, 1 horizontal, 2 vertical.
    mode: u8,
    dx: f32,
    /// `k.x` at the moment horizontal tracking started, so catching a moving swipe never snaps.
    k0: f32,
    armed: bool,
    /// Where `p` was when the press began (0 mini, 1 open).
    base: f32,
    /// Never a track swipe: it began on a button of the pill (a tap there), or on a list or slider of the player.
    btn: bool,
    /// A pull down from here closes the player.
    close: bool,
}

impl Default for PlayerAnim {
    fn default() -> Self {
        PlayerAnim { p: Spring::new(0., P.0, P.1), m: Spring::new(0., M.0, M.1), h: Spring::new(0., H.0, H.1), k: Spring::new(0., 360., 38.), lean: Spring::new(0., 170., 24.), can: [false; 2], width: 400., drag: None, hold_p: false, hold_h: false, hold_k: false, lift: 0., dock_k: 0., leaving: false, c: Spring::new(0., P.0, P.1), card_queue: false, used: 0., hold_c: false }
    }
}

impl PlayerAnim {
    /// A pull down is closing the player right now.
    pub fn closing(&self) -> bool {
        self.drag.is_some_and(|d| d.mode == 2 && d.base == 1.)
    }


    /// A pill / pull drag is in progress.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Drops a drag and lets the springs run again; for when whatever was reading the finger is gone.
    pub fn cancel_drag(&mut self) {
        self.drag = None;
        self.hold_p = false;
        self.hold_h = false;
        self.hold_k = false;
        self.hold_c = false;
        self.p.to = self.p.to.round();
        self.c.to = self.c.to.round();
        self.h.to = 0.;
        self.k.to = 0.;
    }

    /// Sideways drag: the neighbouring song comes in with the finger, with a tick on crossing the point where release
    /// changes track. Past an end of the queue it only gives a little.
    fn track_drag(&mut self, d: &mut Drag, p: Pos2) {
        d.dx = p.x - d.o.x;
        let there = self.can[(d.dx > 0.) as usize];
        let delta = if there { d.dx } else { super::gesture::rubber(d.dx, HTH) } / self.width;
        self.k.x = d.k0 + delta;
        self.k.to = self.k.x;
        self.k.v = 0.;
        let arm = there && d.dx.abs() >= HTH;
        if arm != d.armed {
            d.armed = arm;
            if arm {
                haptic(Haptic::Tick);
            }
        }
    }

    /// Release of a sideways drag: past the point, or flicked, returns the skip direction (`-1` next, `1` prev) and
    /// shifts `k.x` by `-dir` so the new current song stays at the exact same pixel and glides smoothly to `0`.
    fn track_release(&mut self, d: Drag, vx: f32) -> Option<f32> {
        let dir = d.dx.signum();
        let go = self.can[(d.dx > 0.) as usize] && d.dx != 0. && (d.armed || (vx.abs() > FLICK && vx.signum() == dir && d.dx.abs() > 20.));
        self.k.to = 0.;
        let mut v = (vx / self.width).clamp(-6., 6.);
        if go {
            haptic(Haptic::Confirm);
            self.k.x -= dir;
        }
        // Keep flick momentum without letting a high release speed overshoot past 0.
        if v * self.k.x < 0. {
            let max_v = 14. * self.k.x.abs();
            v = v.clamp(-max_v, max_v);
        }
        self.k.kick(v);
        go.then_some(dir)
    }

    /// How far the cover's centre and size have come on its flight to the full player at `e`. Out of the card it keeps to
    /// the card's own pace, so it stays inside it; out of the small pill it has its own curves (`flight_curves`).
    pub(crate) fn flight(&self, e: f32, leaving: bool, va: f32) -> (f32, f32) {
        let c = self.c.x.clamp(0., 1.);
        let (rise, grow) = crate::player::flight_curves(e, leaving, va);
        (lerp(rise..=e, c), lerp(grow..=e, c))
    }

    /// Open fraction 0..1.
    pub fn e(&self) -> f32 {
        self.p.x.clamp(0., 1.)
    }

    pub fn open(&mut self) {
        self.p.to = 1.;
    }

    /// `v`: velocity in fractions/s (negative closes faster), 0 when not flung.
    pub fn open_with(&mut self, v: f32) {
        self.p.to = 1.;
        self.p.kick(v);
    }

    pub fn close(&mut self) {
        self.p.to = 0.;
    }

    pub fn close_with(&mut self, v: f32) {
        self.p.to = 0.;
        self.p.kick(v);
    }

    /// Fully closed and at rest: only the mini pill is on screen.
    pub fn is_mini(&self) -> bool {
        self.p.x.abs() < 1e-3 && self.p.to == 0.
    }

    /// What the full player grows out of: the pill (floating at `dock_k = 0`, docked at 1), or the card it grows into first.
    pub fn mini_rect(&self, full: Rect) -> Rect {
        let pill = mini_rect_at(full, self.lift, self.dock_k);
        let c = self.c.x.clamp(0., 1.);
        if c == 0. {
            return pill;
        }
        let rest = mini_rect(full, self.lift);
        let x = if super::layout::rail(full) { rest.max.x - CARD.x } else { rest.center().x - CARD.x / 2. };
        let card = Rect::from_min_size(pos2(x, rest.max.y - CARD.y), CARD);
        Rect::from_min_max(pill.min + (card.min - pill.min) * c, pill.max + (card.max - pill.max) * c)
    }

    /// The morphing player rect for `e`: the mini pill (`mini_rect`) at 0, `full` at 1.
    pub fn rect(&self, full: Rect) -> Rect {
        let (a, b) = (self.mini_rect(full), full);
        let e = self.e();
        Rect::from_min_max(pos2(lerp(a.min.x..=b.min.x, e), lerp(a.min.y..=b.min.y, e)), pos2(lerp(a.max.x..=b.max.x, e), lerp(a.max.y..=b.max.y, e)))
    }

    /// Continuous corner radius in points for [`rect`](Self::rect): `H_MINI * 0.5` (`28.0`, or `24.0` when docked) at `e = 0`, morphing smoothly to `0.0` at full screen (`e = 1`).
    pub fn radius_f32(&self) -> f32 {
        let r0 = lerp((H_MINI * 0.5)..=(super::shell::DOCK_H_MINI * 0.5), self.dock_k.clamp(0., 1.));
        lerp(r0..=0., self.e())
    }

    /// Corners of [`rect`](Self::rect).
    pub fn radius(&self) -> CornerRadius {
        rad(self.radius_f32())
    }

    /// Steps the springs not held by a finger; asks for frames until all rest. Call once per frame, before drawing.
    pub fn tick(&mut self, ctx: &Context) {
        let dt = ctx.input(|i| i.unstable_dt);
        let calm = crate::gfx::reduced_motion();
        // Only changes at either end, so the cover never jumps when a drag or spring turns round midway.
        if self.p.x >= 0.999 {
            self.leaving = true;
        } else if self.p.x <= 0.001 {
            self.leaving = false;
        }
        self.lean.to = self.drag.filter(|d| d.mode == 1).map_or(0., |d| LEAN * (d.dx / (LEAN * 3.)).tanh());
        let held = [self.hold_p, self.hold_h, self.hold_k, false, false, self.hold_c];
        let mut busy = false;
        for (s, h) in [&mut self.p, &mut self.h, &mut self.k, &mut self.m, &mut self.lean, &mut self.c].into_iter().zip(held) {
            if h {
                continue;
            }
            if calm {
                (s.x, s.v) = (s.to, 0.);
            } else {
                s.step(dt);
            }
            busy |= !s.settled();
        }
        // Prevent the player-open spring from overshooting past 0 and bouncing back above the handoff threshold (which flickers).
        if !self.hold_p && self.p.to == 0. && self.p.x <= 0.001 {
            (self.p.x, self.p.v) = (0., 0.);
        }
        if busy || self.drag.is_some() {
            ctx.request_repaint();
        }
    }
}

/// The resting mini pill inside `full`; `lift` is the extra bottom inset beyond the mockup's.
pub fn mini_rect(full: Rect, lift: f32) -> Rect {
    // Beside a rail there is no dock underneath: the pill takes its place.
    let under = if super::layout::rail(full) { 18. } else { BOTTOM };
    let full = super::layout::dock_span(full);
    let b = full.max.y - under - lift;
    let w = super::shell::rest_width(full);
    Rect::from_min_max(pos2(full.center().x - w / 2., b - H_MINI), pos2(full.center().x + w / 2., b))
}

/// The resting mini pill inside `full`, interpolating between floating (`dock_k = 0`) and docked between the two circles (`dock_k = 1`).
pub fn mini_rect_at(full: Rect, lift: f32, dock_k: f32) -> Rect {
    let normal = mini_rect(full, lift);
    let full = super::layout::dock_span(full);
    if dock_k.abs() < 1e-4 {
        return normal;
    }
    let inset = super::shell::DOCK_SIDE_INLINE + super::shell::DOCK_H_MINI + super::shell::DOCK_MINI_GAP;
    let db = full.max.y - lift - super::shell::DOCK_GAP;
    let docked = Rect::from_min_max(
        pos2(full.min.x + inset, db - super::shell::DOCK_H_MINI),
        pos2(full.max.x - inset, db),
    );
    Rect::from_min_max(
        pos2(lerp(normal.min.x..=docked.min.x, dock_k), lerp(normal.min.y..=docked.min.y, dock_k)),
        pos2(lerp(normal.max.x..=docked.max.x, dock_k), lerp(normal.max.y..=docked.max.y, dock_k)),
    )
}

/// Runs `draw` (the title and artist in `column`) slid by `dx`: while off their place they dissolve towards both ends of the
/// column, `pad` being the room left of it. At rest they are drawn untouched.
pub(crate) fn slid<R>(ui: &mut Ui, column: Rect, pad: f32, dx: f32, draw: impl FnOnce(&mut Ui, f32) -> R) -> R {
    if dx == 0. {
        return draw(ui, 0.);
    }
    const FADE: f32 = 24.;
    let (ctx, layer, clip) = (ui.ctx().clone(), ui.layer_id(), ui.clip_rect());
    let window = Rect::from_min_max(pos2(column.min.x - pad, column.min.y), pos2(column.max.x + 10., column.max.y));
    ui.set_clip_rect(window.intersect(clip));
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx().0);
    let out = draw(ui, dx);
    ui.set_clip_rect(clip);
    let k = (dx.abs() / 12.).min(1.);
    crate::gfx::fade_painted(&ctx, layer, start, &[], |p| {
        let edge = ((p.x - window.min.x) / FADE).clamp(0., 1.) * ((window.max.x - p.x) / FADE).clamp(0., 1.);
        lerp(1.0..=edge, k)
    });
    out
}

/// Where a [`marquee`] `run` keeps how far it has moved and how far apart its two copies are (zeros: it fits).
pub(crate) fn marquee_at(run: &str) -> Id {
    Id::NULL.with(("marquee-at", run))
}

/// One line of the player's title or artist in `max` points: too long, it scrolls round after a pause, fading out past
/// both ends (`pad`: the room left of it). `run` names the line so a new text starts from its beginning; `None` holds it
/// still. `explicit` puts the "E" mark after the text. Returns the visible text's rect.
pub(crate) fn marquee(ui: &mut Ui, pos: Pos2, max: f32, pad: f32, text: &str, font: egui::FontId, color: egui::Color32, explicit: Option<(f32, egui::Color32)>, run: Option<&str>) -> Rect {
    const SPEED: f32 = 30.;
    const PAUSE: f32 = 2.5;
    const GAP: f32 = 48.;
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let size = galley.size();
    let full = size.x + explicit.map_or(0., |(s, _)| s + 5.);
    let rect = egui::Align2::LEFT_CENTER.anchor_size(pos, vec2(size.x.min(max), size.y));
    let draw = |ui: &mut Ui, x: f32| {
        ui.painter().galley(pos2(x, rect.min.y), galley.clone(), color);
        if let Some((s, tint)) = explicit {
            icon(ui, icon!("explicit"), pos2(x + size.x + 5. + s / 2., pos.y), s, tint);
        }
    };
    let put = |ui: &Ui, at: (f32, f32)| {
        if let Some(run) = run {
            ui.data_mut(|d| d.insert_temp(marquee_at(run), at));
        }
    };
    if full <= max {
        put(ui, (0., 0.));
        draw(ui, pos.x);
        return rect;
    }
    let mut off = 0.;
    if let Some(run) = run.filter(|_| !crate::gfx::reduced_motion()) {
        let (id, now) = (Id::NULL.with(("marquee", run)), ui.input(|i| i.time));
        let t0 = ui.data(|d| d.get_temp::<(String, f64)>(id)).filter(|s| s.0 == text).map_or(now, |s| s.1);
        ui.data_mut(|d| d.insert_temp(id, (text.to_owned(), t0)));
        let t = (now - t0) as f32 % (PAUSE + (full + GAP) / SPEED) - PAUSE;
        off = t.max(0.) * SPEED;
        if t < 0. {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(-t));
        } else {
            // A frame per physical pixel moved is enough, at most 60 a second.
            let px = SPEED * ui.ctx().pixels_per_point();
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32((1. / px).max(1. / 60.)));
        }
    }
    put(ui, (off, full + GAP));
    let (ctx, layer, clip) = (ui.ctx().clone(), ui.layer_id(), ui.clip_rect());
    let window = Rect::from_min_max(pos2(pos.x - pad, rect.min.y - 4.), pos2(pos.x + max, rect.max.y + 4.));
    ui.set_clip_rect(window.intersect(clip));
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx().0);
    draw(ui, pos.x - off);
    draw(ui, pos.x - off + full + GAP);
    ui.set_clip_rect(clip);
    crate::gfx::fade_painted(&ctx, layer, start, &[], |p| ((p.x - window.min.x) / pad).clamp(0., 1.) * ((window.max.x - p.x) / 24.).clamp(0., 1.));
    rect
}

/// The tablet card's size, the cover's side in it and the seconds it stays untouched.
const CARD: egui::Vec2 = vec2(360., 528.);
const CARD_ART: f32 = 312.;
const CARD_REST: f64 = 5.;

fn ease(x: f32) -> f32 {
    bezier(0.32, 0.72, 0., 1., x)
}

impl App {
    /// The pill's cover in `base`: a fixed height, as wide as the playing video's own shape (square otherwise), so the
    /// player's cover can grow out of it. The width eases between songs.
    pub(crate) fn mini_thumb(&mut self, ctx: &Context, base: Rect) -> Rect {
        let id = Id::NULL.with("mini-thumb-a");
        let on = self.video_on && self.opts.cover_style != 2 && self.sources.can("yt", "video");
        let target = match self.pl.song().and_then(|s| s.thumbnail.as_deref().map(|u| (u, s.vid()))) {
            // Still loading: keep the last width rather than passing through a square.
            Some((u, vid)) => {
                let remembered = ctx.data(|d| d.get_temp::<f32>(crate::gfx::vratio_id(vid)));
                let aspect = remembered
                    .or_else(|| crate::gfx::cover_aspect(ctx, u, vec2(800., 800.)))
                    .or_else(|| crate::gfx::cover_aspect(ctx, u, vec2(ART, ART)));
                aspect.map(|a| if on && a > 1.2 { a.clamp(0.5, 2.4) } else { 1. })
            }
            None => Some(1.),
        };
        let target = target.unwrap_or_else(|| crate::gfx::tween_target(ctx, id).unwrap_or(1.));
        let a = crate::player::ease_to(ctx, id, target, if crate::gfx::reduced_motion() { 0. } else { crate::player::ART_FADE });
        let c = self.phone.anim.c.x.clamp(0., 1.);
        let dk = self.phone.anim.dock_k.clamp(0., 1.);
        let a = lerp(a..=a.min(1.35), dk);
        let s = lerp(1.0..=super::shell::DOCK_H_MINI / H_MINI, dk);
        let pill = Rect::from_min_size(base.min + ART_AT * s, vec2(ART * a, ART) * s);
        if c > 0. {
            // Into the card: full-bleed top cover when cropped/auto-square, framed inset cover when framed or wide video;
            // glides to a mini-thumb heading the queue.
            let q = crate::app::anim(ctx, "card-queue", self.phone.anim.card_queue);
            let bleed = self.opts.cover_style != 1 && a <= 1.2;
            let art = if bleed {
                Rect::from_min_size(base.min, vec2(base.width(), base.width()))
            } else {
                let (mw, mh) = if a > 1.2 { (CARD_ART, CARD_ART / a) } else { (CARD_ART, CARD_ART) };
                let art = Rect::from_min_size(base.min + vec2((base.width() - mw) / 2., 38. + (CARD_ART - mh) / 2.), vec2(mw, mh));
                let ps = crate::player::pause_scale(ctx, Id::NULL.with("card-shrink"), !self.pl.playing && q < 0.5);
                Rect::from_center_size(art.center(), art.size() * lerp(1.0..=ps, c))
            };
            let head = Rect::from_min_size(base.min + vec2(24., 26.), vec2(52., 52.));
            let art = Rect::from_min_max(art.min.lerp(head.min, q), art.max.lerp(head.max, q));
            return Rect::from_min_max(pill.min.lerp(art.min, c), pill.max.lerp(art.max, c));
        }
        pill
    }

    /// Draws the mini pill (shell, pause button, progress; the cover and text too while the player is closed) and runs its gestures.
    /// `search`: 0..1, how far the dock has turned into the search bar (the pill fades down and away). `up`: points the keyboard lifts it. Returns whether it was drawn.
    pub(crate) fn phone_mini(&mut self, ui: &mut Ui, full: Rect, search: f32, up: f32, under_dock: egui::layers::ShapeIdx) -> bool {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let has = self.pl.song().is_some();
        // 0..1 as the pill arrives with the first song: it rises and fades in.
        let shown = tween(&ctx, Id::NULL.with("mini-in"), has as u8 as f32, if crate::gfx::reduced_motion() { 0. } else { 0.4 }, ease);
        if !has {
            // Nothing to show: an open player with no song folds away.
            if self.phone.anim.p.to > 0. {
                self.phone.anim.p.to = 0.;
            }
            return false;
        }
        // Everything the player's first frame needs is ready before it opens: its blurred backdrop and the cover at its large size.
        // Otherwise the card is bare for the round trip and the backdrop pops in, which reads as a blink at the start of the pull.
        if let Some(u) = self.pl.song().and_then(|s| s.thumbnail.clone()) {
            let _ = self.g.card_backdrop(&ctx, &u, None);
            if super::layout::rail(full) {
                let _ = self.g.backdrop(&ctx, &u);
            }
            crate::gfx::preload_cover(&ctx, &u, vec2(full.width(), full.width()));
        }
        let tablet = super::layout::tablet(full);
        if !tablet {
            (self.phone.anim.c.x, self.phone.anim.c.to) = (0., 0.);
        }
        let dk = self.phone.anim.dock_k.clamp(0., 1.);
        let base = self.phone.anim.mini_rect(full);
        let c = self.phone.anim.c.x.clamp(0., 1.);
        let a = &mut self.phone.anim;
        let e = a.e();

        a.width = full.width();
        a.can = [-1., 1.].map(|dir| self.pl.neighbour(dir).is_some());

        let sk = ease(search);
        let drop = sk * 14. + (1. - shown) * 32. - up;
        let fade = (1. - sk.min(1.)) * shown;
        // Hidden entirely while searching and closed.
        if fade < 0.01 && e < 0.01 {
            a.cancel_drag();
            return true;
        }
        let mut hit_rect = a.rect(full);
        if e < 0.02 {
            hit_rect = hit_rect.translate(vec2(0., drop));
        }
        let pause_inset = lerp(32.0..=26., dk);
        let pause_rest = egui::Rect::from_center_size(pos2(base.max.x - pause_inset, base.center().y + drop), vec2(40., 40.));
        // Beside the pause button once another device is there to play on (or is playing).
        let show_devs = self.devices_shown() && (self.pl.remote.is_some() || !self.dev_cards().is_empty());
        let devs_rest = egui::Rect::from_center_size(pause_rest.center() - vec2(48., 0.), vec2(40., 40.));
        let fall = base.min.y - full.min.y;
        let buttons = if show_devs { pause_rest.union(devs_rest) } else { pause_rest };
        // In the card the controls under the cover, and the queue, keep their own presses.
        let buttons = if c > 0.5 { hit_rect.with_min_y(hit_rect.min.y + if self.phone.anim.card_queue { 88. } else { 354. }) } else { buttons };
        // Run the pill/card gesture BEFORE drawing so `phone_mini` and `phone_player` observe the exact same `p.x` and `c.x`
        // within a single frame (otherwise dragging back down to 0 skips drawing in both `phone_mini` and `phone_player`).
        self.phone_mini_gesture(&ctx, hit_rect, buttons, e, fall, tablet);

        let base = self.phone.anim.mini_rect(full);
        let c = self.phone.anim.c.x.clamp(0., 1.);
        // How much of the pill's own contents is left.
        let pill_k = (1. - 2. * c).max(0.);
        let e = self.phone.anim.e();
        let mut rect = self.phone.anim.rect(full);
        // Rubber: the whole pill stretches toward the finger, then springs back with jelly.
        let hx = self.phone.anim.h.x;
        if e < 0.02 && hx.abs() > 1e-3 {
            let w = rect.width();
            let tr = lerp(26.0..=10., dk) * hx.abs();
            let sx = 1. + 0.65 * tr / w;
            let (l, r) = if hx < 0. { (rect.min.x - tr, rect.min.x - tr + w * sx) } else { (rect.max.x + tr - w * sx, rect.max.x + tr) };
            let sy = 1. - 0.05 * hx.abs();
            rect = Rect::from_min_max(pos2(l, rect.center().y - rect.height() * sy / 2.), pos2(r, rect.center().y + rect.height() * sy / 2.));
        }
        super::scroll::block(&ctx, base.expand(4.), false);
        if e < 0.02 {
            rect = rect.translate(vec2(0., drop));
        }
        if e < 0.05 {
            super::lift::under_bar(&ctx, rect.min.y);
        }
        let op = if e < 0.02 { fade } else { 1. };

        let ui = &mut App::region(ui, Rect::from_min_max(full.min, full.max));
        ui.set_opacity(op);
        let p = ui.painter().clone();
        let r = self.phone.anim.radius_f32();
        let rd = rad(r);
        // Registered under the buttons: swallows presses on the pill's background so the page below never sees them.
        let pill_hit = ui.interact(rect, ui.scope_id().with("mini-block"), egui::Sense::click());
        let pe = (e < 0.05 && c < 0.5).then(|| super::liquid::PressEffect::update(ui, &pill_hit, 0.7 * (1.0 - e / 0.05)));
        let rest_rect = rect;
        let rect = pe.map_or(rect, |p| p.rect);
        // The shader draws its own tinted shadow under the glass, so the egui one is only for the frost pass and for
        // the solid player surface the glass fades into (its shadow scales with the glass presence, so this one takes
        // over as the presence goes to zero).
        let solid = (e / 0.3).clamp(0., 1.);
        let alpha = lerp(160.0..=110., dk);
        if !crate::glass::liquid_on() {
            // Closed it falls beneath the dock; it rises over it as the pill turns into the player.
            p.set(under_dock, crate::gfx::shadow_shape(&p, rect, rd, 6, 24, (alpha * (1. - solid)) as u8));
            shadow(&p, rect, rd, 6, 24, (alpha * solid) as u8);
        } else if solid > 0.01 {
            shadow(&p, rect, rd, 6, 24, (alpha * solid) as u8);
        }
        // Frosted while closed; the glass thickens into the player's solid surface as it opens, so the fill never snaps.
        let mini_id = Id::NULL.with("phone-mini-glass");
        let on_glass = crate::glass::liquid_on() && solid < 0.5;
        let bd = super::liquid::backdrop(&ctx, mini_id, t.dark, on_glass);
        let darkness = bd.darkness;
        let mt = if solid > 0.01 { bd.ink_theme(&t).lerp(&t, solid) } else { bd.ink_theme(&t) };
        let size = (rect.width(), rect.height());
        let ((cx, cy), cp) = crate::glass::capsule(size);
        let ((rx, ry), rp) = crate::glass::rounded(size, r);
        let corner_k = (e / 0.15).max(c * 4.).clamp(0., 1.);
        let corner = ((lerp(cx..=rx, corner_k), lerp(cy..=ry, corner_k)), lerp(cp..=rp, corner_k));
        // The thick glass sheets use: the regular kind lets the page's words read through behind the card's own.
        let spec = crate::glass::Spec { thick: c, ..crate::glass::Spec::regular(op * (1. - solid)) }.corner(corner);
        let spec = if let Some(pe) = pe { pe.apply(spec, darkness) } else { spec };
        // The card is dark glass whatever is behind it: its contents are white, like the player's.
        let spec = bd.apply(spec, crate::glass::id_key(mini_id)).dark(lerp(darkness..=1., c));
        let tint = if crate::glass::liquid_on() { t.s2.gamma_multiply(0.22) } else { t.s2 };
        crate::glass::glass(&p, rect, r, tint, t.tx.gamma_multiply(0.09), spec);
        if solid > 0.01 && c < 0.5 {
            p.rect_filled(rect, rd, t.s2.gamma_multiply(solid * op));
        }
        if c > 0. {
            // Keep the card's blurred backdrop solid while expanding to fullscreen so it never dips to flat grey.
            let ca = c * op * if c > 0.5 { 1. } else { 1. - solid };
            let url = self.pl.song().and_then(|s| s.thumbnail.clone());
            let mut painted_blur = false;
            if let Some(tex) = url.as_deref().and_then(|u| self.g.card_backdrop(&ctx, u, None)) {
                egui::Image::new(crate::gfx::sized(tex, 1.)).fit_to_exact_size(rect.size()).corner_radius(rd).tint(egui::Color32::WHITE.gamma_multiply(ca)).paint_at(ui, rect);
                p.rect_filled(rect, rd, egui::Color32::from_black_alpha((72. * ca) as u8));
                painted_blur = true;
            }
            if !painted_blur {
                let shade = if crate::glass::liquid_on() { egui::Color32::from_black_alpha(110) } else { self.theme_for(true).s2 };
                p.rect_filled(rect, rd, shade.gamma_multiply(ca));
            }
            p.rect_stroke(rect, rd, egui::Stroke::new(1., egui::Color32::WHITE.gamma_multiply(0.14 * ca * (1. - solid))), egui::StrokeKind::Inside);
        }

        let delta = rect.center() - rest_rect.center();
        let pause = egui::Rect::from_center_size(pos2(base.max.x - pause_inset, base.center().y + drop) + delta, vec2(40., 40.));
        let devs_r = egui::Rect::from_center_size(pause.center() - vec2(48., 0.), vec2(40., 40.));
        super::liquid::with_on_glass(on_glass, || {
            if e < 0.25 {
                let s = if c > 0. { lerp(1.0..=super::shell::DOCK_H_MINI / H_MINI, dk) } else { rect.height() / H_MINI };
                let thumb_base = self.mini_thumb(&ctx, base);
                let ta = if thumb_base.height() > 0. { thumb_base.width() / thumb_base.height() } else { 1. };
                let thumb = if c > 0. { thumb_base.translate(rect.min - base.min) } else { Rect::from_min_size(rect.min + ART_AT * s, vec2(ART * ta, ART) * s) };
                let extra = thumb.max.x - rect.min.x - (ART_AT.x + ART) * s;
                let (title, artist) = self.pl.song().map_or((String::new(), String::new()), |s| (s.title.clone(), s.artist_line().to_string()));
                let artist = match self.mirror_of() {
                    Some((name, _)) => format!("On {} · {artist}", name.replacen("Your ", "your ", 1).replacen("Another ", "another ", 1)),
                    None => artist,
                };
                let url = self.pl.song().and_then(|s| s.thumbnail.clone());
                let art_o = op * (1. - e / 0.25);
                let fo = art_o * pill_k;
                let art_r = egui::lerp(ART_R * s..=14., c);
                let ui2 = &mut *ui;
                ui2.set_opacity(art_o);
                if e < 0.001 {
                    // From here on the player draws its cover, flying out of the pill. It lands on the pill at rest, so the
                    // cover is drawn there, not on what is left of the card's morph.
                    let q = if c > 0. { crate::app::anim(&ctx, "card-queue", self.phone.anim.card_queue) } else { 0. };
                    let card_bleed = c > 0. && self.opts.cover_style != 1 && ta <= 1.2 && q < 0.5;
                    let (thumb, art_r) = if c > 0. { (thumb, if card_bleed { lerp(ART_R * s..=r, c) } else { art_r }) } else {
                        let morph = self.phone.anim.rect(full);
                        let t_r = (thumb_base.height() * ART_R / ART).round();
                        (thumb_base.translate(rest_rect.min - morph.min), t_r)
                    };
                    if card_bleed {
                        let top_r = art_r.round() as u8;
                        let bot_r = lerp(art_r..=0., (c * (1. - q * 2.)).clamp(0., 1.)).round() as u8;
                        let corners = CornerRadius { nw: top_r, ne: top_r, sw: bot_r, se: bot_r };
                        let fade_k = crate::player::ease_in_out(c.clamp(0., 1.)) * (1. - q * 2.).clamp(0., 1.);
                        if let Some(u) = url.as_deref() {
                            let fade = (fade_k > 0.01).then_some(([0., thumb.height() * 0.42, 0., 0.], [0., fade_k, 0., 0.]));
                            crate::gfx::paint_covers(ui2, &[(u, 1.)], None, thumb, corners, egui::Color32::WHITE, fade);
                        } else {
                            self.thumb(ui2, None, thumb, art_r);
                        }
                        self.phone_video(ui2, thumb, corners, false, egui::Color32::WHITE.gamma_multiply(art_o));
                        if fade_k > 0.01 {
                            // Rounded-top scrim so the grab handle & "Playing from" stay legible without poking past the corners.
                            let sc_h = 64.;
                            let tr = (top_r as f32).min(sc_h);
                            const ROWS: u32 = 24;
                            let mut m = egui::Mesh::default();
                            for i in 0..=ROWS {
                                let k = (i as f32 / ROWS as f32).powi(2);
                                let y = thumb.min.y + k * sc_h;
                                let d = (tr - (y - thumb.min.y)).max(0.);
                                let inset = tr - (tr * tr - d * d).max(0.).sqrt();
                                let col = egui::Color32::from_black_alpha(((1. - k) * 110. * fade_k * art_o) as u8);
                                m.colored_vertex(pos2(thumb.min.x + inset, y), col);
                                m.colored_vertex(pos2(thumb.max.x - inset, y), col);
                                if i > 0 {
                                    let b = i * 2;
                                    m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
                                }
                            }
                            ui2.painter().add(m);
                        }
                    } else {
                        if c > 0.1 {
                            shadow(&ui2.painter().clone(), thumb, art_r, 8, 24, (90. * c * art_o) as u8);
                        }
                        let rd_art = rad(art_r.round());
                        crate::gfx::no_glint(&ctx, true);
                        self.thumb(ui2, url.as_deref(), thumb, art_r.round());
                        crate::gfx::no_glint(&ctx, false);
                        if !self.phone_video(ui2, thumb, rd_art, false, egui::Color32::WHITE.gamma_multiply(art_o)) {
                            crate::gfx::glint(ui2, thumb, rd_art, egui::Color32::WHITE.gamma_multiply(art_o));
                        }
                    }
                }
                ui2.set_opacity(fo);
                let pp = ui2.painter().clone();
                let left_pad = lerp(62.0..=52., dk);
                let right_pad = lerp(64.0..=52., dk) + if show_devs { 48. } else { 0. };
                let (tx, tw) = (rect.min.x + left_pad + extra, (base.width() - left_pad - extra - right_pad).max(0.));
                let column = Rect::from_min_max(pos2(tx, rect.min.y), pos2(tx + tw, rect.max.y));
                let turn = self.phone.anim.k.x;
                let pitch = tw + 21.;
                let step_a = (-turn).floor() as isize;
                let slots: [(isize, Option<(String, String)>); 2] = if turn == 0. {
                    [(0, Some((title, artist))), (0, None)]
                } else {
                    [step_a, step_a + 1].map(|step| {
                        let info = if step == 0 {
                            Some((title.clone(), artist.clone()))
                        } else {
                            self.pl.neighbour_step(step).and_then(|i| self.pl.track_at(i)).map(|tr| (tr.title, tr.artists.join(", ")))
                        };
                        (step, info)
                    })
                };
                slid(ui2, column, 11., turn * pitch, |ui, dx| {
                    for (step, info) in &slots {
                        if let Some((t_str, a_str)) = info {
                            let x = tx + dx + *step as f32 * pitch;
                            trunc(ui.painter(), pos2(x, rect.min.y + 19. * s), tw, t_str, font_w(lerp(14.0..=13., dk), Weight::Bold), mt.tx);
                            trunc(ui.painter(), pos2(x, rect.min.y + 35. * s), tw, a_str, font(lerp(12.0..=11., dk)), mt.tm);
                        }
                    }
                });
                let bar = Rect::from_min_max(pos2(tx, rect.max.y - 13. * s), pos2(rect.max.x - right_pad, rect.max.y - 10. * s));
                if self.pl.remote.is_some() {
                    let inset = rd.nw.max(rd.sw) as f32;
                    pp.rect_filled(Rect::from_min_max(pos2(rect.min.x + inset, rect.max.y - 2.), pos2(rect.max.x - inset, rect.max.y)), 0., t.ax);
                }
                pp.rect_filled(bar, rad(2.), mt.s3);
                pp.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * self.pl.frac(), bar.height())), rad(2.), mt.tx);
                ui2.set_opacity(op);
            }

            // Pause button, fading as the player opens.
            let bo = (1. - e * 4.).clamp(0., 1.) * pill_k;
            if bo > 0. {
                ui.set_opacity(op * bo);
                let buf = self.pl.buffering();
                let hit = ui.interact(pause, ui.scope_id().with("mini-pause"), egui::Sense::click());
                if hit.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let pfx = super::liquid::PressEffect::update(ui, &hit, 1.0);
                let hl_base = if mt.dark { egui::Color32::WHITE } else { egui::Color32::BLACK };
                let hl = hl_base.gamma_multiply(0.05 * pfx.hover + 0.09 * pfx.amount.max(0.0));
                if hl.a() > 0 {
                    ui.painter().circle_filled(pfx.rect.center(), lerp(21.0..=19., dk) * pfx.scale, hl);
                }
                if buf {
                    crate::page::spinner(ui.painter(), pfx.rect.center(), 11., ctx.input(|i| i.time) as f32, mt.tx);
                } else {
                    crate::gfx::icon_scaled(ui, if self.pl.playing { icon!("pause") } else { icon!("play") }, pfx.rect.center(), 26., lerp(1.0..=22. / 26., dk) * pfx.scale, mt.tx);
                }
                crate::gfx::hold_hint(&hit, if self.pl.playing { icon!("pause") } else { icon!("play") });
                if hit.clicked() {
                    self.pl.toggle(&ctx);
                }
                if show_devs {
                    let on = self.pl.remote.is_some();
                    let hit = ui.interact(devs_r, ui.scope_id().with("mini-devices"), egui::Sense::click());
                    if hit.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let dfx = super::liquid::PressEffect::update(ui, &hit, 1.0);
                    let hl = hl_base.gamma_multiply(0.05 * dfx.hover + 0.09 * dfx.amount.max(0.0));
                    if hl.a() > 0 {
                        ui.painter().circle_filled(dfx.rect.center(), lerp(21.0..=19., dk) * dfx.scale, hl);
                    }
                    crate::gfx::icon_scaled(ui, icon!("speaker"), dfx.rect.center(), 22., lerp(1.0..=20. / 22., dk) * dfx.scale, if on { mt.ax } else { mt.tx });
                    crate::gfx::hold_hint(&hit, icon!("speaker"));
                    if hit.clicked() {
                        super::output_ui::open(&ctx);
                    }
                }
                ui.set_opacity(op);
            }
        });
        let card_a = (2. * c - 1.).max(0.) * (1. - 4. * e).max(0.);
        // Only draw `phone_card` here while resting (`e < 0.001`); once `phone_player` takes over the cover (`e >= 0.001`),
        // `phone_player` draws `phone_card` on top of the flying cover so the Z-order never flips on drag up/down.
        if e < 0.001 && card_a > 0. {
            self.phone_card(ui, rect, card_a * op);
        }
        self.phone_card_rest(&ctx, rest_rect, e);
        true
    }

    /// Raw-pointer gestures on the pill (so they never fight the scroll areas): tap opens, up pulls open, left/right swipes tracks.
    /// While the player is open the same drag closes it, but only from the zone the player passes to [`player_drag`].
    /// `fall`: how far the card's top travels from the pill to the top of the screen; a pull up moves it one to one.
    fn phone_mini_gesture(&mut self, ctx: &Context, rect: Rect, pause: Rect, e: f32, fall: f32, tablet: bool) {
        let (down, pos, pressed, released) = ctx.input(|i| (i.pointer.any_down(), i.pointer.latest_pos(), i.pointer.any_pressed(), i.pointer.any_released()));
        let a = &mut self.phone.anim;
        if e >= 0.02 && a.p.to > 0.5 && a.drag.is_none() {
            return;
        }
        if pressed && a.drag.is_none() && e < 0.02 {
            if let Some(o) = ctx.input(|i| i.pointer.press_origin()).filter(|o| rect.contains(*o) && !super::scroll::covered(ctx, *o)) {
                a.drag = Some(Drag { o, mode: 0, dx: 0., k0: a.k.x, armed: false, base: 0., btn: pause.contains(o), close: tablet && a.c.to > 0.5 });
            }
        }
        let Some(mut d) = a.drag else { return };
        // A drag begun on the open player belongs to `player_drag`.
        if d.base == 1. {
            return;
        }
        let (dx, dy) = pos.map_or((d.dx, 0.), |p| (p.x - d.o.x, p.y - d.o.y));
        if down {
            let p = pos.unwrap_or(d.o);
            if d.mode == 0 {
                match super::scroll::axis(ctx) {
                    // A press on the pause button or the open tablet card only pulls up/down; sideways track-skip stays on the mini pill.
                    Some(Axis::Horizontal) if !d.btn && !d.close => {
                        d.mode = 1;
                        d.k0 = a.k.x;
                        a.hold_h = true;
                        a.hold_k = true;
                    }
                    // On a tablet the pill is dragged up into the card and the card back down into it (`close`: began on
                    // the card); only an upward drag on the card goes on to the full screen.
                    // The card's controls and queue keep their own vertical drags.
                    Some(Axis::Vertical) if d.close && d.btn => {}
                    Some(Axis::Vertical) if tablet && (!d.close || dy > 0.) => {
                        d.mode = 4;
                        a.hold_c = true;
                    }
                    Some(Axis::Vertical) => {
                        d.mode = 2;
                        a.hold_p = true;
                    }
                    _ => {}
                }
            }
            match d.mode {
                1 => {
                    a.track_drag(&mut d, p);
                    a.h.x = dx.signum() * (1. - (-dx.abs() / 70.).exp());
                    a.h.to = a.h.x;
                }
                2 => {
                    // The card follows the finger one to one; whether it opens is decided on release.
                    let up = -dy;
                    a.p.x = (up / fall).clamp(0., 1.);
                    a.p.to = a.p.x;
                    let arm = up >= PULL_OPEN;
                    if arm != d.armed {
                        d.armed = arm;
                        if arm {
                            haptic(Haptic::Tick);
                        }
                    }
                }
                4 => {
                    let travel = CARD.y - H_MINI;
                    a.c.x = (if d.close { 1. - dy / travel } else { -dy / travel }).clamp(0., 1.);
                    a.c.to = a.c.x;
                    // Pulled on past the card, the pill carries on into the full screen.
                    if !d.close {
                        a.hold_p = true;
                        a.p.x = ((-dy - travel) / fall).clamp(0., 1.);
                        a.p.to = a.p.x;
                    }
                }
                _ => {}
            }
            a.drag = Some(d);
            ctx.request_repaint();
            return;
        }
        // Released (or cancelled).
        a.drag = None;
        a.hold_p = false;
        a.hold_h = false;
        a.hold_k = false;
        a.hold_c = false;
        if !released {
            a.c.to = a.c.to.round();
            a.h.to = 0.;
            a.p.to = 0.;
            a.k.to = 0.;
            return;
        }
        match d.mode {
            1 => {
                a.h.to = 0.;
                let vx = super::scroll::velocity(ctx).x;
                let swiped = a.track_release(d, vx);
                let kick = if swiped.is_some() { d.dx.signum() * 3.4 } else { (vx * 0.004).clamp(-4., 4.) };
                a.h.kick(kick);
                if let Some(dir) = swiped {
                    if let Some(i) = self.pl.neighbour(dir) {
                        self.pl.swipe_to(ctx, i);
                    }
                }
            }
            2 => {
                // Past the threshold, or a quick flick up, opens; the spring keeps the finger's velocity either way.
                let up = -super::scroll::velocity(ctx).y;
                let v = up / fall;
                if d.armed && up > -FLICK || up > FLICK {
                    haptic(Haptic::Confirm);
                    a.open_with(v.max(0.));
                } else {
                    a.p.to = 0.;
                    a.p.kick(v);
                }
            }
            4 => {
                let v = super::scroll::velocity(ctx).y;
                // How far it came is read off the card: on touch the finger's position is already gone at the release.
                let travel = CARD.y - H_MINI;
                let (flicked, far) = if d.close { (v > FLICK, (1. - a.c.x) * travel > super::gesture::PULL_CLOSE) } else { (v < -FLICK, a.c.x * travel > PULL_OPEN) };
                let go = flicked || far && v.abs() <= FLICK;
                if go {
                    haptic(Haptic::Confirm);
                }
                a.c.to = (d.close != go) as u8 as f32;
                // Past the card: on to the full screen if pulled or flicked far enough, else the card.
                if a.p.x > 0. {
                    a.p.to = (a.p.x * fall >= PULL_OPEN) as u8 as f32;
                    a.c.to = 1.;
                }
            }
            // A tap wakes the pill into the card; on the card, the cover goes to "Playing from" (or expands if none).
            0 if rect.contains(d.o) && !d.btn && tablet && !d.close => a.c.to = 1.,
            0 if rect.contains(d.o) && !d.btn && d.close && d.o.y >= rect.min.y + 38. && d.o.y < rect.min.y + 38. + CARD_ART => {
                if self.pl.from_label().is_some_and(|l| l.2 != crate::player::FromTap::Nothing) {
                    a.c.to = 0.;
                    self.open_from(ctx);
                } else {
                    a.open();
                }
            }
            0 if rect.contains(d.o) && !d.btn && !d.close => {
                a.open();
            }
            _ => {}
        }
    }
}

impl App {
    /// The card puts itself away: on a press or a scroll anywhere else, or after [`CARD_REST`] seconds left alone.
    fn phone_card_rest(&mut self, ctx: &Context, rect: Rect, e: f32) {
        if self.phone.anim.c.to < 0.5 {
            return;
        }
        let (now, pressed, down, origin, hover, scroll) = ctx.input(|i| (i.time, i.pointer.any_pressed(), i.pointer.any_down(), i.pointer.press_origin(), i.pointer.hover_pos(), i.smooth_scroll_delta.y));
        // A menu, sheet or dialog on top is part of using it.
        let over = |p: Pos2| !rect.contains(p) && !super::scroll::covered(ctx, p);
        let outside = e < 0.02 && (pressed && origin.is_some_and(over) || scroll != 0. && hover.is_some_and(over));
        if down || e > 0.01 || self.ctx_menu.is_some() || self.phone.anim.used == 0. {
            self.phone.anim.used = now;
        }
        let left = CARD_REST - (now - self.phone.anim.used);
        if outside || left <= 0. {
            (self.phone.anim.c.to, self.phone.anim.used) = (0., 0.);
            self.phone.anim.card_queue = false;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
    }
}

/// The expanded player's drags: call every frame with `zone`, the screen area where a downward drag starts the close (the header,
/// or the cover view at scroll top). A sideways drag changes track from anywhere on screen but `sliders` (lists and bars, which keep
/// their own drags). `enabled` false ignores new presses; a drag in progress always runs to its release, so this must be called every
/// frame the player is drawn. `fall`: how far the card's top travels down to the mini pill, so the card follows the finger one to
/// one. Closing commits at [`PULL_CLOSE`] or a flick.
pub fn player_drag(ctx: &Context, anim: &mut PlayerAnim, zone: Rect, skip: Rect, sliders: &[Rect], enabled: bool, fall: f32) -> Option<f32> {
    let (down, pos, pressed, released) = ctx.input(|i| (i.pointer.any_down(), i.pointer.latest_pos(), i.pointer.any_pressed(), i.pointer.any_released()));
    if anim.p.to < 0.5 && anim.drag.is_none() {
        return None;
    }
    if pressed && anim.drag.is_none() && enabled {
        if let Some(o) = ctx.input(|i| i.pointer.press_origin()).filter(|o| !super::scroll::covered(ctx, *o)) {
            let scr = super::layout::screen(ctx);
            // Pulling down on a drag handle (a queue grip) moves what it holds, not the card.
            let close = zone.contains(o) && !skip.contains(o) && !super::scroll::on_handle(ctx);
            let btn = o.x <= scr.min.x + EDGE || o.x >= scr.max.x - EDGE || sliders.iter().any(|r| r.contains(o));
            if close || !btn {
                anim.drag = Some(Drag { o, mode: 0, dx: 0., k0: anim.k.x, armed: false, base: 1., btn, close });
            }
        }
    }
    let Some(mut d) = anim.drag.filter(|d| d.base == 1.) else { return None };
    if down {
        let p = pos.unwrap_or(d.o);
        let dy = p.y - d.o.y;
        if d.mode == 0 {
            match super::scroll::axis(ctx) {
                Some(Axis::Vertical) => {
                    d.mode = if dy > 0. && d.close { 2 } else { 3 };
                    anim.hold_p = d.mode == 2;
                }
                Some(Axis::Horizontal) => {
                    d.mode = if d.btn { 3 } else { 1 };
                    if d.mode == 1 {
                        d.k0 = anim.k.x;
                        anim.hold_k = true;
                    }
                }
                None => {}
            }
        }
        if d.mode == 1 {
            anim.track_drag(&mut d, p);
        }
        if d.mode == 2 {
            // The card follows the finger one to one; whether it closes is decided on release.
            anim.p.x = 1. - dy.max(0.) / fall;
            anim.p.to = anim.p.x;
            let arm = dy >= PULL_CLOSE;
            if arm && !d.armed {
                haptic(Haptic::Tick);
            }
            d.armed = arm;
        }
        anim.drag = Some(d);
        ctx.request_repaint();
        return None;
    }
    anim.drag = None;
    anim.hold_p = false;
    anim.hold_k = false;
    if released && d.mode == 2 {
        let down = super::scroll::velocity(ctx).y;
        if down > FLICK || (down > -FLICK && (1. - anim.p.x) * fall >= PULL_CLOSE) {
            haptic(Haptic::Confirm);
            anim.close_with(-(down / fall).max(0.));
        } else {
            anim.p.to = 1.;
            anim.p.kick(-down / fall);
        }
        None
    } else {
        let swiped = if released && d.mode == 1 {
            anim.track_release(d, super::scroll::velocity(ctx).x)
        } else {
            anim.k.to = 0.;
            None
        };
        anim.p.to = 1.;
        swiped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacked_swipes_keep_text_position_continuous() {
        let mut a = PlayerAnim::default();
        a.can = [true, true];
        a.width = 400.;

        // First swipe left: drag 100px left -> k.x = -0.25 (current at -0.25, next at +0.75).
        let mut d1 = Drag { o: pos2(200., 0.), mode: 1, dx: 0., k0: a.k.x, armed: false, base: 0., btn: false, close: false };
        a.track_drag(&mut d1, pos2(100., 0.));
        assert!((a.k.x - -0.25).abs() < 1e-4);
        assert_eq!(a.track_release(d1, -600.), Some(-1.));
        // New current song starts at +0.75 (exact same pixel as "next" was before release).
        assert!((a.k.x - 0.75).abs() < 1e-4);

        // Glide partway toward 0, then catch and stack a second swipe left.
        for _ in 0..4 {
            a.k.step(0.016);
        }
        let caught = a.k.x;
        assert!(caught > 0.2 && caught < 0.75, "caught={caught}");
        let mut d2 = Drag { o: pos2(200., 0.), mode: 1, dx: 0., k0: caught, armed: false, base: 0., btn: false, close: false };
        a.track_drag(&mut d2, pos2(120., 0.));
        let before = a.k.x;
        assert!((before - (caught - 0.2)).abs() < 1e-4);
        assert_eq!(a.track_release(d2, -600.), Some(-1.));
        // Shifting by -dir (+1) keeps the outgoing track at `before` without snapping.
        assert!((a.k.x - (before + 1.)).abs() < 1e-4);

        // Spring settles cleanly to 0 without overshooting negative.
        for _ in 0..120 {
            a.k.step(0.016);
            assert!(a.k.x >= -1e-4, "overshot: {}", a.k.x);
        }
        assert_eq!(a.k.x, 0.);
    }

    #[test]
    fn the_card_grows_from_the_pill_and_stays_on_screen() {
        for full in [Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.)), Rect::from_min_size(Pos2::ZERO, vec2(800., 1280.))] {
            let mut a = PlayerAnim::default();
            let pill = a.mini_rect(full);
            a.c.x = 1.;
            let card = a.mini_rect(full);
            assert!(full.contains_rect(card) && card.size() == CARD);
            assert_eq!(card.max.y, pill.max.y);
            // The gap in a folded dock is as wide as the card, so closing into it only changes the height.
            if !super::super::layout::rail(full) {
                assert_eq!(mini_rect_at(full, 0., 1.).width(), CARD.x);
            }
        }
    }
}
