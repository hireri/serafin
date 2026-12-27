//! A page sliding over another gets the phone screen's own rounded corners. Pages are clipped by rectangles only and hold
//! textures and GL callbacks, so the corners are cut afterwards: [`save`] copies what is under the page's four corners,
//! [`restore`] paints it back outside the arcs.

use super::layout;
use eframe::egui::{self, Rect};
use egui_glow::{self, glow, glow::HasContext};
use std::sync::{Arc, Mutex};

const FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform sampler2D u_tex;
uniform vec2 u_origin;
uniform vec2 u_centre;
uniform ivec2 u_at;
uniform float u_r;
uniform float u_pass;
void main() {
    vec2 p = gl_FragCoord.xy - u_origin;
    float a = clamp(distance(p, u_centre) - u_r + 0.5, 0.0, 1.0);
    if (a <= 0.0) discard;
    o = u_pass < 0.5 ? vec4(a) : texelFetch(u_tex, u_at + ivec2(p), 0) * a;
}
"#;

#[derive(Default)]
struct Gl {
    prog: Option<crate::glass::Prog>,
    /// Per slot: the texture and the side of one corner square in it.
    tex: Vec<Option<(glow::Texture, i32)>>,
    #[cfg(target_os = "ios")]
    fbo: Option<glow::Framebuffer>,
}

/// Held by the context, like the glass programs: a reopened window has a new GL context.
fn shared(ctx: &egui::Context) -> Arc<Mutex<Gl>> {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Arc<Mutex<Gl>>>(egui::Id::unique("corners-gl"), Default::default).clone())
}

/// The bottom-left pixel (GL's, y up) of each `side`-sized corner square of `rect`.
fn blocks(rect: Rect, ppp: f32, screen_h: i32, side: i32) -> [[i32; 2]; 4] {
    let px = |v: f32| (v * ppp).round() as i32;
    let (x0, x1) = (px(rect.min.x), px(rect.max.x) - side);
    let (y0, y1) = (screen_h - px(rect.max.y), screen_h - px(rect.min.y) - side);
    [[x0, y0], [x1, y0], [x0, y1], [x1, y1]]
}

/// The part of a corner square that is on the screen, as `[x, y, w, h]`: the page reaches partly off it while sliding.
fn on_screen([x, y]: [i32; 2], side: i32, [sw, sh]: [i32; 2]) -> Option<[i32; 4]> {
    let (x0, y0) = (x.max(0), y.max(0));
    let (w, h) = ((x + side).min(sw) - x0, (y + side).min(sh) - y0);
    (w > 0 && h > 0).then_some([x0, y0, w, h])
}

fn add(p: &egui::Painter, f: impl Fn(egui::PaintCallbackInfo, &egui_glow::Painter) + Send + Sync + 'static) {
    let rect = p.clip_rect().intersect(p.ctx().content_rect());
    p.add(egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(f)) });
}

/// Call before painting a moving page at `rect`. `p` is clipped to the whole screen. Returns the texture slot for [`restore`].
pub fn save(p: &egui::Painter, rect: Rect) -> Option<usize> {
    let ctx = p.ctx();
    let radius = layout::corner(ctx);
    if radius <= 0. || !rect.is_positive() {
        return None;
    }
    // Each use in a frame has its own texture.
    let pass = ctx.cumulative_pass_nr();
    let slot = ctx.data_mut(|d| {
        let c = d.get_temp_mut_or_insert_with::<(u64, usize)>(egui::Id::unique("corners-slot"), || (pass, 0));
        if c.0 != pass {
            *c = (pass, 0);
        }
        c.1 += 1;
        c.1 - 1
    });
    let sh = shared(ctx);
    add(p, move |info, gp| {
        let mut st = sh.lock().unwrap();
        let gl = gp.gl();
        let screen = info.screen_size_px.map(|v| v as i32);
        let side = (radius * info.pixels_per_point).ceil() as i32;
        if st.tex.len() <= slot {
            st.tex.resize(slot + 1, None);
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            if st.tex[slot].is_none_or(|(_, s)| s != side) {
                if let Some((t, _)) = st.tex[slot].take() {
                    gl.delete_texture(t);
                }
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                let none = glow::PixelUnpackData::Slice(None);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 2 * side, 2 * side, 0, glow::RGBA, glow::UNSIGNED_BYTE, none);
                for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                st.tex[slot] = Some((t, side));
            }
            gl.bind_texture(glow::TEXTURE_2D, st.tex[slot].map(|t| t.0));
            let boxes: Vec<_> = blocks(rect, info.pixels_per_point, screen[1], side).into_iter().enumerate().filter_map(|(i, at)| {
                let b @ [x, y, ..] = on_screen(at, side, screen)?;
                Some((b, [(i as i32 & 1) * side + x - at[0], (i as i32 >> 1) * side + y - at[1]]))
            }).collect();
            // See `glass::capture`.
            #[cfg(target_os = "ios")]
            if let Some((tex, _)) = st.tex[slot] {
                if st.fbo.is_none() {
                    st.fbo = gl.create_framebuffer().ok();
                }
                crate::glass::blit_screen(gl, st.fbo, tex, &boxes);
            }
            #[cfg(not(target_os = "ios"))]
            for ([x, y, w, h], [tx, ty]) in boxes {
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, tx, ty, x, y, w, h);
            }
        }
    });
    Some(slot)
}

/// Call after painting the page, with the same `rect` and what [`save`] returned.
pub fn restore(p: &egui::Painter, rect: Rect, slot: Option<usize>) {
    let Some(slot) = slot else { return };
    let radius = layout::corner(p.ctx());
    let sh = shared(p.ctx());
    add(p, move |info, gp| {
        let mut st = sh.lock().unwrap();
        let gl = gp.gl();
        if st.prog.is_none() {
            st.prog = crate::glass::build(gl, FRAG, &["u_tex", "u_origin", "u_centre", "u_at", "u_r", "u_pass"]).map_err(|e| eprintln!("corner shader: {e}")).ok();
        }
        let r = radius * info.pixels_per_point;
        let side = r.ceil() as i32;
        let (Some((prog, vao, u)), Some(&Some((tex, s)))) = (&st.prog, st.tex.get(slot)) else { return };
        if s != side {
            return;
        }
        // egui_glow sets its own program, VAO, viewport and blend state again after a callback.
        unsafe {
            gl.use_program(Some(*prog));
            gl.bind_vertex_array(Some(*vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(u[0].as_ref(), 0);
            gl.uniform_1_f32(u[4].as_ref(), r);
            gl.enable(glow::BLEND);
            for (i, [x, y]) in blocks(rect, info.pixels_per_point, info.screen_size_px[1] as i32, side).into_iter().enumerate() {
                let (cx, cy) = (i as i32 & 1, i as i32 >> 1);
                let centre = |far: i32| if far == 0 { r } else { side as f32 - r };
                gl.viewport(x, y, side, side);
                gl.uniform_2_f32(u[1].as_ref(), x as f32, y as f32);
                gl.uniform_2_f32(u[2].as_ref(), centre(cx), centre(cy));
                gl.uniform_2_i32(u[3].as_ref(), cx * side, cy * side);
                // Take the page out, then add what was there: a mix of all four channels, so window opacity's alpha survives.
                for (pass, src, dst) in [(0., glow::ZERO, glow::ONE_MINUS_SRC_ALPHA), (1., glow::ONE, glow::ONE)] {
                    gl.uniform_1_f32(u[5].as_ref(), pass);
                    gl.blend_func(src, dst);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            gl.bind_vertex_array(None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    #[test]
    fn corner_squares_clamp_to_the_screen() {
        // A page slid half off a 100x200 screen.
        let b = blocks(Rect::from_min_size(pos2(50., 0.), vec2(100., 200.)), 1., 200, 10);
        assert_eq!(b, [[50, 0], [140, 0], [50, 190], [140, 190]]);
        assert_eq!(on_screen(b[0], 10, [100, 200]), Some([50, 0, 10, 10]));
        assert_eq!(on_screen(b[1], 10, [100, 200]), None);
        assert_eq!(on_screen([-4, 195], 10, [100, 200]), Some([0, 195, 6, 5]));
    }
}
