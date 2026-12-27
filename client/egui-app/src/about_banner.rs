//! The banner of the About page: the logo, flat, in rings that keep its distance. Ported from `design/settings-mockup.html`;
//! all lengths are in its banner units, which are points. The rings drift by themselves, turning the logo hurries them and a
//! tap sends one more. The logo's coverage and the distance field are only drawn again when its pose or the size changes.

use crate::gfx::{icon_scaled, reduced_motion};
use crate::logo3d::Model;
use crate::phone::scroll::{self, Axis};
use crate::theme::Theme;
use eframe::egui::{self, vec2, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Ui};
use egui_glow::{self, glow, glow::HasContext};
use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const RINGS: [u32; 10] = [0x00595a, 0x5cb6e5, 0xae5c00, 0xfcca8e, 0xcc3146, 0xffc3c2, 0x7c1c71, 0xb36bc4, 0xc5d3ff, 0x5e6fb5];
const CELL: usize = 3;
/// The field is softened this many cells either way, or every gap between the feathers leaves a crease in the rings near it.
const SOFT: usize = 4;
/// Banner units per model unit, and half the side of the square the logo's coverage is drawn in (its farthest point is 95).
const SCALE: f32 = 87.5;
const REACH: f32 = 100.;
/// Ring widths a second.
const DRIFT: f32 = 0.1;
/// The logo's centre from the banner's left and top.
const CENTRE: egui::Vec2 = vec2(123., 150.);

const LOGO_VERT: &str = "precision highp float;
in vec3 a_pos;
uniform mat3 u_r;
uniform float u_k;
void main() { gl_Position = vec4((u_r * a_pos).xy * u_k, 0.0, 1.0); }";
const LOGO_FRAG: &str = "precision highp float;
out vec4 o;
void main() { o = vec4(1.0); }";

const VERT: &str = "precision highp float;
out vec2 v_uv;
void main() {
    v_uv = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    gl_Position = vec4(v_uv * 2.0 - 1.0, 0.0, 1.0);
}";
// The samplers say highp: GLES reads them as lowp otherwise, which would cut the distances off at 2.
const FRAG: &str = "precision highp float;
in vec2 v_uv;
out vec4 o;
uniform highp sampler2D u_field;
uniform highp sampler2D u_logo;
uniform vec2 u_size;
uniform vec2 u_cells;
uniform float u_ppp;
uniform float u_rad[11];
uniform vec3 u_col[11];
uniform vec3 u_ax;
uniform vec3 u_in;
uniform vec4 u_corner; // top left, top right, bottom left, bottom right
void main() {
    vec2 p = v_uv * u_size;
    float d = texture(u_field, p / u_cells).r;
    vec3 c = u_col[10];
    for (int i = 9; i >= 0; i--) c = mix(c, u_col[i], clamp((u_rad[i] - d) * u_ppp + 0.5, 0.0, 1.0));
    c = mix(c, u_in, clamp((15.0 - d) * u_ppp + 0.5, 0.0, 1.0));
    vec2 l = (p - vec2(123.0, u_size.y - 150.0)) / 200.0 + 0.5;
    if (all(greaterThan(l, vec2(0.0))) && all(lessThan(l, vec2(1.0)))) c = mix(c, u_ax, texture(u_logo, l).r);
    vec2 h = u_size * 0.5;
    vec2 side = p.y > h.y ? u_corner.xy : u_corner.zw;
    float r = p.x < h.x ? side.x : side.y;
    vec2 q = abs(p - h) - h + r;
    float a = clamp(0.5 - (length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r) * u_ppp, 0.0, 1.0);
    o = vec4(c * a, a);
}";

#[derive(Clone, Copy, Default)]
struct Spin {
    yaw: f32,
    pitch: f32,
    vyaw: f32,
    vpitch: f32,
    /// The whole turn it settles on.
    home: f32,
    held: bool,
    flow: f32,
    push: f32,
    hurry: f32,
    last: f64,
}

struct Res {
    logo: crate::glass::Prog,
    rings: crate::glass::Prog,
    fbo: glow::Framebuffer,
    cover: glow::Texture,
    field: glow::Texture,
    indices: i32,
    /// Yaw, pitch, the coverage's side and the field's width, as last drawn.
    drawn: Option<(f32, f32, i32, usize)>,
}

#[derive(Default)]
struct Gl {
    res: Option<Res>,
    failed: bool,
}

type Shared = Arc<Mutex<Gl>>;

struct Frame {
    spin: Spin,
    size: egui::Vec2,
    ax: [f32; 3],
    corner: [f32; 4],
}

impl crate::app::App {
    pub(crate) fn about_banner(&mut self, ui: &mut Ui, r: Rect, corner: CornerRadius) {
        banner(ui, &self.t, r, corner);
    }
}

fn banner(ui: &mut Ui, t: &Theme, r: Rect, corner: CornerRadius) {
    if !ui.is_rect_visible(r) {
        return;
    }
    let ctx = ui.ctx().clone();
    let id = Id::unique("about-banner");
    let shared: Shared = ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Shared>(id.with("gl"), Default::default).clone());
    if shared.lock().unwrap().failed {
        ui.painter().rect_filled(r, corner, t.ax.gamma_multiply(0.18));
        icon_scaled(ui, icon!("serafin"), r.min + CENTRE, 174., 1., t.ax);
        return;
    }
    let spin = turn(ui, id, r);
    let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()].map(|v| v as f32 / 255.);
    let f = Frame { spin, size: r.size(), ax: rgb(t.ax), corner: [corner.nw, corner.ne, corner.sw, corner.se].map(f32::from) };
    let repaint = ctx.clone();
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let mut st = shared.lock().unwrap();
        if st.failed {
            return;
        }
        if let Err(e) = unsafe { draw(&mut st, gp.gl(), &info, &f) } {
            eprintln!("about banner: {e}");
            st.failed = true;
            repaint.request_repaint();
        }
    });
    ui.painter().add(egui::PaintCallback { rect: r, callback: Arc::new(cb) });
}

/// Takes the finger and moves everything on by a frame.
fn turn(ui: &mut Ui, id: Id, r: Rect) -> Spin {
    let ctx = ui.ctx().clone();
    let logo = Rect::from_center_size(r.min + CENTRE, vec2(140., 140.));
    let phone = crate::phone::is_phone();
    // On the phone a sideways drag anywhere turns it; up and down only on the logo itself, elsewhere it scrolls the page.
    scroll::keep(&ctx, r.intersect(ui.clip_rect()));
    scroll::keep_vertical(&ctx, logo.intersect(ui.clip_rect()));
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let on_logo = ctx.input(|i| i.pointer.press_origin()).is_some_and(|o: Pos2| logo.contains(o));
    let axis = scroll::axis(&ctx);
    let held = resp.is_pointer_button_down_on() && (!phone || on_logo || axis != Some(Axis::Vertical));
    let (now, focused) = ctx.input(|i| (i.time, i.focused));
    let mut s: Spin = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let dt = ((now - s.last) as f32).clamp(0., 0.05);
    s.last = now;

    if held && !s.held {
        (s.vyaw, s.vpitch) = (0., 0.);
    }
    if held && resp.dragged() && (!phone || on_logo || axis == Some(Axis::Horizontal)) {
        let d = resp.drag_delta() * 0.011;
        s.yaw += d.x;
        s.pitch = (s.pitch + d.y).clamp(-1.2, 1.2);
        if d != egui::Vec2::ZERO {
            let per = 0.4 / dt.max(0.004);
            (s.vyaw, s.vpitch) = (0.6 * s.vyaw + d.x * per, 0.6 * s.vpitch + d.y * per);
        }
    }
    // A flick carries it round whole turns before it settles face on.
    if !held && s.held {
        s.home = ((s.yaw + s.vyaw * 0.3) / TAU).round() * TAU;
    }
    s.held = held;
    if resp.clicked() {
        s.push = (s.push + 1.).min(2.);
        crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
    }

    let turning = held || (s.yaw - s.home).abs() + s.pitch.abs() + s.vyaw.abs() + s.vpitch.abs() > 0.004;
    if held {
        let k = (-dt * 8.).exp();
        (s.vyaw, s.vpitch) = (s.vyaw * k, s.vpitch * k);
    } else if turning {
        // Critically damped: it comes home without a wobble.
        const W: f32 = 4.2;
        s.vyaw += (-W * W * (s.yaw - s.home) - 2. * W * s.vyaw) * dt;
        s.vpitch += (-W * W * s.pitch - 2. * W * s.vpitch) * dt;
        s.yaw += s.vyaw * dt;
        s.pitch += s.vpitch * dt;
    } else {
        (s.yaw, s.pitch, s.vyaw, s.vpitch, s.home) = (0., 0., 0., 0., 0.);
    }
    // Eased both ways and capped, so a hard flick never turns into a tunnel.
    s.hurry += ((s.vyaw.hypot(s.vpitch) * 0.12).min(0.9) - s.hurry) * (1. - (-dt * 3.).exp());
    let on = s.push * (1. - (-dt * 4.).exp());
    s.push -= on;
    let drift = if reduced_motion() || !focused { 0. } else { DRIFT };
    s.flow = (s.flow + on + (s.hurry + drift) * dt).rem_euclid(RINGS.len() as f32);
    ctx.data_mut(|d| d.insert_temp(id, s));

    if held {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    } else if resp.hovered() {
        ctx.set_cursor_icon(CursorIcon::Grab);
    }
    if turning || s.push > 0.002 || s.hurry > 0.01 {
        ctx.request_repaint();
    } else if drift > 0. {
        ctx.request_repaint_after(Duration::from_millis(33));
    }
    s
}

unsafe fn init(gl: &glow::Context, mesh: &Model) -> Result<Res, String> {
    let logo = crate::glass::build_with(gl, LOGO_VERT, LOGO_FRAG, &["u_r", "u_k"])?;
    let rings = crate::glass::build_with(gl, VERT, FRAG, &["u_field", "u_logo", "u_size", "u_cells", "u_ppp", "u_rad", "u_col", "u_ax", "u_in", "u_corner"])?;
    gl.bind_vertex_array(Some(logo.1));
    let buffer = |target, data: Vec<u8>| -> Result<(), String> {
        gl.bind_buffer(target, Some(gl.create_buffer()?));
        gl.buffer_data_u8_slice(target, &data, glow::STATIC_DRAW);
        Ok(())
    };
    buffer(glow::ARRAY_BUFFER, mesh.v.iter().flatten().flat_map(|v| v.to_ne_bytes()).collect())?;
    buffer(glow::ELEMENT_ARRAY_BUFFER, mesh.t.iter().flatten().flat_map(|v| v.to_ne_bytes()).collect())?;
    let at = gl.get_attrib_location(logo.0, "a_pos").ok_or("no a_pos")?;
    gl.enable_vertex_attrib_array(at);
    gl.vertex_attrib_pointer_f32(at, 3, glow::FLOAT, false, 12, 0);
    gl.bind_vertex_array(None);
    let texture = || -> Result<glow::Texture, String> {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        Ok(t)
    };
    Ok(Res { fbo: gl.create_framebuffer()?, cover: texture()?, field: texture()?, indices: mesh.t.len() as i32 * 3, logo, rings, drawn: None })
}

unsafe fn draw(st: &mut Gl, gl: &glow::Context, info: &egui::PaintCallbackInfo, f: &Frame) -> Result<(), String> {
    let mesh = crate::logo3d::model();
    if st.res.is_none() {
        st.res = Some(init(gl, mesh)?);
    }
    let res = st.res.as_mut().unwrap();
    let ppp = info.pixels_per_point;
    let px = |v: f32| (v * ppp).round() as i32;
    let (area, screen_h) = (info.viewport, info.screen_size_px[1] as i32);
    // Twice the screen's pixels, so that sampling it smooths the logo's edge.
    let side = px(4. * REACH).clamp(64, 1536);
    let (gw, gh) = ((f.size.x / CELL as f32).ceil() as usize, (f.size.y / CELL as f32).ceil() as usize);
    let (sy, cy) = f.spin.yaw.sin_cos();
    let (sp, cp) = f.spin.pitch.sin_cos();
    let rot = [cy, sy * sp, -sy * cp, 0., cp, sp, sy, -cy * sp, cy * cp];

    gl.active_texture(glow::TEXTURE0);
    let key = (f.spin.yaw, f.spin.pitch, side, gw);
    if res.drawn != Some(key) {
        gl.bind_texture(glow::TEXTURE_2D, Some(res.field));
        let field: Vec<u8> = distances(mesh, &rot, gw, gh, f.size.y).iter().flat_map(|v| v.to_ne_bytes()).collect();
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R16F as i32, gw as i32, gh as i32, 0, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(&field)));

        gl.bind_texture(glow::TEXTURE_2D, Some(res.cover));
        if res.drawn.is_none_or(|d| d.2 != side) {
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R8 as i32, side, side, 0, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        }
        let prev = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(res.fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(res.cover), 0);
        let complete = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        if complete {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.viewport(0, 0, side, side);
            gl.clear_color(0., 0., 0., 0.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.use_program(Some(res.logo.0));
            gl.bind_vertex_array(Some(res.logo.1));
            gl.uniform_matrix_3_f32_slice(res.logo.2[0].as_ref(), false, &rot);
            gl.uniform_1_f32(res.logo.2[1].as_ref(), SCALE / REACH);
            gl.draw_elements(glow::TRIANGLES, res.indices, glow::UNSIGNED_INT, 0);
            gl.enable(glow::SCISSOR_TEST);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
        if !complete {
            return Err("framebuffer incomplete".into());
        }
        res.drawn = Some(key);
    }

    // Not `viewport_in_pixels`, which is clamped to the window and would squeeze a banner that runs past an edge.
    let (w, h) = (px(area.max.x) - px(area.min.x), px(area.max.y) - px(area.min.y));
    gl.viewport(px(area.min.x), screen_h - px(area.max.y), w, h);
    gl.use_program(Some(res.rings.0));
    gl.bind_vertex_array(Some(res.rings.1));
    gl.enable(glow::BLEND);
    gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
    let u = &res.rings.2;
    let (n, t) = (f.spin.flow.floor() as i32, f.spin.flow.fract());
    let rad: [f32; 11] = std::array::from_fn(|i| {
        let x = i as f32 - 1. + t;
        15. + 34. * x + 3.6 * x * x
    });
    let col: Vec<f32> = (0..11).flat_map(|i| {
        let c = RINGS[(i - 1 - n).rem_euclid(10) as usize];
        [c >> 16, c >> 8, c].map(|v| (v & 255) as f32 / 255.)
    }).collect();
    gl.active_texture(glow::TEXTURE1);
    gl.bind_texture(glow::TEXTURE_2D, Some(res.cover));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_2D, Some(res.field));
    gl.uniform_1_i32(u[0].as_ref(), 0);
    gl.uniform_1_i32(u[1].as_ref(), 1);
    gl.uniform_2_f32(u[2].as_ref(), f.size.x, f.size.y);
    gl.uniform_2_f32(u[3].as_ref(), (gw * CELL) as f32, (gh * CELL) as f32);
    gl.uniform_1_f32(u[4].as_ref(), ppp);
    gl.uniform_1_f32_slice(u[5].as_ref(), &rad);
    gl.uniform_3_f32_slice(u[6].as_ref(), &col);
    gl.uniform_3_f32(u[7].as_ref(), f.ax[0], f.ax[1], f.ax[2]);
    // The ground around the logo: the accent, very dark.
    gl.uniform_3_f32(u[8].as_ref(), f.ax[0] * 0.16, f.ax[1] * 0.16, f.ax[2] * 0.16);
    gl.uniform_4_f32(u[9].as_ref(), f.corner[0], f.corner[1], f.corner[2], f.corner[3]);
    gl.draw_arrays(glow::TRIANGLES, 0, 3);
    gl.bind_vertex_array(None);
    Ok(())
}

/// How far each cell of a `gw` x `gh` grid (bottom row first) is from the logo turned by the column-major `rot`, in banner units.
fn distances(mesh: &Model, rot: &[f32; 9], gw: usize, gh: usize, height: f32) -> Vec<f32> {
    // The silhouette at two samples a cell.
    let (w, h, k) = (gw * 2, gh * 2, 2. / CELL as f32);
    let (cx, cy) = (CENTRE.x, height - CENTRE.y);
    let v: Vec<[f32; 2]> = mesh.v.iter().map(|p| {
        let at = |i: usize| rot[i] * p[0] + rot[i + 3] * p[1] + rot[i + 6] * p[2];
        [(cx + at(0) * SCALE) * k, (cy + at(1) * SCALE) * k]
    }).collect();
    let mut hit = vec![false; w * h];
    let edge = |a: [f32; 2], b: [f32; 2], x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    for t in &mesh.t {
        let [a, b, c] = t.map(|i| v[i as usize]);
        let area = edge(a, b, c[0], c[1]);
        let x0 = (a[0].min(b[0]).min(c[0]) - 0.5).ceil().max(0.) as usize;
        let x1 = (a[0].max(b[0]).max(c[0]) - 0.5).floor().min(w as f32 - 1.);
        let y0 = (a[1].min(b[1]).min(c[1]) - 0.5).ceil().max(0.) as usize;
        let y1 = (a[1].max(b[1]).max(c[1]) - 0.5).floor().min(h as f32 - 1.);
        if area == 0. || x1 < 0. || y1 < 0. {
            continue;
        }
        for y in y0..=y1 as usize {
            for x in x0..=x1 as usize {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                if edge(a, b, px, py) * area >= 0. && edge(b, c, px, py) * area >= 0. && edge(c, a, px, py) * area >= 0. {
                    hit[y * w + x] = true;
                }
            }
        }
    }
    let mut f: Vec<f32> = (0..gw * gh).map(|i| {
        let o = i / gw * 2 * w + i % gw * 2;
        let a = [o, o + 1, o + w, o + w + 1].iter().filter(|&&k| hit[k]).count() as f32 / 4.;
        if a > 0. { (0.5 - a).max(0.).powi(2) } else { 1e10 }
    }).collect();
    let mut line = Vec::new();
    for x in 0..gw {
        edt(&mut f, x, gw, gh, &mut line);
    }
    for y in 0..gh {
        edt(&mut f, y * gw, 1, gw, &mut line);
    }
    f.iter_mut().for_each(|d| *d = d.sqrt() * CELL as f32);
    for _ in 0..2 {
        for x in 0..gw {
            soften(&mut f, x, gw, gh, &mut line);
        }
        for y in 0..gh {
            soften(&mut f, y * gw, 1, gw, &mut line);
        }
    }
    f
}

/// Exact squared distance along one line (Felzenszwalb and Huttenlocher).
fn edt(f: &mut [f32], o: usize, step: usize, n: usize, g: &mut Vec<f32>) {
    g.clear();
    g.extend((0..n).map(|q| f[o + q * step]));
    // Parabolas of the lower envelope: where each sits and from where it is the lowest.
    let mut hull: Vec<(usize, f64)> = Vec::with_capacity(n);
    hull.push((0, f64::NEG_INFINITY));
    for q in 1..n {
        let from = loop {
            let Some(&(r, z)) = hull.last() else { break f64::NEG_INFINITY };
            let s = (g[q] as f64 - g[r] as f64 + (q * q) as f64 - (r * r) as f64) / (q - r) as f64 / 2.;
            if s > z {
                break s;
            }
            hull.pop();
        };
        hull.push((q, from));
    }
    let mut k = 0;
    for q in 0..n {
        while hull.get(k + 1).is_some_and(|h| h.1 < q as f64) {
            k += 1;
        }
        let r = hull[k].0;
        f[o + q * step] = g[r] + (q as f32 - r as f32).powi(2);
    }
}

/// A running average along one line, [`SOFT`] cells either way.
fn soften(f: &mut [f32], o: usize, step: usize, n: usize, g: &mut Vec<f32>) {
    g.clear();
    g.extend((0..n).map(|q| f[o + q * step]));
    let mut sum: f32 = (0..=2 * SOFT).map(|i| g[i.saturating_sub(SOFT).min(n - 1)]).sum();
    for q in 0..n {
        f[o + q * step] = sum / (2 * SOFT + 1) as f32;
        sum += g[(q + SOFT + 1).min(n - 1)] - g[q.saturating_sub(SOFT)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_grows_away_from_the_logo() {
        let (gw, gh) = (137, 84);
        let f = distances(crate::logo3d::model(), &[1., 0., 0., 0., 1., 0., 0., 0., 1.], gw, gh, 250.);
        let at = |x: f32, y: f32| f[(y as usize / CELL) * gw + x as usize / CELL];
        assert!(at(123., 100.) < 8., "middle of the logo");
        assert!(at(250., 100.) > at(225., 100.) && at(400., 100.) > 150.);
        assert!(f.iter().all(|d| d.is_finite() && *d < 1000.));
    }
}
