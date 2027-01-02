//! Wrapped's GL side: the lit stage behind a page, and the balloons (real meshes, lit by a picture of a sunrise).

use super::View;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Vec2};
use egui_glow::glow::{self, HasContext};
use std::sync::{Arc, OnceLock};

type Cached<T> = Arc<OnceLock<Option<T>>>;

/// Held by the context: a reopened window has a new GL context.
fn cached<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, id: &str) -> Cached<T> {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Cached<T>>(egui::Id::unique(id), Default::default).clone())
}

/// The callback's own rect in pixels: left, bottom, width, height. Runs past the window's edges where the rect does.
fn place(info: &egui::PaintCallbackInfo) -> [i32; 4] {
    let (k, r) = (info.pixels_per_point, info.viewport);
    let px = |v: f32| (v * k).round() as i32;
    [px(r.min.x), info.screen_size_px[1] as i32 - px(r.max.y), px(r.max.x) - px(r.min.x), px(r.max.y) - px(r.min.y)]
}

/// Gives another egui on the same GL context what is built already.
pub(super) fn lend(from: &egui::Context, to: &egui::Context) {
    let (stage, air) = (cached::<crate::glass::Prog>(from, "wrapped-stage"), cached::<Air>(from, "wrapped-air"));
    to.data_mut(|d| {
        d.insert_temp(egui::Id::unique("wrapped-stage"), stage);
        d.insert_temp(egui::Id::unique("wrapped-air"), air);
    });
}

// ---- The stage ----

const STAGE_VERT: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const STAGE_FRAG: &str = r#"
precision highp float;
in vec2 v_uv;
out vec4 o;
uniform int u_over;     // 0 the lit backdrop, 1 the corners' shade, the grain and the dark over the shapes
uniform vec2 u_px;      // size of the drawn rect in pixels
uniform vec3 u_scene;   // where the rect's corner is on the page, and page points per pixel
uniform vec2 u_size;    // the page's size
uniform vec2 u_light;   // where the pool of light is
uniform vec3 u_a[3];    // the page's colours: lit, plain, corner
uniform vec3 u_b[3];    // the next page's, behind the wipe
uniform vec4 u_wipe;    // the stroke's two ends
uniform float u_w;      // its half width; none below 0
uniform vec4 u_beam[2]; // from where, the way it points, its length
uniform vec2 u_lum;     // the beams' strength
uniform vec3 u_alpha;   // opacity, darkness, how dark the corners are

vec3 lit(vec3 c[3], float q) { return q < 0.3 ? mix(c[0], c[1], q / 0.3) : mix(c[1], c[2], clamp((q - 0.3) / 0.7, 0.0, 1.0)); }
float noise(vec2 p) { vec3 q = fract(vec3(p.xyx) * 0.1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }

void main() {
    vec2 px = vec2(v_uv.x, 1.0 - v_uv.y) * u_px, p = u_scene.xy + px * u_scene.z;
    float q = length(p - u_light) / (length(u_size) * 0.78), n = noise(floor(px));
    if (u_over == 1) {
        float a = u_alpha.z * clamp((q - 0.3) / 0.7, 0.0, 1.0);
        vec4 c = vec4(vec3(12.0, 0.0, 30.0) / 255.0 * a, a);
        float g = noise(floor(px) + 71.0) * 0.028;
        c = c * (1.0 - g) + vec4(vec3(step(0.5, n)) * g, g);
        float d = u_alpha.y * 0.97;
        c = c * (1.0 - d) + vec4(vec3(3.0, 0.0, 8.0) / 255.0 * d, d);
        o = c * u_alpha.x;
        return;
    }
    vec3 c = lit(u_a, q);
    if (u_w > 0.0) {
        vec2 d = u_wipe.zw - u_wipe.xy, r = p - u_wipe.xy;
        float l = length(r - d * clamp(dot(r, d) / max(dot(d, d), 1.0), 0.0, 1.0));
        c = mix(c, lit(u_b, q), clamp((u_w - l) / u_scene.z + 0.5, 0.0, 1.0));
    }
    for (int i = 0; i < 2; i++) {
        float l = length(u_beam[i].zw);
        if (l < 1.0 || u_lum[i] <= 0.0) continue;
        vec2 d = u_beam[i].zw / l, r = p - u_beam[i].xy;
        float b = dot(r, d) / l, a = (r.x * d.y - r.y * d.x) / (l * 0.84);
        if (b <= 0.0 || b >= 1.0) continue;
        float w = max(0.0, 1.0 - abs(a) / (0.05 + 0.42 * b));
        c += vec3(1.0, 0.941, 0.988) * (w * w * (3.0 - 2.0 * w) * pow(1.0 - b, 1.1) * min(1.0, b * 9.0) * u_lum[i]);
    }
    // Half a step of noise, or the slow gradients show their bands.
    o = vec4(clamp(c + (n - 0.5) / 255.0, 0.0, 1.0), 1.0) * u_alpha.x;
}
"#;

const STAGE_U: [&str; 12] =
    ["u_over", "u_px", "u_scene", "u_size", "u_light", "u_a[0]", "u_b[0]", "u_wipe", "u_w", "u_beam[0]", "u_lum", "u_alpha"];

pub(crate) type Lit = [Color32; 3];

/// What lights a page this frame, in the page's own points.
#[derive(Clone, Copy)]
pub(crate) struct Stage {
    pub light: Pos2,
    pub a: Lit,
    /// The next page's colours, and the stroke they arrive on: its ends and half width.
    pub wipe: Option<(Lit, [Pos2; 2], f32)>,
    /// Where a beam comes from, and the way it points, as long as it is.
    pub beams: [(Pos2, Vec2); 2],
    /// How strong each of them is.
    pub lum: [f32; 2],
    pub dark: f32,
    /// How dark the corners are.
    pub shade: f32,
}

/// Paints the stage seen through `hole`. `over` is the part that lies on the shapes.
pub(crate) fn stage(p: &Painter, v: &View, hole: Rect, s: Stage, over: bool) {
    let (prog, v, alpha) = (cached::<crate::glass::Prog>(p.ctx(), "wrapped-stage"), *v, p.opacity());
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let gl = gp.gl();
        let build = || crate::glass::build_with(gl, STAGE_VERT, STAGE_FRAG, &STAGE_U).map_err(|e| eprintln!("wrapped stage: {e}")).ok();
        let Some((program, vao, u)) = prog.get_or_init(build) else { return };
        let (at, k) = (place(&info), info.pixels_per_point);
        let flat = |c: Lit| -> Vec<f32> { c.iter().flat_map(|c| c.to_array().into_iter().take(3).map(|v| v as f32 / 255.)).collect() };
        let org = (info.viewport.min - v.at) / v.k;
        unsafe {
            gl.viewport(at[0], at[1], at[2], at[3]);
            gl.use_program(Some(*program));
            gl.bind_vertex_array(Some(*vao));
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.uniform_1_i32(u[0].as_ref(), over as i32);
            gl.uniform_2_f32(u[1].as_ref(), at[2] as f32, at[3] as f32);
            gl.uniform_3_f32(u[2].as_ref(), org.x, org.y, 1. / (k * v.k));
            gl.uniform_2_f32(u[3].as_ref(), v.w, v.h);
            gl.uniform_2_f32(u[4].as_ref(), s.light.x, s.light.y);
            gl.uniform_3_f32_slice(u[5].as_ref(), &flat(s.a));
            let (b, [f, t], w) = s.wipe.unwrap_or((s.a, [Pos2::ZERO; 2], -1.));
            gl.uniform_3_f32_slice(u[6].as_ref(), &flat(b));
            gl.uniform_4_f32(u[7].as_ref(), f.x, f.y, t.x, t.y);
            gl.uniform_1_f32(u[8].as_ref(), w);
            let beams: Vec<f32> = s.beams.iter().flat_map(|(o, d)| [o.x, o.y, d.x, d.y]).collect();
            gl.uniform_4_f32_slice(u[9].as_ref(), &beams);
            gl.uniform_2_f32(u[10].as_ref(), s.lum[0], s.lum[1]);
            gl.uniform_3_f32(u[11].as_ref(), alpha, s.dark, s.shade);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
        }
    });
    p.add(egui::PaintCallback { rect: hole, callback: Arc::new(cb) });
}

// ---- Round corners ----

const CORNER_FRAG: &str = r#"
precision highp float;
in vec2 v_uv;
out vec4 o;
uniform sampler2D u_was;
uniform vec2 u_side;    // which corner: 0 or 1 each way
uniform float u_part;   // how much of its quarter of the texture a corner fills
uniform vec2 u_r;       // the corner's radius, and the side of the box around it, in pixels
void main() {
    vec2 p = v_uv * u_r.y, e = mix(u_r.x - p, p - (u_r.y - u_r.x), u_side);
    float out_ = clamp(length(max(e, 0.0)) - u_r.x + 0.5, 0.0, 1.0);
    o = vec4(texture(u_was, (v_uv * u_part + u_side) * 0.5).rgb, 1.0) * out_;
}
"#;

type Kept = Arc<std::sync::Mutex<Option<(glow::Texture, Option<glow::Framebuffer>, i32)>>>;

/// Runs `draw`, which fills `hole` up to its square corners, and rounds them off: what was there before is put back. Anything
/// softer at the edge would show the layers below through the one on top.
pub(super) fn rounded<T>(p: &Painter, hole: Rect, round: f32, draw: impl FnOnce() -> T) -> T {
    if round < 0.5 {
        return draw();
    }
    let kept = p.ctx().data_mut(|d| d.get_temp_mut_or_insert_with::<Kept>(egui::Id::unique("wrapped-corners"), Default::default).clone());
    let prog = cached::<crate::glass::Prog>(p.ctx(), "wrapped-corner");
    let boxes = move |info: &egui::PaintCallbackInfo| {
        let ([x, y, w, h], r) = (place(info), round * info.pixels_per_point);
        let c = (r.ceil() as i32 + 1).min(w / 2).min(h / 2).max(1);
        (c, r, [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| ([x + i * (w - c), y + j * (h - c), c, c], [i, j])))
    };
    let keep = kept.clone();
    let save = egui_glow::CallbackFn::new(move |info, gp| {
        let (gl, (c, _, at)) = (gp.gl(), boxes(&info));
        let Ok(mut kept) = keep.lock() else { return };
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            if kept.is_none_or(|k| k.2 < c) {
                if let Some((t, f, _)) = kept.take() {
                    gl.delete_texture(t);
                    f.iter().for_each(|f| gl.delete_framebuffer(*f));
                }
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, c * 2, c * 2, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                *kept = Some((t, if cfg!(target_os = "ios") { gl.create_framebuffer().ok() } else { None }, c));
            }
            let Some((t, f, n)) = *kept else { return };
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            crate::glass::copy_boxes(gl, f, t, &at.map(|(from, [i, j])| (from, [i * n, j * n])));
        }
    });
    p.add(egui::PaintCallback { rect: hole, callback: Arc::new(save) });
    let out = draw();
    let back = egui_glow::CallbackFn::new(move |info, gp| {
        let (gl, (c, r, at)) = (gp.gl(), boxes(&info));
        let build = || crate::glass::build_with(gl, STAGE_VERT, CORNER_FRAG, &["u_was", "u_side", "u_r", "u_part"]).map_err(|e| eprintln!("wrapped corners: {e}")).ok();
        let (Some((program, vao, u)), Some((t, _, n))) = (prog.get_or_init(build), kept.lock().ok().and_then(|k| *k)) else { return };
        unsafe {
            gl.use_program(Some(*program));
            gl.bind_vertex_array(Some(*vao));
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.uniform_1_i32(u[0].as_ref(), 0);
            gl.uniform_2_f32(u[2].as_ref(), r, c as f32);
            // The boxes may fill less of the texture than it has.
            gl.uniform_1_f32(u[3].as_ref(), c as f32 / n as f32);
            for ([x, y, w, h], [i, j]) in at {
                gl.viewport(x, y, w, h);
                gl.uniform_2_f32(u[1].as_ref(), i as f32, j as f32);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            gl.bind_vertex_array(None);
        }
    });
    p.add(egui::PaintCallback { rect: hole, callback: Arc::new(back) });
    out
}

// ---- Balloons ----

const AIR_FRAG: &str = r#"
precision highp float;
in vec3 n;
in float rim;
out vec4 o;
uniform vec3 A, B, C;
uniform sampler2D env;
uniform float turn;
uniform vec4 flatc;
void main() {
    // The skin turns away at the outline, and the square of how far grows evenly from there: that is how much of the pixel
    // is covered, with no multisampling.
    float d = rim * abs(rim);
    float cut = clamp(d / max(length(vec2(dFdx(d), dFdy(d))), 1e-5), 0.0, 1.0);
    if (flatc.a > 0.0) { o = vec4(flatc.rgb, 1.0) * flatc.a * cut; return; }
    vec3 N = normalize(n);
    if (N.z < 0.0) N.z = -N.z;
    vec3 r = vec3(2.0 * N.z * N.x, -2.0 * N.z * N.y, 2.0 * N.z * N.z - 1.0);
    r = vec3(r.x, r.y * 0.9 - r.z * 0.436, r.z * 0.9 + r.y * 0.436);
    vec3 s = textureLod(env, vec2(atan(r.x, r.z) / 6.28318 + turn, acos(clamp(r.y, -1.0, 1.0)) / 3.14159), 0.0).rgb;
    float t = dot(s, vec3(0.3, 0.5, 0.2));
    vec3 c = mix(A, B, clamp(t / 0.52, 0.0, 1.0)) + (C - B) * pow(clamp((t - 0.55) / 0.45, 0.0, 1.0), 1.4) + (s - t) * 0.28;
    float e = pow(1.0 - N.z, 3.0);
    o = vec4(clamp(mix(c, B, 0.4 * e), 0.0, 1.0), 1.0) * cut * flatc.r;
}
"#;

const AIR_HEAD: &str = r#"
precision highp float;
out vec3 n;
out float rim;
uniform mat3 rot;
uniform vec2 at;
uniform vec2 view;
uniform float sq;
"#;

const AIR_TAIL: &str = r#"
    vec3 p = rot * (q * vec3(1.0 + sq, 1.0 - sq, 1.0));
    n = rot * m;
    rim = (rot * g).z;
    vec2 z = p.xy + at;
    gl_Position = vec4(z.x / view.x * 2.0 - 1.0, 1.0 - z.y / view.y * 2.0, 0.0, 1.0);
}
"#;

const SHAPE_VERT: &str = r#"
in vec3 v;
in vec3 w;
uniform float size;
void main() {
    vec3 q = v * size, m = w, g = w;
"#;

/// A long balloon: its length, two radii and how far it bends, all worked out per corner.
const TUBE_VERT: &str = r#"
in vec2 v;
uniform float L, R0, R1, bend;
void main() {
    float a = v.y, x = (v.x + 1.0) / 1.5 - 1.0, u = sign(x) * (1.0 - pow(1.0 - abs(x), 2.4)), s = L * (u + 1.0) * 0.5;
    float R = mix(R0, R1, (u + 1.0) * 0.5), e = max(0.62 * L / R, 2.0);
    float g0 = sqrt(max(1.0 - pow(abs(u), e), 0.0)), ax = R * e * pow(abs(u), e - 1.0) * sign(u) / L;
    float r = R * g0, l = length(vec2(g0, ax)), cf = g0 / l, sf = ax / l;
    float pk = exp(-s / (R0 * 0.5)) * 0.28 * sin(a * 11.0);
    float K = abs(bend) < 0.001 ? 0.001 : bend, h = K * s / L;
    vec2 c = vec2(sin(h), 1.0 - cos(h)) * L / K, T = vec2(cos(h), sin(h)), Q = vec2(-T.y, T.x);
    vec3 q = vec3(c + Q * r * cos(a), r * sin(a));
    vec3 m = normalize(vec3(Q * cos(a + pk) * cf + T * sf, sin(a + pk) * cf)), g = normalize(vec3(Q * cos(a) * cf + T * sf, sin(a) * cf));
"#;

const AIR_U: [&str; 15] = ["rot", "at", "view", "sq", "A", "B", "C", "env", "turn", "flatc", "size", "L", "R0", "R1", "bend"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Tube,
    Digit(u8),
    Logo,
    Moon,
    Party,
}

/// One balloon as it is this frame, in the page's points.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub kind: Kind,
    pub at: Pos2,
    /// Size; a tube has its length, two radii and bend instead.
    pub size: f32,
    pub tube: [f32; 4],
    pub rot: [f32; 9],
    pub squash: f32,
    pub foil: [Color32; 3],
    /// How far its shadow falls.
    pub drop: f32,
}

type Mesh = (glow::VertexArray, i32);

#[derive(Clone)]
struct Air {
    shape: crate::glass::Prog,
    tube: crate::glass::Prog,
    env: glow::Texture,
    long: Mesh,
    made: Arc<std::sync::Mutex<Vec<(Kind, Mesh)>>>,
}

unsafe fn upload(gl: &glow::Context, prog: glow::Program, v: &[f32], ix: &[u16], parts: &[(&str, i32)]) -> Result<Mesh, String> {
    let vao = gl.create_vertex_array()?;
    gl.bind_vertex_array(Some(vao));
    for (kind, bytes) in [(glow::ARRAY_BUFFER, bytemuck::cast_slice(v)), (glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(ix))] {
        gl.bind_buffer(kind, Some(gl.create_buffer()?));
        gl.buffer_data_u8_slice(kind, bytes, glow::STATIC_DRAW);
    }
    let stride = parts.iter().map(|p| p.1).sum::<i32>() * 4;
    let mut from = 0;
    for &(name, n) in parts {
        let loc = gl.get_attrib_location(prog, name).ok_or(name)?;
        gl.enable_vertex_attrib_array(loc);
        gl.vertex_attrib_pointer_f32(loc, n, glow::FLOAT, false, stride, from);
        from += n * 4;
    }
    gl.bind_vertex_array(None);
    Ok((vao, ix.len() as i32))
}

unsafe fn air_build(gl: &glow::Context) -> Result<Air, String> {
    let [shape, tube] = [SHAPE_VERT, TUBE_VERT].map(|v| crate::glass::build_with(gl, &format!("{AIR_HEAD}{v}{AIR_TAIL}"), AIR_FRAG, &AIR_U));
    let (shape, tube) = (shape?, tube?);
    let sky = image::load_from_memory(include_bytes!("../../assets/wrapped/sky.jpg")).map_err(|e| e.to_string())?.to_rgba8();
    let env = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(env));
    let data = glow::PixelUnpackData::Slice(Some(sky.as_raw()));
    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, sky.width() as i32, sky.height() as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, data);
    for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::REPEAT), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
    }
    let (v, ix) = tube_mesh();
    let long = upload(gl, tube.0, &v, &ix, &[("v", 2)])?;
    Ok(Air { shape, tube, env, long, made: Arc::default() })
}

fn tube_mesh() -> (Vec<f32>, Vec<u16>) {
    const S: u16 = 36;
    // Closer together towards the round ends.
    let rows = (0..=12).map(|i| i as f32 / 12. - 1.).chain((1..=40).map(|i| i as f32 / 40.)).chain((1..=12).map(|i| 1. + i as f32 / 12.));
    let (mut v, mut ix) = (vec![], vec![]);
    for (i, r) in rows.enumerate() {
        for j in 0..=S {
            v.extend([r, j as f32 / S as f32 * std::f32::consts::TAU]);
            if i > 0 && j > 0 {
                let a = i as u16 * (S + 1) + j;
                ix.extend([a, a - 1, a - S - 1, a - 1, a - S - 2, a - S - 1]);
            }
        }
    }
    (v, ix)
}

/// Draws the balloons, shadows first, over everything painted so far.
pub(crate) fn balloons(p: &Painter, v: &View, looks: Vec<Look>) {
    if looks.is_empty() {
        return;
    }
    let (air, v, alpha) = (cached::<Air>(p.ctx(), "wrapped-air"), *v, p.opacity());
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let gl = gp.gl();
        let Some(air) = air.get_or_init(|| unsafe { air_build(gl) }.map_err(|e| eprintln!("wrapped balloons: {e}")).ok()) else { return };
        let at = place(&info);
        // egui's rect is the whole page here, whatever part of it shows.
        let rgb = |c: Color32| c.to_array().map(|v| v as f32 / 255.);
        unsafe {
            gl.viewport(at[0], at[1], at[2], at[3]);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            // No depth buffer in egui's window: the far side is culled, and the balloons go back to front.
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::BACK);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(air.env));
            for shade in [true, false] {
                for b in &looks {
                    let long = b.kind == Kind::Tube;
                    let (program, _, u) = if long { &air.tube } else { &air.shape };
                    let Some((vao, n)) = (if long { Some(air.long) } else { mesh_of(gl, air, b.kind) }) else { continue };
                    gl.front_face(glow::CW);
                    gl.use_program(Some(*program));
                    gl.bind_vertex_array(Some(vao));
                    let off = if shade { egui::vec2(0.7, 1.) * b.drop } else { Vec2::ZERO };
                    gl.uniform_matrix_3_f32_slice(u[0].as_ref(), false, &b.rot);
                    gl.uniform_2_f32(u[1].as_ref(), b.at.x + off.x, b.at.y + off.y);
                    gl.uniform_2_f32(u[2].as_ref(), v.w, v.h);
                    gl.uniform_1_f32(u[3].as_ref(), b.squash);
                    for (i, c) in b.foil.iter().enumerate() {
                        let [r, g, b, _] = rgb(*c);
                        gl.uniform_3_f32(u[4 + i].as_ref(), r, g, b);
                    }
                    gl.uniform_1_i32(u[7].as_ref(), 0);
                    gl.uniform_1_f32(u[8].as_ref(), 0.74 + (b.at.x / v.w - 0.5) * 0.06);
                    let f = if shade { [0.05, 0., 0.1, 0.23 * alpha] } else { [alpha, 0., 0., 0.] };
                    gl.uniform_4_f32(u[9].as_ref(), f[0], f[1], f[2], f[3]);
                    gl.uniform_1_f32(u[10].as_ref(), b.size);
                    for (i, x) in b.tube.iter().enumerate() {
                        gl.uniform_1_f32(u[11 + i].as_ref(), *x);
                    }
                    gl.draw_elements(glow::TRIANGLES, n, glow::UNSIGNED_SHORT, 0);
                }
            }
            gl.disable(glow::CULL_FACE);
            gl.front_face(glow::CCW);
            gl.bind_vertex_array(None);
        }
    });
    p.add(egui::PaintCallback { rect: v.rect(), callback: Arc::new(cb) });
}

unsafe fn mesh_of(gl: &glow::Context, air: &Air, kind: Kind) -> Option<Mesh> {
    let mut made = air.made.lock().unwrap();
    if let Some(m) = made.iter().find(|m| m.0 == kind) {
        return Some(m.1);
    }
    let (v, ix) = inflated(kind);
    let m = upload(gl, air.shape.0, v, ix, &[("v", 3), ("w", 3)]).map_err(|e| eprintln!("wrapped balloon: {e}")).ok()?;
    made.push((kind, m));
    Some(m)
}

type Solid = (Vec<f32>, Vec<u16>);

/// Worked out once for the run of the app: a page on its way in has no time for it.
fn inflated(kind: Kind) -> &'static Solid {
    static ALL: [OnceLock<Solid>; 13] = [const { OnceLock::new() }; 13];
    let i = match kind {
        Kind::Digit(d) => d as usize % 10,
        Kind::Logo => 10,
        Kind::Moon => 11,
        Kind::Party | Kind::Tube => 12,
    };
    ALL[i].get_or_init(|| {
        // How finely it is cut, how far it swells, and where that stops.
        let how = match kind {
            Kind::Digit(_) => [128., 1.7, 0.],
            Kind::Logo => [200., 1.5, 130.],
            Kind::Moon => [112., 1.7, 0.],
            Kind::Party | Kind::Tube => [112., 1.9, 0.],
        };
        inflate(&outline(kind), how)
    })
}

/// Blows up every shape on a thread, ahead of the first page that needs one.
pub(crate) fn warm(kinds: Vec<Kind>) {
    std::thread::spawn(move || kinds.into_iter().filter(|k| *k != Kind::Tube).for_each(|k| {
        inflated(k);
    }));
}

/// A balloon's outline as an SVG, 200 by 200.
fn outline(kind: Kind) -> String {
    let shape = match kind {
        Kind::Digit(d) => digit(d),
        Kind::Logo => format!(
            r#"<path transform="scale(.78125) translate(128 128) scale(1.0522) translate(-136 -151.09)" d="{}"/>"#,
            include_str!("../../assets/wrapped/logo.path")
        ),
        Kind::Moon => r#"<path d="M118 18A84 84 0 1 0 181 124A66 66 0 0 1 118 18Z"/>"#.into(),
        Kind::Party | Kind::Tube => {
            r#"<path d="M100 12C146 12 168 48 168 82C168 124 128 158 108 170L118 186H82L92 170C72 158 32 124 32 82C32 48 54 12 100 12Z"/>"#.into()
        }
    };
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">{shape}</svg>"#)
}

/// A digit in the app's own type at its heaviest, 205 units tall, in the middle of the box.
fn digit(d: u8) -> String {
    use skrifa::{instance::Size, outline::DrawSettings, outline::OutlinePen, FontRef, MetadataProvider};
    use std::fmt::Write;
    struct Pen(String, [f32; 4]);
    impl Pen {
        fn to(&mut self, c: char, at: &[f32]) {
            self.0.push(c);
            for p in at.chunks(2) {
                let _ = write!(self.0, "{} {} ", p[0], -p[1]);
            }
            let (x, y) = (at[at.len() - 2], -at[at.len() - 1]);
            let b = self.1;
            self.1 = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) { self.to('M', &[x, y]) }
        fn line_to(&mut self, x: f32, y: f32) { self.to('L', &[x, y]) }
        fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.to('Q', &[a, b, x, y]) }
        fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.to('C', &[a, b, c, d, x, y]) }
        fn close(&mut self) { self.0.push('Z') }
    }
    let mut pen = Pen(String::new(), [f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
    if let Ok(f) = FontRef::new(include_bytes!("../../assets/fonts/AlloVariable-Round60.ttf")) {
        let at = f.axes().location([("wght", 900.)]);
        let glyph = f.charmap().map(u32::from(b'0' + d % 10)).and_then(|g| f.outline_glyphs().get(g));
        if let Some(g) = glyph {
            let _ = g.draw(DrawSettings::unhinted(Size::new(205.), &at), &mut pen);
        }
    }
    let [l, t, r, b] = pen.1;
    format!(r#"<path transform="translate({} {})" d="{}"/>"#, 100. - (l + r) / 2., 100. - (t + b) / 2., pen.0)
}

/// Turns an outline into a balloon: the height a soap film would take inside it, mirrored for the back. `flat` holds the
/// middle down to about that height, for a slim one.
fn inflate(svg: &str, [side, puff, flat]: [f32; 3]) -> Solid {
    use resvg::{tiny_skia, usvg};
    const Q: usize = 4;
    let wide = side as usize;
    let mut pix = tiny_skia::Pixmap::new((wide * Q) as u32, (wide * Q) as u32).expect("a fixed size");
    if let Ok(tree) = usvg::Tree::from_str(svg, &usvg::Options::default()) {
        let k = (wide * Q) as f32 / 200.;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pix.as_mut());
    }
    let d = pix.data();
    let blur = |mut f: Vec<f32>, n: usize| {
        for _ in 0..n {
            let mut g = f.clone();
            for j in 1..wide - 1 {
                for i in 1..wide - 1 {
                    g[j * wide + i] = (j - 1..=j + 1).flat_map(|y| f[y * wide + i - 1..=y * wide + i + 1].iter()).sum::<f32>() / 9.;
                }
            }
            f = g;
        }
        f
    };
    let cell = |k: usize| (0..Q * Q).map(|s| d[((k / wide * Q + s / Q) * wide * Q + k % wide * Q + s % Q) * 4 + 3] as f32).sum::<f32>() / (Q * Q) as f32 / 255.;
    let a = blur((0..wide * wide).map(cell).collect(), 3);
    let inn: Vec<usize> = (1..wide - 1).flat_map(|j| (1..wide - 1).map(move |i| j * wide + i)).filter(|&k| a[k] > 0.5).collect();
    let mut h = vec![0f32; wide * wide];
    for _ in 0..300 {
        for &k in &inn {
            h[k] += 1.9 * ((h[k - 1] + h[k + 1] + h[k - wide] + h[k + wide] + 1.) / 4. - h[k]);
        }
    }
    if flat > 0. {
        inn.iter().for_each(|&k| h[k] = flat * (1. - (-h[k] / flat).exp()));
    }
    // The cells inside, and the ring just outside pulled in onto the outline itself.
    let (mut id, mut v) = (vec![usize::MAX; wide * wide], vec![]);
    let mut n = [vec![0f32; wide * wide], vec![0f32; wide * wide], vec![0f32; wide * wide]];
    let mut edge: Vec<Option<[f32; 2]>> = vec![None; wide * wide];
    for k in (2..wide - 2).flat_map(|j| (2..wide - 2).map(move |i| j * wide + i)) {
        if a[k] > 0.5 {
            n[0][k] = -(h[k + 1] - h[k - 1]) / 4. * puff;
            n[1][k] = -(h[k + wide] - h[k - wide]) / 4. * puff;
            n[2][k] = h[k].max(0.).sqrt();
        } else if [k + 1, k - 1, k + wide, k - wide, k + wide + 1, k + wide - 1, k + 1 - wide, k - wide - 1].iter().any(|&q| a[q] > 0.5) {
            let (gx, gy) = ((a[k + 1] - a[k - 1]) / 2., (a[k + wide] - a[k - wide]) / 2.);
            let l = gx.hypot(gy) + 1e-6;
            (n[0][k], n[1][k]) = (-gx / l * 3., -gy / l * 3.);
            let by = ((a[k] - 0.5) / l).max(-1.6);
            edge[k] = Some([(k % wide) as f32 - gx / l * by, (k / wide) as f32 - gy / l * by]);
        } else {
            continue;
        }
        id[k] = v.len();
        v.push(k);
    }
    let hz = blur(h, 2);
    let [x, y, z] = n.map(|f| blur(f, 3));
    let mut out = Vec::with_capacity(v.len() * 12);
    for s in [1., -1.] {
        for &k in &v {
            let (q, tall, nz) = match edge[k] {
                Some(q) => (q, 0., 0.),
                None => ([(k % wide) as f32, (k / wide) as f32], (hz[k] * ((a[k] - 0.5) * 2.1).clamp(0., 1.)).max(0.).sqrt() * puff, z[k]),
            };
            let l = (x[k] * x[k] + y[k] * y[k] + nz * nz).sqrt() + 1e-6;
            let w = side;
            out.extend([q[0] / w - 0.5, q[1] / w - 0.5, s * tall / w, x[k] / l, y[k] / l, s * nz / l]);
        }
    }
    let (back, mut ix) = (v.len(), vec![]);
    for k in (2..wide - 3).flat_map(|j| (2..wide - 3).map(move |i| j * wide + i)) {
        let q = [k, k + 1, k + wide, k + wide + 1];
        for t in [[q[0], q[1], q[2]], [q[1], q[3], q[2]]] {
            if t.iter().any(|&c| id[c] == usize::MAX) || t.iter().all(|&c| edge[c].is_some()) {
                continue;
            }
            let b = t.map(|c| id[c]);
            ix.extend([b[0], b[1], b[2], b[0] + back, b[2] + back, b[1] + back].map(|i| i as u16));
        }
    }
    (out, ix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_balloon_has_a_skin() {
        for kind in (0..10).map(Kind::Digit).chain([Kind::Logo, Kind::Moon, Kind::Party]) {
            let (v, ix) = inflated(kind);
            assert!(ix.len() > 3000 && v.len() / 6 < u16::MAX as usize, "{kind:?}: {} corners, {} triangles", v.len() / 6, ix.len() / 3);
            let tall = v.chunks(6).map(|c| c[2]).fold(0., f32::max);
            assert!((0.05..0.4).contains(&tall), "{kind:?} is {tall} tall");
            let [l, r] = [f32::min, f32::max].map(|f| v.chunks(6).map(|c| c[0]).reduce(f).unwrap());
            assert!((l + r).abs() < 0.12, "{kind:?} sits at {l}..{r}");
        }
    }
}
