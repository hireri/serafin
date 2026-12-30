//! Whole-frame fixups, run once after everything has been painted.

use eframe::egui::{self, emath::TSTransform, pos2, vec2, Color32, LayerId, Mesh, Order, Painter, Rect, Shape};
use eframe::emath::GuiRounding as _;
use egui_glow::{self, glow, glow::HasContext as _};
use eframe::epaint::Vertex;
use std::mem::offset_of;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

/// epaint drops the doubled vertex of a fully round rect only within an epsilon smaller than the float error at x≈1000,
/// which leaves faint chevrons in translucent round buttons. On a 1/64 grid the subtraction is exact.
///
/// With window opacity on, the same walk turns surface fills into background (see [`see_through`]).
pub fn snap_rounds(ctx: &egui::Context) {
    let ppp = ctx.pixels_per_point();
    let mut layers: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
    layers.push(LayerId::background());
    let see_active = alpha() < 1.;
    let layers: Vec<(LayerId, Option<TSTransform>)> = layers
        .into_iter()
        .map(|id| (id, if see_active { ctx.layer_transform_to_global(id) } else { None }))
        .collect();
    // Everything that needs the context is fetched here: `graphics_mut` holds its lock.
    let see = see_active.then(|| (mesh_cache(ctx), ctx.viewport_rect(), SOLID.lock().unwrap().clone(), alpha()));
    let mut tess = see_active.then(|| egui::epaint::Tessellator::new(ppp, Default::default(), [1, 1], Vec::new()));
    let snap = |v: f32| (v * 64.).round() / 64.;
    ctx.graphics_mut(|g| {
        for (id, to_global) in layers {
            let Some(list) = g.get_mut(id) else { continue };
            // The solid areas are part of the page's own layer; popups over them are see-through like anywhere else.
            let on_page = id.order == Order::Background;
            let count = list.next_idx().0;
            let Some((prog, screen, solid, a)) = &see else {
                for i in 0..count {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |c| {
                        each_shape(&mut c.shape, &mut |shape| snap_rect(shape, ppp, &snap));
                    });
                }
                continue;
            };
            let tess = tess.as_mut().unwrap();
            let layer_solid: &[Rect] = if on_page { solid } else { &[] };
            let mut pending: Option<(egui::layers::ShapeIdx, Rect, Rect, Mesh)> = None;
            let flush = |list: &mut egui::layers::PaintList, pending: &mut Option<(egui::layers::ShapeIdx, Rect, Rect, Mesh)>| {
                if let Some((idx, _raw_clip, clip, mesh)) = pending.take() {
                    if !mesh.is_empty() {
                        list.mutate_shape(idx, |c| {
                            c.shape = mesh_shape(prog.clone(), clip, mesh, *a, true);
                        });
                    }
                }
            };
            for i in 0..count {
                let idx = egui::layers::ShapeIdx(i);
                let mut need_flush_first = false;
                let mut started_new: Option<(Rect, Rect, Mesh)> = None;
                let mut is_vec = false;
                list.mutate_shape(idx, |c| {
                    let raw_clip = c.clip_rect;
                    let clip = raw_clip.intersect(*screen);
                    match &mut c.shape {
                        Shape::Vec(_) => {
                            need_flush_first = true;
                            is_vec = true;
                        }
                        Shape::Noop => {}
                        shape => {
                            snap_rect(shape, ppp, &snap);
                            let mut try_batch = false;
                            if let Some((_, p_raw, _, ref mut p_mesh)) = pending {
                                if p_raw == raw_clip {
                                    if see_through_into(shape, clip, to_global, layer_solid, tess, p_mesh) {
                                        return;
                                    }
                                    need_flush_first = true;
                                } else {
                                    need_flush_first = true;
                                    try_batch = true;
                                }
                            } else {
                                try_batch = true;
                            }
                            if try_batch {
                                let mut m = Mesh::default();
                                if see_through_into(shape, clip, to_global, layer_solid, tess, &mut m) {
                                    started_new = Some((raw_clip, clip, m));
                                }
                            }
                        }
                    }
                });
                if need_flush_first {
                    flush(list, &mut pending);
                }
                if let Some((raw_clip, clip, m)) = started_new {
                    pending = Some((idx, raw_clip, clip, m));
                }
                if is_vec {
                    list.mutate_shape(idx, |c| {
                        let clip = c.clip_rect.intersect(*screen);
                        snap_and_batch_vec(&mut c.shape, clip, to_global, layer_solid, prog, *a, ppp, &snap, tess);
                    });
                }
            }
            flush(list, &mut pending);
        }
    });
}

fn snap_rect(shape: &mut Shape, ppp: f32, snap: &impl Fn(f32) -> f32) {
    if let Shape::Rect(s) = shape {
        let cr = s.corner_radius;
        let r = cr.nw.max(cr.ne).max(cr.sw).max(cr.se);
        if r != 0 && f32::from(r) * 2. + 0.5 >= s.rect.size().min_elem() {
            // The tessellator's own pixel rounding would undo the snap at a fractional scale, so do it first.
            if s.round_to_pixels != Some(false) {
                s.rect = s.rect.round_to_pixels(ppp);
                s.round_to_pixels = Some(false);
            }
            // Size is snapped rather than `max`, so a circle stays exactly as wide as it is tall.
            let (min, size) = (s.rect.min, s.rect.size());
            s.rect = Rect::from_min_size(pos2(snap(min.x), snap(min.y)), vec2(snap(size.x), snap(size.y)));
        }
    }
}

fn snap_and_batch_vec(
    shape: &mut Shape,
    clip: Rect,
    to_global: Option<TSTransform>,
    solid: &[Rect],
    prog: &MeshCache,
    a: f32,
    ppp: f32,
    snap: &impl Fn(f32) -> f32,
    tess: &mut egui::epaint::Tessellator,
) {
    let Shape::Vec(v) = shape else { return };
    let mut batch: Option<(usize, Mesh)> = None;
    let flush = |v: &mut Vec<Shape>, batch: &mut Option<(usize, Mesh)>| {
        if let Some((start, mesh)) = batch.take() {
            if !mesh.is_empty() {
                v[start] = mesh_shape(prog.clone(), clip, mesh, a, true);
            }
        }
    };
    for k in 0..v.len() {
        if matches!(v[k], Shape::Vec(_)) {
            flush(v, &mut batch);
            snap_and_batch_vec(&mut v[k], clip, to_global, solid, prog, a, ppp, snap, tess);
            continue;
        }
        if matches!(v[k], Shape::Noop) {
            continue;
        }
        snap_rect(&mut v[k], ppp, snap);
        if let Some((_, ref mut mesh)) = batch {
            if see_through_into(&mut v[k], clip, to_global, solid, tess, mesh) {
                continue;
            }
            flush(v, &mut batch);
        } else {
            let mut m = Mesh::default();
            if see_through_into(&mut v[k], clip, to_global, solid, tess, &mut m) {
                batch = Some((k, m));
            }
        }
    }
    flush(v, &mut batch);
}

fn each_shape(shape: &mut Shape, f: &mut impl FnMut(&mut Shape)) {
    match shape {
        Shape::Vec(v) => v.iter_mut().for_each(|s| each_shape(s, f)),
        s => f(s),
    }
}

/// If `shape` is a surface-coloured rect, line or large circle (small ones are toggle and slider thumbs) not sitting on solid
/// content, tessellates it into `mesh`, replaces `shape` with `Shape::Noop`, and returns `true`.
fn see_through_into(
    shape: &mut Shape,
    clip: Rect,
    to_global: Option<TSTransform>,
    solid: &[Rect],
    tess: &mut egui::epaint::Tessellator,
    mesh: &mut Mesh,
) -> bool {
    let rect = match shape {
        Shape::Rect(s) if s.brush.is_none() && s.blur_width == 0. && is_surface(s.fill) => s.rect,
        Shape::Circle(c) if c.radius > 11. && is_surface(c.fill) => Rect::from_center_size(c.center, vec2(c.radius, c.radius) * 2.),
        Shape::LineSegment { points, stroke } if is_surface(stroke.color) => Rect::from_two_pos(points[0], points[1]),
        _ => return false,
    };
    // Judged by what shows of it: a card scrolled half out of the player has its centre outside.
    let centre = to_global.map_or(rect, |t| t * rect).intersect(clip).center();
    if !clip.is_positive() || solid.iter().any(|r| r.contains(centre)) {
        return false;
    }
    let start = mesh.vertices.len();
    tess.tessellate_shape(std::mem::replace(shape, Shape::Noop), mesh);
    // A layer's transform moves a callback's rect, not the vertices inside it.
    if let Some(t) = to_global {
        mesh.vertices[start..].iter_mut().for_each(|v| v.pos = t * v.pos);
    }
    true
}

// Window opacity: colours are painted as if the window were opaque (liquid glass samples them), while the framebuffer's
// alpha records what is background (the setting) and what is content (1). `window_alpha` premultiplies by it at the end.

static ALPHA: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
static SURFACES: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// This frame's solid areas; glass inside one must not turn see-through.
static SOLID: Mutex<Vec<Rect>> = Mutex::new(Vec::new());

/// Sets this frame's window opacity and the theme's four surface colours.
pub fn begin(alpha: f32, surfaces: [Color32; 4]) {
    ALPHA.store(alpha.clamp(0., 1.).to_bits(), Relaxed);
    for (slot, c) in SURFACES.iter().zip(surfaces) {
        slot.store(u32::from_le_bytes(c.to_array()), Relaxed);
    }
    SOLID.lock().unwrap().clear();
}

/// Notes that `rect` holds solid content, without painting anything.
pub fn note_solid(rect: Rect) {
    SOLID.lock().unwrap().push(rect);
}

pub fn alpha() -> f32 {
    f32::from_bits(ALPHA.load(Relaxed))
}

/// A theme surface or a blend of them, at any opacity. Translucent black is a scrim, and a faint wash is left alone.
fn surface(c: Color32, surfaces: [Color32; 4]) -> bool {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    a >= 10
        && (a == 255 || [r, g, b] != [0; 3])
        && [r, g, b].into_iter().enumerate().all(|(i, v)| {
            let of = surfaces.map(|s| s[i]);
            v >= of.into_iter().min().unwrap_or(0).saturating_sub(2) && v <= of.into_iter().max().unwrap_or(0).saturating_add(2)
        })
}

fn is_surface(c: Color32) -> bool {
    surface(c, std::array::from_fn(|i| {
        let [r, g, b, a] = SURFACES[i].load(Relaxed).to_le_bytes();
        Color32::from_rgba_premultiplied(r, g, b, a)
    }))
}

/// Turns `rect` into background: its alpha becomes the window opacity, its colour is untouched.
pub fn mark_background(painter: &Painter, rect: Rect) -> Shape {
    let a = alpha();
    let cb = egui_glow::CallbackFn::new(move |_info, gp| unsafe {
        // egui has set the scissor from the clip rect, and restores the colour mask itself afterwards.
        let gl = gp.gl();
        gl.color_mask(false, false, false, true);
        gl.clear_color(0., 0., 0., a);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.color_mask(true, true, true, true);
    });
    egui::PaintCallback { rect: rect.intersect(painter.clip_rect()), callback: Arc::new(cb) }.into()
}

/// An untextured mesh painted in (shades of) `color`. A surface colour stays see-through, so masking something with it
/// turns it back into background.
pub fn paint_bg(painter: &Painter, mesh: Mesh, color: Color32) {
    if alpha() < 1. && is_surface(color) {
        draw(painter, mesh, alpha(), true);
    } else {
        painter.add(mesh);
    }
}

/// Marks a shape as solid content without painting it.
pub fn solid(painter: &Painter, mesh: Mesh) {
    if alpha() < 1. {
        note_solid(mesh.calc_bounds());
        draw(painter, mesh, 1., false);
    }
}

const MESH_VERT: &str = "uniform vec2 u_screen;\nin vec2 a_pos;\nin vec4 a_col;\nout vec4 v_col;\nvoid main() { v_col = a_col; gl_Position = vec4(2.0 * a_pos.x / u_screen.x - 1.0, 1.0 - 2.0 * a_pos.y / u_screen.y, 0.0, 1.0); }\n";
const MESH_FRAG: &str = "precision mediump float;\nin vec4 v_col;\nout vec4 o;\nvoid main() { o = v_col; }\n";

/// Held by the context, like the glass programs: a reopened window has a new GL context.
fn cached<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, id: &str) -> Arc<OnceLock<Option<T>>> {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Arc<OnceLock<Option<T>>>>(egui::Id::unique(id), Default::default).clone())
}

unsafe fn mesh_prog(gl: &glow::Context) -> Result<(crate::glass::Prog, glow::Buffer, glow::Buffer), String> {
    let prog = crate::glass::build_with(gl, MESH_VERT, MESH_FRAG, &["u_screen"])?;
    let (vbo, ibo) = (gl.create_buffer()?, gl.create_buffer()?);
    gl.bind_vertex_array(Some(prog.1));
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
    let stride = std::mem::size_of::<Vertex>() as i32;
    for (name, n, ty, normalized, offset) in
        [("a_pos", 2, glow::FLOAT, false, offset_of!(Vertex, pos)), ("a_col", 4, glow::UNSIGNED_BYTE, true, offset_of!(Vertex, color))]
    {
        let loc = gl.get_attrib_location(prog.0, name).ok_or(name)?;
        gl.enable_vertex_attrib_array(loc);
        gl.vertex_attrib_pointer_f32(loc, n, ty, normalized, stride, offset as i32);
    }
    gl.bind_vertex_array(None);
    Ok((prog, vbo, ibo))
}

type MeshCache = Arc<OnceLock<Option<(crate::glass::Prog, glow::Buffer, glow::Buffer)>>>;

fn mesh_cache(ctx: &egui::Context) -> MeshCache {
    cached(ctx, "mesh-alpha-gl")
}

/// Draws `mesh` with coverage blending alpha towards `alpha`; `colour` off writes the alpha channel only.
fn draw(painter: &Painter, mesh: Mesh, alpha: f32, colour: bool) {
    painter.add(mesh_shape(mesh_cache(painter.ctx()), painter.clip_rect(), mesh, alpha, colour));
}

fn mesh_shape(prog: MeshCache, clip: Rect, mesh: Mesh, alpha: f32, colour: bool) -> Shape {
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let gl = gp.gl();
        let Some(((program, vao, u), vbo, ibo)) =
            prog.get_or_init(|| unsafe { mesh_prog(gl) }.map_err(|e| eprintln!("mesh alpha shader: {e}")).ok())
        else {
            return;
        };
        let [w, h] = info.screen_size_px;
        // Sound: `Vertex` is repr(C) plain data, and the indices are u32.
        let (v, i) = (bytemuck::cast_slice(&mesh.vertices), bytemuck::cast_slice(&mesh.indices));
        unsafe {
            gl.viewport(0, 0, w as i32, h as i32);
            gl.use_program(Some(*program));
            gl.uniform_2_f32(u[0].as_ref(), w as f32 / info.pixels_per_point, h as f32 / info.pixels_per_point);
            gl.bind_vertex_array(Some(*vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(*vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v, glow::STREAM_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(*ibo));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i, glow::STREAM_DRAW);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::CONSTANT_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.blend_color(0., 0., 0., alpha);
            gl.color_mask(colour, colour, colour, true);
            gl.draw_elements(glow::TRIANGLES, mesh.indices.len() as i32, glow::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
        }
    });
    egui::PaintCallback { rect: clip, callback: Arc::new(cb) }.into()
}

const FRAG: &str = "precision mediump float;\nout vec4 o;\nvoid main() { o = vec4(0.0); }\n";

/// Over everything else.
pub fn top_layer() -> LayerId {
    LayerId::new(Order::Debug, egui::Id::unique("window-alpha"))
}

/// The last pass of window opacity: premultiplies the finished frame's colour by its alpha channel.
pub fn window_alpha(ctx: &egui::Context) {
    if alpha() >= 1. {
        return;
    }
    let prog = cached::<crate::glass::Prog>(ctx, "window-alpha-gl");
    let cb = egui_glow::CallbackFn::new(move |_info, gp| {
        let gl = gp.gl();
        let Some((program, vao, _)) =
            prog.get_or_init(|| crate::glass::build(gl, FRAG, &[]).map_err(|e| eprintln!("window alpha shader: {e}")).ok())
        else {
            return;
        };
        // egui_glow sets its own program, VAO and blend state again after a callback.
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ZERO, glow::DST_ALPHA, glow::ZERO, glow::ONE);
            gl.use_program(Some(*program));
            gl.bind_vertex_array(Some(*vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    });
    let rect = ctx.viewport_rect();
    let mut painter = ctx.layer_painter(top_layer());
    painter.set_clip_rect(rect);
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many round buttons, at the odd positions a page gives them, keep a doubled vertex.
    fn doubled(snap: bool) -> usize {
        (0..200)
            .filter(|i| {
                let ctx = egui::Context::default();
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let r = egui::Rect::from_center_size(pos2(900. + *i as f32 * 1.137, 77.3), vec2(32., 32.));
                    let mut s = egui::epaint::RectShape::filled(r, egui::CornerRadius::same(16), egui::Color32::from_white_alpha(20));
                    s.round_to_pixels = Some(false);
                    ui.ctx().layer_painter(LayerId::background()).add(s);
                    if snap {
                        snap_rounds(ui.ctx());
                    }
                });
                out.textures_delta.clear();
                let mut opts = egui::epaint::TessellationOptions::default();
                opts.feathering = false;
                let mut m = egui::Mesh::default();
                let mut tess = egui::epaint::Tessellator::new(1., opts, [1, 1], vec![]);
                for c in out.shapes {
                    tess.tessellate_shape(c.shape, &mut m);
                }
                assert!(m.vertices.len() > 8);
                let v = &m.vertices;
                (0..v.len()).any(|a| v[a].pos.distance(v[(a + 1) % v.len()].pos) < 0.01)
            })
            .count()
    }

    #[test]
    fn only_theme_surfaces_turn_see_through() {
        let t = crate::theme::Theme::idle(true);
        let s = [t.s0, t.s1, t.s2, t.s3];
        for c in [t.s0, t.s1, t.s2, t.s3, t.s2.lerp_to_gamma(t.s3, 0.4), t.s2.gamma_multiply(0.5)] {
            assert!(surface(c, s), "{c:?}");
        }
        for c in [t.ax, t.tx, Color32::WHITE, Color32::from_black_alpha(120), Color32::TRANSPARENT] {
            assert!(!surface(c, s), "{c:?}");
        }
    }

    #[test]
    fn round_buttons_have_no_doubled_vertices() {
        assert!(doubled(false) > 0, "epaint handles this itself now: snap_rounds can go");
        assert_eq!(doubled(true), 0);
    }
}
