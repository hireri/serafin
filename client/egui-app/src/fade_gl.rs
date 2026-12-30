//! The fade of a page's content under the desktop's floating glass bars, on the graphics card: what lies beneath the content is
//! copied before the content is drawn, and blended back over it after. On the processor ([`crate::gfx::fade_content`]) it means
//! cutting up everything in the strip each frame, about a quarter of the frame's time; here it is two small copies.
//!
//! Desktop only. Phone GPUs draw in tiles, and reading the frame halfway through makes them store and reload all of it.

use eframe::egui::{self, layers::ShapeIdx, pos2, Rect};
use egui_glow::glow::{self, HasContext as _};
use std::sync::{Arc, Mutex};

const FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform sampler2D u_tex;
uniform vec2 u_at;
uniform vec4 u_ramp;
void main() {
    // How deep the strip is, how strong the fade, where it starts to clear, and whether it hangs from the top.
    vec2 p = gl_FragCoord.xy - u_at;
    float d = (u_ramp.w > 0.5 ? u_ramp.x - p.y : p.y) / u_ramp.x;
    float t = clamp((d - u_ramp.z) / (1.0 - u_ramp.z), 0.0, 1.0);
    float k = u_ramp.y * (1.0 - t * t * (3.0 - 2.0 * t));
    o = vec4(texelFetch(u_tex, ivec2(p), 0).rgb * k, k);
}
"#;

#[derive(Default)]
struct State {
    prog: Option<crate::glass::Prog>,
    failed: bool,
    /// What was beneath the top and the bottom strip, and the size of each texture.
    under: [Option<(glow::Texture, [i32; 2])>; 2],
}

/// Fades the content painted in `area` since the slots `slot` and `slot + 1` were reserved, `depth` points in from the top and
/// the bottom at `strength` (0..=1). False where this can't be done, and nothing was painted.
pub fn strips(ui: &egui::Ui, slot: ShapeIdx, area: Rect, depth: [f32; 2], strength: [f32; 2]) -> bool {
    // The copy brings back colour only, so a see-through window's alpha needs the other way.
    if cfg!(any(target_os = "android", target_os = "ios")) || crate::finish::alpha() < 1. {
        return false;
    }
    let state = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<State>>>(egui::Id::NULL.with("fade-gl")).clone());
    if state.lock().unwrap().failed {
        return false;
    }
    for i in 0..2 {
        if strength[i] <= 0. || depth[i] <= 0. {
            continue;
        }
        let rect = if i == 0 { Rect::from_min_max(area.min, pos2(area.max.x, area.min.y + depth[0])) } else { Rect::from_min_max(pos2(area.min.x, area.max.y - depth[1]), area.max) };
        let (st, how) = (state.clone(), strength[i]);
        let take = egui_glow::CallbackFn::new(move |info, gp| unsafe { copy(&mut st.lock().unwrap(), i, &info, gp.gl()) });
        ui.painter().set(ShapeIdx(slot.0 + i), egui::PaintCallback { rect, callback: Arc::new(take) });
        let st = state.clone();
        let blend = egui_glow::CallbackFn::new(move |info, gp| unsafe { cover(&st.lock().unwrap(), i, how, &info, gp.gl()) });
        ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(blend) });
    }
    true
}

unsafe fn copy(st: &mut State, i: usize, info: &egui::PaintCallbackInfo, gl: &glow::Context) {
    if st.prog.is_none() && !st.failed {
        match crate::glass::build(gl, FRAG, &["u_tex", "u_at", "u_ramp"]) {
            Ok(p) => st.prog = Some(p),
            Err(e) => {
                eprintln!("fade shader: {e}");
                st.failed = true;
            }
        }
    }
    let v = info.viewport_in_pixels();
    if st.failed || v.width_px <= 0 || v.height_px <= 0 {
        return;
    }
    gl.active_texture(glow::TEXTURE0);
    let size = [v.width_px, v.height_px];
    if st.under[i].is_none_or(|(_, s)| s != size) {
        if let Some((t, _)) = st.under[i].take() {
            gl.delete_texture(t);
        }
        let Ok(t) = gl.create_texture() else { return };
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size[0], size[1], 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        st.under[i] = Some((t, size));
    }
    gl.bind_texture(glow::TEXTURE_2D, st.under[i].map(|u| u.0));
    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, v.left_px, v.from_bottom_px, size[0], size[1]);
}

unsafe fn cover(st: &State, i: usize, strength: f32, info: &egui::PaintCallbackInfo, gl: &glow::Context) {
    let (Some((prog, vao, u)), Some((tex, _))) = (&st.prog, st.under[i]) else { return };
    let v = info.viewport_in_pixels();
    gl.use_program(Some(*prog));
    gl.bind_vertex_array(Some(*vao));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.uniform_1_i32(u[0].as_ref(), 0);
    gl.uniform_2_f32(u[1].as_ref(), v.left_px as f32, v.from_bottom_px as f32);
    // The top ramp stays empty for its first fifth, as in `gfx::fade_alpha`.
    gl.uniform_4_f32(u[2].as_ref(), v.height_px as f32, strength, if i == 0 { 0.2 } else { 0. }, if i == 0 { 1. } else { 0. });
    gl.enable(glow::BLEND);
    gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
    gl.draw_arrays(glow::TRIANGLES, 0, 3);
    gl.bind_vertex_array(None);
}
