//! Ctrl+Shift+D: how long frames take, on the processor and on the graphics card, with liquid glass on and off side by side.
//! While it is up every frame also goes to `performance.csv` in the data folder.

use eframe::egui::{self, pos2, vec2, Align2, Color32, Key, Modifiers, Rect, Shape, Stroke};
use egui_glow::glow::{self, HasContext as _};
use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::app::{App, PlayerView};
use crate::gfx::{font, font_w, Weight};

/// Frames kept for each side.
const KEEP: usize = 300;
/// Frames left out after switching glass, while its shaders and textures are made.
const SETTLE: u32 = 20;
/// The log starts over past this many bytes; an hour of drawing at 180 Hz is about half of it.
const LOG_MAX: u64 = 200 << 20;

#[derive(Default)]
struct Series(VecDeque<f32>);

impl Series {
    fn add(&mut self, v: f32) {
        if self.0.len() == KEEP {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    /// The value that share `q` of the frames stay under.
    fn at(&self, q: f32) -> Option<f32> {
        let mut v: Vec<f32> = self.0.iter().copied().collect();
        v.sort_by(f32::total_cmp);
        v.get(((v.len() as f32 * q) as usize).min(v.len().saturating_sub(1))).copied()
    }

    /// Share of the values over `limit`.
    fn over(&self, limit: f32) -> Option<f32> {
        (!self.0.is_empty()).then(|| self.0.iter().filter(|v| **v > limit).count() as f32 / self.0.len() as f32)
    }
}

/// Milliseconds, for one state of the glass.
#[derive(Default)]
struct Side {
    cpu: Series,
    gpu: Series,
    /// From one frame to the next, only while something moves: an idle window does not draw.
    gap: Series,
}

#[derive(Default)]
struct Prof {
    on: bool,
    /// Glass off, glass on.
    sides: [Side; 2],
    cpu: Series,
    gpu: Series,
    last: Option<Instant>,
    /// Whether the previous frame had glass, and how many frames it has been that way.
    glass: bool,
    same: u32,
    /// The GL context the queries belong to; a window closed to the tray takes its context along.
    context: usize,
    free: Vec<glow::Query>,
    open: Option<[glow::Query; 2]>,
    /// Queries, side and frame number.
    sent: VecDeque<([glow::Query; 2], Option<usize>, u64)>,
    log: Option<Log>,
    frame: u64,
    /// What the frame just drawn had on screen, as the log's last columns.
    scene: String,
}

struct Log {
    to: std::io::BufWriter<std::fs::File>,
    start: Instant,
    flushed: Instant,
}

fn log_path() -> std::path::PathBuf {
    crate::backend::data_dir().join("performance.csv")
}

impl Log {
    fn open(about: &str) -> Option<Log> {
        let path = log_path();
        let over = std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX);
        let file = std::fs::OpenOptions::new().create(true).write(true).append(!over).truncate(over).open(path).ok()?;
        let now = Instant::now();
        let mut log = Log { to: std::io::BufWriter::new(file), start: now, flushed: now };
        log.line(format_args!("# {about}"));
        log.line(format_args!("frame,number,at_ms,glass,cpu_ms,gap_ms,animating,width,height,scroll,pressed,copies,blurs,page,player,over,redrawn_by"));
        log.line(format_args!("gpu,number,gpu_ms"));
        Some(log)
    }

    fn line(&mut self, l: std::fmt::Arguments) {
        let _ = writeln!(self.to, "{l}");
        if self.flushed.elapsed().as_millis() > 500 {
            self.flushed = Instant::now();
            let _ = self.to.flush();
        }
    }
}

static PROF: Mutex<Option<Prof>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Prof) -> R) -> R {
    f(PROF.lock().unwrap().get_or_insert_default())
}

impl Prof {
    /// Which side the previous frame counts for.
    fn side(&self) -> Option<usize> {
        (self.same > SETTLE).then_some(self.glass as usize)
    }

    unsafe fn start_gpu(&mut self, gl: &Arc<glow::Context>) {
        let id = Arc::as_ptr(gl) as usize;
        if self.context != id {
            self.context = id;
            self.free.clear();
            self.open = None;
            self.sent.clear();
        }
        // glow reads timestamps with a call it only finds next to those of 4.5.
        let v = gl.version();
        if v.is_embedded || (v.major, v.minor) < (4, 5) {
            return;
        }
        while let Some(&(q, side, frame)) = self.sent.front() {
            if gl.get_query_parameter_u32(q[1], glow::QUERY_RESULT_AVAILABLE) == 0 {
                break;
            }
            let [a, b] = q.map(|q| gl.get_query_parameter_u64(q, glow::QUERY_RESULT));
            let ms = b.saturating_sub(a) as f32 / 1e6;
            self.gpu.add(ms);
            if let Some(log) = &mut self.log {
                log.line(format_args!("gpu,{frame},{ms:.3}"));
            }
            if let Some(s) = side {
                self.sides[s].gpu.add(ms);
            }
            self.free.extend(q);
            self.sent.pop_front();
        }
        if self.open.is_some() || self.sent.len() >= 8 {
            return;
        }
        while self.free.len() < 2 {
            let Ok(q) = gl.create_query() else { return };
            self.free.push(q);
        }
        let q = [self.free.pop().unwrap(), self.free.pop().unwrap()];
        gl.query_counter(q[0], glow::TIMESTAMP);
        self.open = Some(q);
    }

    unsafe fn end_gpu(&mut self, gl: &glow::Context) {
        if let Some(q) = self.open.take() {
            gl.query_counter(q[1], glow::TIMESTAMP);
            let side = self.side();
            self.sent.push_back((q, side, self.frame));
        }
    }
}

fn callback(rect: Rect, f: impl Fn(&mut Prof, &Arc<glow::Context>) + Send + Sync + 'static) -> egui::PaintCallback {
    egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(move |_, p| with(|s| f(s, p.gl())))) }
}

/// Before the app draws.
pub fn begin(ui: &egui::Ui, f: &eframe::Frame) {
    let ctx = ui.ctx();
    if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::D)) {
        with(|p| {
            *p = Prof { on: !p.on, context: p.context, free: std::mem::take(&mut p.free), ..Default::default() };
            if p.on {
                let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let card = f.gl().map(|gl| unsafe { gl.get_parameter_string(glow::RENDERER) }).unwrap_or_default();
                p.log = Log::open(&format!("serafin {} at {at}, {:.1} Hz, scale {}, {card}", env!("CARGO_PKG_VERSION"), refresh(f), ctx.pixels_per_point()));
            }
        });
        ctx.request_repaint();
    }
    let on = with(|p| {
        if !p.on || ctx.current_pass_index() > 0 {
            return p.on;
        }
        let now = Instant::now();
        let gap = p.last.replace(now).map(|t| (now - t).as_secs_f32() * 1000.);
        let side = p.side();
        if let Some(ms) = f.info().cpu_usage.map(|s| s * 1000.) {
            p.cpu.add(ms);
            if let Some(s) = side {
                p.sides[s].cpu.add(ms);
            }
        }
        if let (Some(ms), Some(s), true) = (gap, side, ctx.requested_repaint_last_pass()) {
            p.sides[s].gap.add(ms);
        }
        let moving = ctx.requested_repaint_last_pass();
        if let (Some(log), Some(gap)) = (&mut p.log, gap) {
            let at = log.start.elapsed().as_millis();
            let cpu = f.info().cpu_usage.unwrap_or(0.) * 1000.;
            log.line(format_args!("frame,{},{at},{},{cpu:.3},{gap:.3},{},{}", p.frame, p.glass as u8, moving as u8, p.scene));
        }
        p.frame += 1;
        let glass = crate::glass::liquid_on();
        p.same = if p.glass == glass { p.same + 1 } else { 0 };
        p.glass = glass;
        true
    });
    if on {
        ui.painter().add(callback(ctx.viewport_rect(), |p, gl| unsafe { p.start_gpu(gl) }));
    }
}

fn refresh(f: &eframe::Frame) -> f32 {
    f.winit_window().and_then(|w| w.current_monitor()).and_then(|m| m.refresh_rate_millihertz()).map_or(60., |m| m as f32 / 1000.)
}

/// Kinds of page and window only, never what is on them.
fn scene(app: &App, ctx: &egui::Context) -> String {
    let size = ctx.viewport_rect().size() * ctx.pixels_per_point();
    let (scroll, press) = ctx.input(|i| (i.smooth_scroll_delta != egui::Vec2::ZERO, i.pointer.any_down()));
    let blurs = if crate::glass::liquid_on() { (crate::glass::last_captures(), crate::glass::last_blur_passes()) } else { (0, 0) };
    let player = match app.view {
        _ if !app.player_open => "closed",
        PlayerView::Art => "art",
        PlayerView::Lyrics => "lyrics",
        PlayerView::Queue => "queue",
        PlayerView::Viz => "visualizer",
    };
    let over = [(app.im.on, "fullscreen"), (app.settings_at.is_some(), "settings"), (app.palette.is_some(), "palette"), (app.ctx_menu.is_some(), "menu")];
    let over: Vec<&str> = over.iter().filter(|o| o.0).map(|o| o.1).collect();
    let mut why: Vec<String> = ctx.repaint_causes().iter().map(|c| format!("{}:{}", c.file.rsplit("/src/").next().unwrap_or(c.file), c.line)).collect();
    why.sort();
    why.dedup();
    format!("{:.0},{:.0},{},{},{},{},{:?},{player},{},{}", size.x, size.y, scroll as u8, press as u8, blurs.0, blurs.1, app.route, over.join("+"), why.join("+"))
}

/// After the app has drawn.
pub fn end(app: &App, ctx: &egui::Context, f: &eframe::Frame) {
    if !with(|p| p.on) {
        return;
    }
    let now = scene(app, ctx);
    let logging = with(|p| {
        p.scene = now;
        p.log.is_some()
    });
    let screen = ctx.viewport_rect();
    let mut painter = ctx.layer_painter(crate::finish::top_layer());
    painter.set_clip_rect(screen);
    painter.add(callback(screen, |p, gl| unsafe { p.end_gpu(gl) }));

    let hz = refresh(f);
    let budget = 1000. / hz;
    let r = Rect::from_min_size(screen.min + vec2(16., 64.), vec2(400., 344.));
    let (tx, dim) = (Color32::WHITE, Color32::from_gray(165));
    let (cpu_col, gpu_col) = (Color32::from_rgb(110, 180, 255), Color32::from_rgb(255, 170, 80));
    painter.rect_filled(r, 12., Color32::from_rgba_unmultiplied(14, 14, 18, 240));
    let text = |x: f32, y: f32, a: Align2, s: &str, c: Color32| {
        painter.text(pos2(r.min.x + x, r.min.y + y), a, s, font(12.), c);
    };
    let (l, rt) = (Align2::LEFT_CENTER, Align2::RIGHT_CENTER);
    // Right edges of typical and slow, for glass on and off.
    let cols = [[212., 268.], [328., 384.]];
    with(|p| {
        for (i, name) in ["Glass on", "Glass off"].iter().enumerate() {
            let live = p.glass == (i == 0);
            painter.text(pos2(r.min.x + cols[i][1], r.min.y + 20.), rt, name, font_w(12., Weight::Medium), if live { tx } else { dim });
            text(cols[i][0], 40., rt, "typical", dim);
            text(cols[i][1], 40., rt, "slow 5%", dim);
        }
        let ms = |v: Option<f32>| v.map_or("–".into(), |v| format!("{v:.1}"));
        for (y, name) in [(62., "Processor, ms"), (82., "Graphics, ms"), (102., "Between frames, ms"), (122., "Longest wait, ms"), (142., "Late frames")] {
            text(16., y, l, name, if y == 62. { cpu_col } else if y == 82. { gpu_col } else { tx });
        }
        for (i, c) in cols.iter().enumerate() {
            let s = &p.sides[1 - i];
            for (y, v) in [(62., &s.cpu), (82., &s.gpu), (102., &s.gap)] {
                for (x, q) in [(c[0], 0.5), (c[1], 0.95)] {
                    let v = v.at(q);
                    text(x, y, rt, &ms(v), if v.is_some_and(|v| v > budget * 1.5) { Color32::from_rgb(255, 110, 110) } else { tx });
                }
            }
            text(c[1], 122., rt, &ms(s.gap.at(1.)), tx);
            text(c[1], 142., rt, &s.gap.over(budget * 1.5).map_or("–".into(), |v| format!("{:.0}%", v * 100.)), tx);
        }
        // The last frames, with the time there is for one across the middle.
        let g = Rect::from_min_max(pos2(r.min.x + 16., r.min.y + 162.), pos2(r.max.x - 16., r.min.y + 242.));
        painter.rect_filled(g, 4., Color32::from_white_alpha(10));
        for (s, col) in [(&p.cpu, cpu_col), (&p.gpu, gpu_col)] {
            let from = KEEP - s.0.len();
            let at = |(i, v): (usize, &f32)| pos2(g.min.x + (from + i) as f32 / (KEEP - 1) as f32 * g.width(), g.max.y - (v / (2. * budget)).min(1.) * g.height());
            painter.add(Shape::line(s.0.iter().enumerate().map(at).collect(), Stroke::new(1., col)));
        }
        painter.hline(g.x_range(), g.center().y, Stroke::new(1., Color32::from_white_alpha(70)));
    });
    text(16., 260., l, &format!("Line: {budget:.1} ms, the time for one frame at {hz:.0} Hz"), dim);
    let blurs = if crate::glass::liquid_on() { crate::glass::last_captures() } else { 0 };
    let causes = ctx.repaint_causes();
    // egui's own (a scroll, a hover) only where nothing of ours asked.
    let why = causes.iter().find(|c| !c.file.contains("/egui-0")).or(causes.first()).map_or("input".into(), |c| format!("{}:{}", c.file.rsplit("/src/").next().unwrap_or(c.file), c.line));
    text(16., 280., l, &format!("Glass copies {blurs} times a frame. Redrawn by {why}"), dim);
    text(16., 300., l, if logging { "Saving every frame to performance.csv" } else { "Can't write performance.csv" }, dim);
    text(16., 324., l, "Ctrl+Shift+G switches glass, Ctrl+Shift+D closes", tx);
}

#[test]
fn a_series_forgets_old_frames_and_ranks_the_rest() {
    let mut s = Series::default();
    assert_eq!((s.at(0.5), s.over(1.)), (None, None));
    s.add(1000.);
    (0..KEEP).for_each(|i| s.add(i as f32));
    assert_eq!((s.at(0.5), s.at(1.)), (Some(150.), Some(299.)));
    assert_eq!(s.over(149.), Some(0.5));
}
