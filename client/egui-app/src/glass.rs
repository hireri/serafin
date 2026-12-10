//! Backdrop blur for the phone's floating bars: copies what is already drawn under a rounded rect into a texture
//! and paints it back blurred (mip-chain taps), so the page frosts as it scrolls beneath. Tint and border go on top in egui.
//! Without a modern GL shader interface it draws nothing and the bar's plain tint covers.

use eframe::egui::{self, Rect};
use eframe::egui_glow::{self, glow, glow::HasContext};
use std::sync::{Arc, Mutex};

const VERT: &str = r#"
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_px;
uniform vec2 u_origin;
uniform vec2 u_corg;
uniform vec2 u_cpx;
uniform vec2 u_tpx;
uniform float u_r;
uniform float u_a;
uniform float u_ppp;
uniform sampler2D u_tex;
void main() {
    vec2 p = gl_FragCoord.xy - u_origin;
    vec2 q = abs(p - u_px * 0.5) - u_px * 0.5 + u_r;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - u_r;
    float cov = clamp(0.5 - d, 0.0, 1.0);
    // Pixel position in the copied region. The texture may be larger than that region (see `Gl::tex`), so taps are in
    // pixels, divided by the texture's size at the end, and kept short of the region's far edge so the blur never reads the unused padding.
    vec2 base = gl_FragCoord.xy - u_corg;
    vec2 hi = u_cpx - min(vec2(8.0), u_cpx * 0.5);
    // A Gaussian-weighted golden-angle spiral over a lightly pre-blurred mip: many taps hide the mip's blocky bilinear steps.
    float R = max(7.0 * u_ppp, 12.0);
    vec3 c = vec3(0.0);
    float wsum = 0.0;
    for (int i = 0; i < 40; i++) {
        float f = (float(i) + 0.5) / 40.0;
        float r = sqrt(f) * R;
        float a = float(i) * 2.399963;
        float w = exp(-2.0 * f);
        c += textureLod(u_tex, clamp(base + vec2(cos(a), sin(a)) * r, vec2(0.0), hi) / u_tpx, 2.5).rgb * w;
        wsum += w;
    }
    c /= wsum;
    // A touch of saturation reads as glass rather than fog.
    float l = dot(c, vec3(0.299, 0.587, 0.114));
    c = mix(vec3(l), c, 1.25);
    o = vec4(c * cov * u_a, cov * u_a);
}
"#;

const UNIFORMS: [&str; 9] = ["u_px", "u_origin", "u_corg", "u_cpx", "u_tpx", "u_r", "u_a", "u_ppp", "u_tex"];

type Prog = (glow::Program, glow::VertexArray, [Option<glow::UniformLocation>; 9]);

#[derive(Default)]
struct Gl {
    prog: Option<Prog>,
    /// Per-slot texture and its allocated size; bars copy just the part they need into its corner. See `paint` for the slot index.
    tex: Vec<Option<(glow::Texture, [i32; 2])>>,
    failed: bool,
}

type Shared = Arc<Mutex<Gl>>;

fn build(gl: &glow::Context) -> Result<Prog, String> {
    let v = egui_glow::ShaderVersion::get(gl);
    if !v.is_new_shader_interface() {
        return Err("GLSL too old".into());
    }
    let head = format!("{}\n", v.version_declaration());
    unsafe {
        let compile = |kind, src: &str| -> Result<glow::Shader, String> {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, &format!("{head}{src}"));
            gl.compile_shader(s);
            if gl.get_shader_compile_status(s) { Ok(s) } else { Err(gl.get_shader_info_log(s)) }
        };
        let (vs, fs) = (compile(glow::VERTEX_SHADER, VERT)?, compile(glow::FRAGMENT_SHADER, FRAG)?);
        let prog = gl.create_program()?;
        gl.attach_shader(prog, vs);
        gl.attach_shader(prog, fs);
        gl.link_program(prog);
        let ok = gl.get_program_link_status(prog);
        gl.detach_shader(prog, vs);
        gl.detach_shader(prog, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !ok {
            return Err(gl.get_program_info_log(prog));
        }
        Ok((prog, gl.create_vertex_array()?, UNIFORMS.map(|n| gl.get_uniform_location(prog, n))))
    }
}

/// Queues the blurred backdrop over `rect` (rounded by `radius` points), `opacity` 0..1.
pub fn paint(painter: &egui::Painter, rect: Rect, radius: f32, opacity: f32) {
    if !rect.is_positive() || opacity <= 0.01 {
        return;
    }
    let ctx = painter.ctx();
    let (pass, frame) = (ctx.cumulative_pass_nr(), ctx.cumulative_frame_nr());
    let (sh, slot) = ctx.data_mut(|d| {
        let n = d.get_temp_mut_or_insert_with::<(u64, usize)>(egui::Id::NULL.with("glass-n"), Default::default);
        if n.0 != pass {
            *n = (pass, 0);
        }
        n.1 += 1;
        let n = n.1 - 1;
        (d.get_temp_mut_or_insert_with::<Shared>(egui::Id::NULL.with("glass-gl"), Default::default).clone(), n * 2 + (frame & 1) as usize)
    });
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let mut st = sh.lock().unwrap();
        if st.failed {
            return;
        }
        let gl = gp.gl();
        if st.prog.is_none() {
            match build(gl) {
                Ok(p) => st.prog = Some(p),
                Err(e) => {
                    eprintln!("glass shader: {e}");
                    st.failed = true;
                    return;
                }
            }
        }
        let ppp = info.pixels_per_point;
        let px = |v: f32| (v * ppp).round() as i32;
        let (a, screen_h) = (info.viewport, info.screen_size_px[1] as i32);
        let (left, bottom) = (px(a.min.x), screen_h - px(a.max.y));
        let (w, h) = (px(a.max.x) - left, px(a.max.y) - px(a.min.y));
        // A bar stretched past the screen edge (the mini player's jelly) still blurs the part that is on screen.
        let (cl, cb) = (left.max(0), bottom.max(0));
        let (cw, ch) = ((left + w).min(info.screen_size_px[0] as i32) - cl, (bottom + h).min(screen_h) - cb);
        if w <= 0 || h <= 0 || cw <= 0 || ch <= 0 {
            return;
        }
        let (prog, vao, u) = st.prog.clone().unwrap();
        unsafe {
            // Each glass call in a frame gets its own texture (slot = call order), and odd and even frames use separate
            // sets. Sharing one texture made each bar's copy overwrite what the previous bar's queued draw still sampled,
            // which tile-based mobile GPUs resolve by stalling the CPU or ghost-copying the texture. A slot's texture is
            // sized to its bar rounded up to 32 px (so a growing bar reallocates per step, not per pixel) and shrinks once
            // it holds over twice the area needed, e.g. after the full player closes. MAX_LEVEL 3 limits the mip chain to
            // what the shader's LOD 2.5 taps read.
            let round = |v: i32| (v + 31) / 32 * 32;
            let (nw, nh) = (round(cw), round(ch));
            if st.tex.len() <= slot {
                st.tex.resize(slot + 1, None);
            }
            let fits = st.tex[slot].is_some_and(|(_, [tw, th])| cw <= tw && ch <= th && (tw as i64 * th as i64) <= 2 * nw as i64 * nh as i64);
            if !fits {
                if let Some((t, _)) = st.tex[slot].take() {
                    gl.delete_texture(t);
                }
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, nw, nh, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_BASE_LEVEL, 0), (glow::TEXTURE_MAX_LEVEL, 3)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                st.tex[slot] = Some((t, [nw, nh]));
            }
            let (tex, [tw, th]) = st.tex[slot].unwrap();
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, cl, cb, cw, ch);
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.viewport(cl, cb, cw, ch);
            gl.use_program(Some(prog));
            gl.bind_vertex_array(Some(vao));
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.uniform_2_f32(u[0].as_ref(), w as f32, h as f32);
            gl.uniform_2_f32(u[1].as_ref(), left as f32, bottom as f32);
            gl.uniform_2_f32(u[2].as_ref(), cl as f32, cb as f32);
            gl.uniform_2_f32(u[3].as_ref(), cw as f32, ch as f32);
            gl.uniform_2_f32(u[4].as_ref(), tw as f32, th as f32);
            gl.uniform_1_f32(u[5].as_ref(), radius * ppp);
            gl.uniform_1_f32(u[6].as_ref(), opacity);
            gl.uniform_1_f32(u[7].as_ref(), ppp);
            gl.uniform_1_i32(u[8].as_ref(), 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

/// Blurred backdrop plus the bar's tint and a hairline edge.
pub fn bar(painter: &egui::Painter, rect: Rect, radius: f32, tint: egui::Color32, edge: egui::Color32, opacity: f32) {
    paint(painter, rect, radius, opacity);
    let rd = crate::gfx::rad(radius);
    painter.rect_filled(rect, rd, tint.gamma_multiply(opacity));
    painter.rect_stroke(rect, rd, egui::Stroke::new(1., edge.gamma_multiply(opacity)), egui::StrokeKind::Inside);
}
