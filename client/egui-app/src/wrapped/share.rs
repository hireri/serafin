//! A page as a picture to pass on, 1080 by 1920. The page is laid out once more as on a phone, in an egui of its own on a
//! thread, and painted off screen; until it is done, soft blobs in the page's colours move where it will be.

use super::gl;
use super::shapes::Hand;
use super::*;
use eframe::egui::{epaint::ClippedPrimitive, TexturesDelta};
use egui_glow::{self, glow};
use std::sync::{Mutex, OnceLock};

const SIZE: [u32; 2] = [1080, 1920];
/// The blobs get at least this long.
const LEAST: f64 = 1.3;

struct Laid {
    shapes: Vec<ClippedPrimitive>,
    textures: TexturesDelta,
    scale: f32,
}

#[derive(Default)]
struct Work {
    laid: Mutex<Option<Laid>>,
    done: OnceLock<Option<Arc<egui::ColorImage>>>,
}

pub(super) struct Share {
    since: f64,
    closing: Option<f64>,
    work: Arc<Work>,
    shown: Option<(egui::TextureHandle, f64)>,
    colors: Vec<Color32>,
    title: String,
}

impl Share {
    pub(super) fn new(ctx: &Context, s: &Show, now: f64) -> Share {
        let (work, main, facts, page) = (Arc::new(Work::default()), ctx.clone(), s.facts.clone(), s.page());
        let at = work.clone();
        std::thread::spawn(move || {
            match lay(&main, facts, page) {
                Some(l) => *at.laid.lock().unwrap_or_else(|e| e.into_inner()) = Some(l),
                None => drop(at.done.set(None)),
            }
            main.request_repaint();
        });
        let look = pages::look(s, page);
        let mut colors: Vec<Color32> = pages::scene(s, &View::new(ctx.content_rect(), true), page).air.iter().map(|a| a.foil.colors()[1]).collect();
        colors.extend([ORANGE, look.fg, PURPLE, PINK].into_iter().chain([look.ground.lit()[0]]));
        colors.dedup();
        Share { since: now, closing: None, work, shown: None, colors, title: format!("Serafin Wrapped {}", s.facts.year) }
    }

    /// Draws it over the page. True once it has gone.
    pub(super) fn show(&mut self, ui: &mut Ui, full: Rect, ground: Color32, top: f32, now: f64) -> bool {
        let ctx = ui.ctx().clone();
        let still = reduced_motion();
        let k = if still { 1. } else { ease_out(((now - self.since) as f32 / 0.35).min(1.)) };
        let gone = self.closing.map_or(0., |t| ((now - t) as f32 / 0.2).min(1.));
        if gone >= 1. || still && self.closing.is_some() {
            return true;
        }
        let base = ui.opacity();
        ui.set_opacity(base * k * (1. - gone));
        let scrim = ui.interact(full, ui.scope_id().with("wrapped-share"), Sense::click_and_drag());
        ui.painter().rect_filled(full, 0., INK.gamma_multiply(0.86));

        let h = (full.height() - 190.).min((full.width() - 48.) * 16. / 9.).min(900.);
        let fig = Rect::from_center_size(full.center() - vec2(0., 34. - 30. * (1. - k)), vec2(h * 9. / 16., h));
        self.develop(ui, full, now);
        let seen = self.shown.as_ref().map_or(0., |s| if still { 1. } else { ((now - s.1) as f32 / 0.45).min(1.) });
        if seen < 1. {
            let p = ui.painter().with_clip_rect(fig.intersect(ui.clip_rect()));
            gl::rounded(&p, fig, 20., || {
                p.rect_filled(fig, 0., ground);
                self.blobs(&p, fig, if still { 0. } else { (now - self.since) as f32 });
            });
        }
        if let Some((t, _)) = &self.shown {
            ui.painter().add(egui::epaint::RectShape::filled(fig, rad(20.), Color32::WHITE.gamma_multiply(smooth(seen))).with_texture(t.id(), Rect::from_min_max(Pos2::ZERO, pos2(1., 1.))));
        }

        let ready = self.shown.is_some();
        let (size, tall, gap) = (18., 44., 10.);
        let labels = [("wrapped-save", "Save image"), ("wrapped-copy", "Copy")];
        let ws = labels.map(|l| text_w(ui.painter(), l.1, font_w(size, Weight::Bold)) + size * 2.7);
        let mut x = full.center().x - (ws[0] + ws[1] + gap) / 2.;
        for ((key, label), w) in labels.into_iter().zip(ws) {
            let r = Rect::from_min_size(pos2(x, fig.max.y + 22.), vec2(w, tall));
            x += w + gap;
            let a = ui.opacity();
            ui.set_opacity(a * if ready { 1. } else { 0.4 });
            let hit = pill(ui, key, r, label, size, 1.);
            ui.set_opacity(a);
            if let (true, Some(Some(img))) = (hit && ready, self.work.done.get()) {
                let (img, title, ctx) = (img.clone(), self.title.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let Some(png) = png(&img) else { return crate::toast::error("Couldn’t make the picture") };
                    if key == "wrapped-save" { crate::viewer::save_bytes(&title, png) } else { crate::viewer::copy_bytes(&ctx, &title, png) }
                });
            }
        }
        let close = round(ui, "wrapped-share-x", if full.width() < full.height() { pos2(full.max.x - 36., full.min.y + top + 64.) } else { full.right_top() + vec2(-34., 34.) }, icon!("x"), 1., 1.);
        let key = [Key::Escape, Key::BrowserBack].into_iter().any(|k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k)));
        let beside = scrim.clicked() && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !fig.contains(p));
        if (close || key || beside) && self.closing.is_none() {
            self.closing = Some(now);
        }
        ui.set_opacity(base);
        false
    }

    /// Paints what the thread has laid out, and takes the picture over once it is there.
    fn develop(&mut self, ui: &Ui, full: Rect, now: f64) {
        if self.shown.is_some() {
            return;
        }
        match self.work.done.get() {
            None => {
                let (work, ctx) = (self.work.clone(), ui.ctx().clone());
                let cb = egui_glow::CallbackFn::new(move |_, p| {
                    let Some(l) = work.laid.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
                    let _ = work.done.set(unsafe { expose(p, l) }.map_err(|e| eprintln!("wrapped picture: {e}")).ok().map(Arc::new));
                    ctx.request_repaint();
                });
                ui.painter().add(egui::PaintCallback { rect: full, callback: Arc::new(cb) });
            }
            Some(Some(img)) if now - self.since >= LEAST => {
                let smooth = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                self.shown = Some((ui.ctx().load_texture("wrapped-share", img.clone(), smooth), now));
            }
            Some(None) if self.closing.is_none() => {
                crate::toast::error("Couldn’t make the picture");
                self.closing = Some(now);
            }
            _ => {}
        }
    }

    fn blobs(&self, p: &Painter, r: Rect, t: f32) {
        const AT: [(f32, f32); 6] = [(0.33, 0.14), (0.79, 0.3), (0.23, 0.5), (0.8, 0.66), (0.4, 0.84), (0.68, 0.48)];
        for (i, (x, y)) in AT.into_iter().enumerate() {
            let (a, pace) = (i as f32 * 1.7, 1.5 - i as f32 * 0.13);
            let (s, c) = (t * pace + a).sin_cos();
            let at = r.min + r.size() * vec2(x + 0.16 * s, y + 0.1 * (c + (t * 0.7 + a).sin()));
            let reach = r.width() * (0.5 + 0.06 * (t * 1.3 + a * 2.).sin());
            p.add(soft(at, reach, self.colors[i % self.colors.len()]));
        }
    }
}

/// A disc that is gone at its edge.
fn soft(at: Pos2, r: f32, c: Color32) -> egui::Mesh {
    const N: u32 = 40;
    const RINGS: u32 = 6;
    let mut m = egui::Mesh::default();
    m.colored_vertex(at, c);
    for ring in 1..=RINGS {
        let k = ring as f32 / RINGS as f32;
        for i in 0..N {
            m.colored_vertex(at + Vec2::angled(i as f32 / N as f32 * std::f32::consts::TAU) * r * k, c.gamma_multiply(1. - smooth(k)));
        }
        for i in 0..N {
            let (a, b) = (1 + (ring - 1) * N + i, 1 + (ring - 1) * N + (i + 1) % N);
            if ring == 1 {
                m.add_triangle(0, a, b);
            } else {
                m.add_triangle(a - N, a, b);
                m.add_triangle(a - N, b, b - N);
            }
        }
    }
    m
}

fn png(img: &egui::ColorImage) -> Option<Vec<u8>> {
    let px: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
    let mut out = std::io::Cursor::new(vec![]);
    image::RgbImage::from_raw(img.size[0] as u32, img.size[1] as u32, px)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Lays `page` out until its covers are there.
fn lay(main: &Context, facts: Arc<Facts>, page: Page) -> Option<Laid> {
    let ctx = Context::default();
    crate::gfx::install(&ctx);
    crate::profile::keep(&ctx);
    gl::lend(main, &ctx);
    let size = match page {
        // All of its cards, however long the list of them is.
        Page::All => {
            let h = super::overview::length(&facts).max(640.);
            vec2(h * 9. / 16., h)
        }
        _ => vec2(360., 640.),
    };
    let (full, scale) = (Rect::from_min_size(Pos2::ZERO, size), SIZE[0] as f32 / size.x);
    let mut show = Show::still(&ctx, facts, page, full);
    let mut textures = TexturesDelta::default();
    let (began, mut settled) = (std::time::Instant::now(), false);
    for i in 0.. {
        let mut raw = egui::RawInput { screen_rect: Some(full), time: Some(i as f64), max_texture_side: Some(4096), ..Default::default() };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
        let out = ctx.run_ui(raw, |ui| show.picture(ui, full, page));
        textures.append(out.textures_delta);
        // One more after they have all come: that one shows them.
        let all = i >= 4 && !ctx.has_pending_images();
        if began.elapsed().as_secs_f32() > 8. || all && settled {
            return Some(Laid { shapes: ctx.tessellate(out.shapes, out.pixels_per_point), textures, scale: out.pixels_per_point });
        }
        settled = all;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    None
}

/// Paints it off screen and reads it back. What was bound before is bound again.
unsafe fn expose(p: &egui_glow::Painter, mut l: Laid) -> Result<egui::ColorImage, String> {
    use glow::HasContext as _;
    let gl = p.gl().clone();
    let [w, h] = SIZE.map(|v| v as i32);
    let mut own = egui_glow::Painter::new(gl.clone(), "", None, true).map_err(|e| e.to_string())?;
    let was = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
    let (buf, fbo) = (gl.create_renderbuffer()?, gl.create_framebuffer()?);
    gl.bind_renderbuffer(glow::RENDERBUFFER, Some(buf));
    gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w, h);
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
    gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(buf));
    let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
    let got = if whole {
        own.clear(SIZE, [0., 0., 0., 1.]);
        own.paint_and_update_textures(SIZE, l.scale, &l.shapes, &mut l.textures);
        Ok(own.read_screen_rgba(SIZE))
    } else {
        Err("no framebuffer".into())
    };
    own.destroy();
    gl.bind_framebuffer(glow::FRAMEBUFFER, was);
    gl.bind_renderbuffer(glow::RENDERBUFFER, None);
    gl.delete_framebuffer(fbo);
    gl.delete_renderbuffer(buf);
    got
}

impl Show {
    /// A page as it is once everything on it has come, answered and with nothing left to press.
    fn still(ctx: &Context, facts: Arc<Facts>, page: Page, full: Rect) -> Show {
        let mut s = Show::with(facts, ctx, full, Sound::silent(), tune::Tune::new(ctx, "", 0.), false);
        let v = View::new(full, true);
        (s.at, s.act, s.since, s.card, s.puffs, s.won) = (s.pages.iter().position(|p| *p == page).unwrap_or(0), Act::On, -9., true, 3, Some(-9.));
        if let Some(t) = s.facts.top.first() {
            s.say = Some((format!("Most played song of {}", s.facts.year), format!("{} by {}, {} plays.", t.track.title, t.track.artists.join(", "), t.plays)));
        }
        s.ground = pages::look(&s, page).ground;
        let scene = pages::scene(&s, &v, page);
        let mut k = 0..;
        s.hands = scene.hands.map(|f| Hand::new(k.next().unwrap_or(0), f));
        s.air = scene.air.into_iter().enumerate().map(|(n, a)| Air::new(a, n, &v, &s.hands, true)).collect();
        s
    }

    fn picture(&mut self, ui: &mut Ui, full: Rect, page: Page) {
        let v = View::new(full, true);
        for _ in 0..20 {
            self.step(&v, 0., 0.03);
        }
        let look = pages::look(self, page);
        self.light = (pos2(look.light.x, look.light.y), Vec2::ZERO);
        let mut ui = App::region(ui, full);
        self.paint(ui.painter(), &v, full, 0.);
        pages::draw(&mut ui, self, &v, page, Ink { t: 99., out: 0., fg: look.fg });
        if page != Page::All {
            // Whose it is, and from where.
            let r = Rect::from_min_max(pos2(14., full.max.y - 58.), pos2(full.max.x - 14., full.max.y - 14.));
            ui.painter().rect_filled(r, rad(22.), INK);
            pages::me(&ui, &v, pos2(r.min.x + 16., r.center().y - 14.), 16., PINK, 1., egui::Align::Min);
            let nobody = crate::profile::name().trim().is_empty() && crate::profile::picture_uri().is_none();
            let (at, side) = if nobody { (r.center(), egui::Align2::CENTER_CENTER) } else { (r.right_center() - vec2(18., 0.), egui::Align2::RIGHT_CENTER) };
            ui.painter().text(at, side, "Serafin Wrapped", font_w(15., Weight::Bold), PINK);
        }
    }
}
