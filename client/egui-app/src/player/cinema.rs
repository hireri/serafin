//! The phone's fullscreen video: nothing but the picture until it is touched, with lyrics or the queue beside it (below it
//! while the phone is upright). A song without a video ends it, so the ordinary player is the only one there is for those. Also what the picture-in-picture window shows. See [`App::phone_ui`].

use super::immersive::touch_scroll;
use super::*;
use crate::phone::{gesture, motion, scroll};

/// Seconds the controls stay after the last touch.
const REST: f64 = 3.5;
/// Clear of the screen's round corners and the camera.
const SIDE: f32 = 44.;
/// Height of the panel's heading.
const HEAD: f32 = 56.;
/// The scrubber's height off the bottom edge.
const BAR: f32 = 32.;
/// Seconds a double tap on either side jumps, and each tap that follows it.
const JUMP: f32 = 10.;
/// How long a tap waits for a second one, and a jump for another.
const AGAIN: [f64; 2] = [0.3, 0.7];

/// Taps on one side (-1 or 1) of the picture: `n` counts those past the first.
#[derive(Clone, Copy)]
struct Tap {
    at: f64,
    side: f32,
    n: u32,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Beside {
    #[default]
    Nothing,
    Lyrics,
    Queue,
}

#[derive(Default)]
pub(crate) struct Cinema {
    pub on: bool,
    pub beside: Beside,
    /// What the panel held last, kept while it slides away.
    held: Beside,
    /// `ctx` time the controls were last wanted; none hides them.
    touched: Option<f64>,
    tap: Option<Tap>,
    /// A drag that seeks: where the song was when it began, and how far the finger had gone by then.
    slide: Option<(f32, f32)>,
    /// How far (0..1) a finger has pushed the panel away.
    push: Option<f32>,
}

/// `aspect` as large as fits in `r`.
fn fit(r: Rect, aspect: f32) -> Rect {
    let w = r.width().min(r.height() * aspect);
    Rect::from_center_size(r.center(), vec2(w, w / aspect))
}

/// The shape a YouTube picture's address already tells (`=w544-h544`), so a song without a video is known before it loads.
fn told_shape(url: &str) -> Option<f32> {
    let (w, rest) = url.rsplit_once("=w")?.1.split_once("-h")?;
    let h = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    Some(w.parse::<f32>().ok()? / h.parse::<f32>().ok().filter(|h| *h > 0.)?)
}

fn panel_id() -> egui::Id {
    egui::Id::unique("cinema-panel")
}

fn white(a: f32) -> Color32 {
    Color32::WHITE.gamma_multiply(a)
}

impl App {
    /// Fullscreen turns the phone on its side and hides the system's bars; leaving gives both back.
    pub(crate) fn set_cinema(&mut self, ctx: &egui::Context, on: bool) {
        let c = &mut self.phone.cinema;
        (c.on, c.beside, c.held) = (on, Beside::Nothing, Beside::Nothing);
        c.touched = on.then(|| ctx.input(|i| i.time));
        (c.tap, c.push) = (None, None);
        if c.slide.take().is_some() {
            self.pl.scrub = false;
        }
        ctx.data_mut(|d| d.remove::<motion::Spring>(panel_id()));
        #[cfg(target_os = "android")]
        crate::android::set_fullscreen(on);
        ctx.request_repaint();
    }

    /// The shape of the playing video, once a frame of it has been shown.
    #[cfg(target_os = "android")]
    pub(crate) fn video_aspect(&self) -> Option<f32> {
        #[cfg(feature = "video")]
        return self.video.as_ref().and_then(|v| v.aspect);
        #[cfg(not(feature = "video"))]
        None
    }

    /// Whether the song has a video to fill the screen with; none until its picture has loaded, whose shape tells.
    fn has_video(&self, ctx: &egui::Context) -> Option<bool> {
        let Some(url) = self.pl.song().and_then(|s| s.thumbnail.as_deref()) else { return Some(false) };
        if !self.video_on || !self.sources.can("yt", "video") {
            return Some(false);
        }
        told_shape(url).or_else(|| cover_aspect(ctx, url, vec2(800., 800.))).map(|a| a > 1.2)
    }

    /// The playing video as large as fits in `r`, on black; a song without one shows its cover.
    pub(crate) fn cinema_picture(&mut self, ui: &egui::Ui, r: Rect) {
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(r, 0., Color32::BLACK);
        let Some((vid, url)) = self.pl.song().map(|s| (s.vid().to_string(), s.thumbnail.clone())) else { return };
        let shape = url.as_deref().and_then(|u| cover_aspect(&ctx, u, vec2(800., 800.)));
        if let (Some(u), Some(a)) = (&url, shape) {
            paint_cover(ui, u, fit(r, a), rad(0.), Color32::WHITE);
        }
        #[cfg(feature = "video")]
        {
            let want = Some(vid).filter(|v| !v.is_empty() && self.video_on && shape.is_some_and(|a| a > 1.2) && self.sources.can("yt", "video"));
            if let Some((tex, a)) = self.video_frame(ui.painter(), want.as_deref(), self.video_h, false) {
                ui.painter().rect_filled(r, 0., Color32::BLACK);
                egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(r.size()).paint_at(ui, fit(r, a));
            }
            if want.is_some() && self.video.as_ref().is_some_and(|v| v.waiting(self.pl.heard(), self.pl.dur())) {
                crate::page::spinner(ui.painter(), r.center(), 16., ctx.input(|i| i.time) as f32, Color32::WHITE);
            }
        }
        #[cfg(not(feature = "video"))]
        let _ = vid;
    }

    pub(crate) fn cinema(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let back = !crate::phone::scroll::modal(&ctx) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack));
        if back || self.has_video(&ctx) == Some(false) {
            return self.set_cinema(&ctx, false);
        }
        #[cfg(target_os = "android")]
        crate::android::set_awake(self.pl.playing);
        let app_theme = self.t;
        self.t = self.theme_for(true);
        self.cinema_inner(ui, full);
        self.t = app_theme;
    }

    fn cinema_inner(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let tall = full.height() > full.width();
        // Sideways drags anywhere on this screen are its own.
        scroll::keep(&ctx, full);

        // The panel pushes the picture aside rather than covering it, and follows a finger pushing it away.
        let size = if tall { full.height() * 0.6 } else { (full.width() * 0.4).clamp(280., 460.) };
        let c = &mut self.phone.cinema;
        if c.beside != Beside::Nothing {
            c.held = c.beside;
            let (down, at, from) = ctx.input(|i| (i.pointer.any_down(), i.pointer.latest_pos(), i.pointer.press_origin()));
            let axis = if tall { scroll::Axis::Vertical } else { scroll::Axis::Horizontal };
            // Upright, only the heading takes the push: below it that drag scrolls the list.
            let grip = if tall { Rect::from_min_max(pos2(full.min.x, full.max.y - size), pos2(full.max.x, full.max.y - size + HEAD)) } else { full.with_min_x(full.max.x - size) };
            let along = |v: egui::Vec2| if tall { v.y } else { v.x };
            match (down, at, from) {
                (true, Some(at), Some(o)) if grip.contains(o) && scroll::axis(&ctx) == Some(axis) => {
                    c.push = Some(((along(at - o) - 8.) / size).clamp(0., 1.));
                }
                _ => {
                    if let Some(k) = c.push.take() {
                        let v = along(scroll::velocity(&ctx));
                        if v > 400. || k > 0.35 && v > -125. {
                            gesture::haptic(gesture::Haptic::Confirm);
                            c.beside = Beside::Nothing;
                        }
                    }
                }
            }
        }
        let k = motion::drag_by(&ctx, panel_id(), c.push.map(|p| -p), (c.beside != Beside::Nothing) as u8 as f32, motion::P).clamp(0., 1.);
        let (stage, panel) = if tall {
            let y = full.max.y - size * k;
            (full.with_max_y(y), Rect::from_min_size(pos2(full.min.x, y), vec2(full.width(), size)))
        } else {
            let x = full.max.x - size * k;
            (full.with_max_x(x), Rect::from_min_size(pos2(x, full.min.y), vec2(size, full.height())))
        };
        self.cinema_picture(ui, stage);
        // Before the controls: they come and go, which would rename what is under a finger here.
        if k > 0. {
            self.cinema_panel(ui, panel, tall);
        }

        let hit = ui.interact(stage, ui.scope_id().with("cinema"), Sense::click_and_drag());
        match scroll::axis(&ctx) {
            Some(scroll::Axis::Vertical) if hit.dragged() && self.phone.cinema.slide.is_none() && hit.total_drag_delta().is_some_and(|d| d.y > 90.) => {
                return self.set_cinema(&ctx, false);
            }
            Some(scroll::Axis::Horizontal) => {
                // Fine enough to find a line of a song, far enough to cross an hour.
                let span = (self.pl.dur() * 0.5).clamp(60., 600.);
                self.cinema_slide(&hit, stage.width(), span);
            }
            _ => {}
        }
        let c = &mut self.phone.cinema;
        if (!self.pl.playing || self.pl.scrub) && c.touched.is_some() {
            c.touched = Some(now);
        }
        if hit.clicked() {
            let x = hit.interact_pointer_pos().map_or(0.5, |p| (p.x - stage.min.x) / stage.width());
            let side = if x < 1. / 3. { -1. } else if x > 2. / 3. { 1. } else { 0. };
            let n = c.tap.filter(|t| t.side == side && side != 0. && now - t.at < AGAIN[(t.n > 0) as usize]).map_or(0, |t| t.n + 1);
            c.tap = Some(Tap { at: now, side, n });
            if n > 0 {
                gesture::haptic(gesture::Haptic::Tick);
                let end = self.pl.dur();
                self.pl.seek((self.pl.pos + side * JUMP).clamp(0., if end > 0. { end } else { f32::MAX }));
            }
        }
        // A lone tap brings the controls or sends them away, once it is sure to be alone.
        let wake = |c: &Cinema| c.touched.is_some_and(|t| now - t < REST);
        if let Some(t) = c.tap {
            let wait = if t.side == 0. { 0. } else { AGAIN[(t.n > 0) as usize] } - (now - t.at);
            if wait > 0. {
                ctx.request_repaint_after(Duration::from_secs_f64(wait));
            } else {
                c.tap = None;
                if t.n == 0 {
                    c.touched = (!wake(c)).then_some(now);
                }
            }
        }
        let awake = wake(c);
        if let Some(t) = c.touched.filter(|_| awake) {
            ctx.request_repaint_after(Duration::from_secs_f64(REST - (now - t)));
        }
        let (slide, tap) = (c.slide, c.tap.filter(|t| t.n > 0));

        // While a finger seeks only the scrubber stays, so the picture and the time can be seen.
        let a = ctx.calm_bool_ease(ui.scope_id().with("cinema-ctl"), awake && slide.is_none(), 0.2, ease_in_out);
        let bar_a = ctx.calm_bool_ease(ui.scope_id().with("cinema-bar"), awake || slide.is_some(), 0.2, ease_in_out);
        if bar_a > 0. {
            ui.painter().rect_filled(stage, 0., Color32::from_black_alpha((120. * bar_a) as u8));
            self.cinema_bar(ui, stage, bar_a, k, tall, awake || slide.is_some());
        }
        if a > 0. {
            self.cinema_controls(ui, stage, a, k, tall, awake);
        }
        let p = ui.painter().with_clip_rect(stage);
        if let Some((from, _)) = slide {
            let by = self.pl.pos - from;
            p.text(stage.center() - vec2(0., 14.), Align2::CENTER_CENTER, clock(self.pl.pos), font_w(40., Weight::Bold), white(1.));
            p.text(stage.center() + vec2(0., 22.), Align2::CENTER_CENTER, format!("{}{}", if by < 0. { "−" } else { "+" }, clock(by.abs())), font_w(16., Weight::Semi), white(0.8));
        }
        if let Some(t) = tap {
            let f = (1. - ((now - t.at) / AGAIN[1]) as f32).clamp(0., 1.);
            let f = (f * 2.).min(1.);
            let edge = if t.side < 0. { stage.min.x } else { stage.max.x };
            let reach = stage.width() * 0.3;
            // Each tap sends the light in from the edge, dying away as it goes.
            let k = ((now - t.at) / AGAIN[1]).clamp(0., 1.) as f32;
            let far = if reduced_motion() { 1. } else { lerp(0.35..=1.25, ease_out_soft(k)) };
            let lit = (k / 0.12).min(1.) * (1. - ease_in_out(k));
            arc_glow(&p, pos2(edge, stage.center().y), t.side, reach * far, stage.height(), 0.6 * lit);
            let at = pos2(edge - t.side * reach * 0.5, stage.center().y);
            icon(ui, if t.side < 0. { icon!("rw") } else { icon!("ff") }, at - vec2(0., 14.), 28., white(f));
            p.text(at + vec2(0., 14.), Align2::CENTER_CENTER, format!("{} seconds", t.n * JUMP as u32), font_w(14., Weight::Semi), white(f));
            ctx.request_repaint();
        }
    }

    /// Moves the song by how far `hit` has been dragged, from where it was rather than to the finger: `span` seconds cross `w`.
    fn cinema_slide(&mut self, hit: &egui::Response, w: f32, span: f32) {
        let (c, pl) = (&mut self.phone.cinema, &mut self.pl);
        if let Some(d) = hit.total_drag_delta().filter(|_| hit.dragged()) {
            let (from, x0) = *c.slide.get_or_insert((pl.pos, d.x));
            pl.pos = (from + (d.x - x0) / w.max(1.) * span).clamp(0., pl.dur().max(0.));
            pl.scrub = true;
        } else if hit.drag_stopped() && c.slide.take().is_some() {
            pl.scrub = false;
            pl.seek(pl.pos);
            c.touched = c.touched.map(|_| hit.ctx.input(|i| i.time));
        }
    }

    /// Lyrics or the queue under a heading that closes them.
    fn cinema_panel(&mut self, ui: &mut egui::Ui, panel: Rect, tall: bool) {
        let th = self.t;
        let mut side = App::region(ui, panel);
        let ui = &mut side;
        ui.interact(panel, ui.scope_id().with("cinema-side"), Sense::click_and_drag());
        ui.painter().rect_filled(panel, 0., th.s1);
        let lyrics = self.phone.cinema.held == Beside::Lyrics;
        let (x0, x1, y) = (panel.min.x + 20., panel.max.x - if tall { 20. } else { 28f32.max(cut(ui.ctx())[1] + 8.) }, panel.min.y + HEAD / 2.);
        let p = ui.painter().clone();
        if glyph_button(ui, "cin-close", pos2(x1 - 10., y), 44., icon!("x"), 18., th.tx).clicked() {
            self.phone.cinema.beside = Beside::Nothing;
        }
        let more = lyrics && self.pl.has_alt_lyrics();
        let room = x1 - x0 - if more { 140. } else { 44. };
        match &self.pl.lyr {
            Lyr::Done(Some(l)) if lyrics => drop(crate::gfx::credit_line(ui, "cin-lyr-by", pos2(x0, y), room, l, font_w(15., Weight::Semi), th.tx)),
            _ => drop(trunc(&p, pos2(x0, y), room, if lyrics { "Lyrics" } else { "Queue" }, font_w(15., Weight::Semi), th.tx)),
        }
        if more {
            // Each a full finger wide.
            for (key, x, ic, fwd) in [("cin-lyr-prev", x1 - 104., icon!("back"), false), ("cin-lyr-next", x1 - 60., icon!("fwd"), true)] {
                if glyph_button(ui, key, pos2(x, y), 44., ic, 16., th.tx).clicked() {
                    self.pl.cycle_lyrics(fwd);
                }
            }
        }
        // The far edge has the screen's corners and, on its side, perhaps the camera.
        let body = Rect::from_min_max(pos2(x0, panel.min.y + HEAD), pos2(x1, panel.max.y - if tall { 24. } else { 12. }));
        touch_scroll(ui, body, "cinema-side-drag");
        if lyrics {
            self.im.swap_lyrics(&mut self.pl);
            self.lyrics_view(ui, body, panel, th, 1., if tall { 1. } else { 0.8 }, true, None);
            self.im.swap_lyrics(&mut self.pl);
        } else if let Some(m) = self.immersive_queue(ui, body, 1., true) {
            self.toggle_menu(None, m);
        }
    }

    /// The scrubber along the bottom, with the time over its start. `k`: how far the panel is in, which takes the screen's edge.
    fn cinema_bar(&mut self, ui: &mut egui::Ui, r: Rect, a: f32, k: f32, tall: bool, live: bool) {
        let mut region = App::region(ui, r);
        let ui = &mut region;
        ui.set_opacity(a);
        if !live {
            ui.disable();
        }
        let (x0, x1) = edges(r, k, tall, cut(ui.ctx()));
        let y = r.max.y - BAR;
        let w = x1 - x0;
        let dur = self.pl.dur();
        // A tap goes to the finger; a drag moves by its own length, wherever on the bar it began.
        let hit = ui.interact(Rect::from_x_y_ranges(x0 - 8. ..=x1 + 8., y - 18. ..=y + 18.), egui::Id::unique("cinema-scrub"), Sense::click_and_drag());
        self.cinema_slide(&hit, w, dur);
        if let Some(at) = hit.interact_pointer_pos().filter(|_| hit.clicked()) {
            self.pl.seek(((at.x - x0) / w).clamp(0., 1.) * dur);
            self.phone.cinema.touched = Some(ui.input(|i| i.time));
        }
        let (p, pl) = (ui.painter().clone(), &self.pl);
        let grown = ui.ctx().calm_bool_ease(egui::Id::unique("cinema-scrub-h"), self.phone.cinema.slide.is_some(), 0.12, ease_out);
        let line = Rect::from_center_size(pos2((x0 + x1) / 2., y), vec2(w, 4. + 2. * grown));
        p.rect_filled(line, line.height() / 2., white(0.3));
        for (from, to) in pl.engine.cached(dur) {
            paint_capsule_slice(&p, line, x0 + w * from, x0 + w * to, &|_| white(0.3));
        }
        let x = x0 + w * pl.frac();
        paint_capsule_slice(&p, line, x0, x, &|_| white(1.));
        p.circle_filled(pos2(x, y), 6. + 3. * grown, white(1.));
        let now = p.text(pos2(x0, y - 26.), Align2::LEFT_CENTER, clock(pl.pos), font_w(13., Weight::Semi), white(1.));
        p.text(pos2(now.max.x, y - 26.), Align2::LEFT_CENTER, format!("  /  {}", clock(dur)), font(13.), white(0.7));
    }

    /// Laid out as YouTube does: leave and the title top left, what can be shown top right, transport in the middle, and the way
    /// out of fullscreen at the end of the scrubber. `live` while they take taps: one that lands as they fade is meant for the picture.
    fn cinema_controls(&mut self, ui: &mut egui::Ui, r: Rect, a: f32, k: f32, tall: bool, live: bool) {
        let ctx = ui.ctx().clone();
        let mut region = App::region(ui, r);
        let ui = &mut region;
        ui.set_opacity(a);
        if !live {
            ui.disable();
        }
        let p = ui.painter().clone();
        let (x0, x1) = edges(r, k, tall, cut(&ctx));
        let top = r.min.y + if tall { 60. } else { 34. };
        let mut used = false;

        let down = glyph_button(ui, "cin-down", pos2(x0 + 8., top), 48., icon!("cdown"), 22., white(1.)).clicked();
        if glyph_button(ui, "cin-leave", pos2(x1 - 10., r.max.y - BAR - 28.), 48., icon!("shrink"), 22., white(1.)).clicked() || down {
            return self.set_cinema(&ctx, false);
        }
        let beside = self.phone.cinema.beside;
        let mut x = x1 - 10.;
        for (key, ic, what) in [("cin-que", icon!("que"), Beside::Queue), ("cin-lyr", icon!("lyr"), Beside::Lyrics)] {
            if beside == what {
                p.circle_filled(pos2(x, top), 20., white(0.2));
            }
            if glyph_button(ui, key, pos2(x, top), 48., ic, 22., white(1.)).clicked() {
                self.phone.cinema.beside = if beside == what { Beside::Nothing } else { what };
                self.im.show_from_start();
                used = true;
            }
            x -= 48.;
        }
        let q = Rect::from_center_size(pos2(x - 6., top), vec2(60., 48.));
        p.text(q.center(), Align2::CENTER_CENTER, format!("{}p", self.video_h), font_w(14., Weight::Semi), white(1.));
        if press(ui, "cin-q", q).clicked() {
            let hs = crate::app::VIDEO_HEIGHTS;
            self.video_h = hs[(hs.iter().position(|h| *h == self.video_h).unwrap_or(0) + 1) % hs.len()];
            used = true;
        }
        let (title, artist) = self.pl.song().map_or_else(Default::default, |s| (s.title.clone(), s.artist_line().to_string()));
        let tx = x0 + 40.;
        let tw = (q.min.x - 12. - tx).max(0.);
        trunc(&p, pos2(tx, top - 9.), tw, &title, font_w(16., Weight::Bold), white(1.));
        trunc(&p, pos2(tx, top + 11.), tw, &artist, font(13.), white(0.75));

        let pl = &mut self.pl;
        let gap = (r.width() * 0.15).clamp(70., 120.);
        for (i, ic) in [icon!("rw"), "", icon!("ff")].into_iter().enumerate() {
            let at = pos2(r.center().x + (i as f32 - 1.) * gap, r.center().y);
            if (i == 0 && pl.neighbour(1.).is_none()) || (i == 2 && pl.neighbour(-1.).is_none()) {
                icon(ui, ic, at, 28., white(0.3));
                continue;
            }
            let hit = if i == 1 { play_button(ui, ("cin-tr", i), at, 72., 46., white(1.), pl.playing) } else { glyph_button(ui, ("cin-tr", i), at, 60., ic, 28., white(1.)) };
            if hit.clicked() {
                used = true;
                match i {
                    0 => pl.prev(&ctx),
                    1 => pl.toggle(&ctx),
                    _ => pl.next(&ctx),
                }
            }
        }
        if used {
            self.phone.cinema.touched = Some(ctx.input(|i| i.time));
        }
    }
}

/// Light in the shape of a wide arc bulging `reach` in from `edge` (the middle of the screen's `side`), cut from a circle of
/// radius `round`: every contour follows that curve, and it dies away at the rim instead of stopping there.
fn arc_glow(p: &egui::Painter, edge: egui::Pos2, side: f32, reach: f32, round: f32, a: f32) {
    const RINGS: u32 = 24;
    const TURN: u32 = 48;
    let c = edge + vec2(side * (round - reach), 0.);
    let mut m = egui::Mesh::default();
    for ring in 0..=RINGS {
        let k = ring as f32 / RINGS as f32;
        let r = round - reach * (1. - k);
        // Never level, or that part would read as a fill.
        let lit = (1. - k).powi(2);
        for i in 0..=TURN {
            let t = (i as f32 / TURN as f32 - 0.5) * std::f32::consts::PI;
            m.colored_vertex(c + vec2(-side * t.cos(), t.sin()) * r, white(a * lit));
            if ring > 0 && i > 0 {
                let (o, w) = (ring * (TURN + 1) + i, TURN + 1);
                m.add_triangle(o - 1, o, o - w);
                m.add_triangle(o - 1, o - w, o - w - 1);
            }
        }
    }
    p.add(m);
}

/// Where the controls over `r` begin and end.
fn edges(r: Rect, k: f32, tall: bool, [cl, cr]: [f32; 2]) -> (f32, f32) {
    if tall {
        return (r.min.x + 20., r.max.x - 20.);
    }
    (r.min.x + SIDE.max(cl + 8.), r.max.x - lerp(SIDE.max(cr + 8.)..=16., k))
}

/// How far the camera reaches into the left and right edges, as the system reports it.
fn cut(ctx: &egui::Context) -> [f32; 2] {
    let c = crate::phone::layout::cutout(ctx);
    [c[0], c[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_tells_a_cover_from_a_video() {
        assert_eq!(told_shape("https://yt3.googleusercontent.com/a-b=w544-h544-l90-rj"), Some(1.));
        assert!(told_shape("https://lh3.googleusercontent.com/x=w1280-h720").unwrap() > 1.2);
        assert_eq!(told_shape("https://i.ytimg.com/vi/dQw4w9WgXcQ/hq720.jpg"), None);
    }

    #[test]
    fn the_picture_keeps_its_shape_whichever_side_runs_out() {
        let wide = fit(Rect::from_min_size(pos2(0., 0.), vec2(900., 400.)), 16. / 9.);
        assert!((wide.height() - 400.).abs() < 0.1 && (wide.width() - 711.1).abs() < 0.1 && (wide.center().x - 450.).abs() < 0.1);
        let upright = fit(Rect::from_min_size(pos2(0., 0.), vec2(400., 900.)), 16. / 9.);
        assert!((upright.width() - 400.).abs() < 0.1 && (upright.height() - 225.).abs() < 0.1);
    }
}
