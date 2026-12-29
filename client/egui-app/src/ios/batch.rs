//! Draws a frame's shapes from one buffer. egui's painter uploads every mesh by itself, two uploads for each cover on screen,
//! which on an iPhone took longer than all the rest of a frame.

use eframe::egui::{epaint::{ImageDelta, Primitive, Vertex}, ClippedPrimitive, TextureFilter, TextureId};
use egui_glow::{glow::{self, HasContext as _}, Painter};
use std::mem::{offset_of, size_of};

pub struct Batch {
    vao: glow::VertexArray,
    vertices: glow::Buffer,
    indices: glow::Buffer,
    program: Option<glow::Program>,
    v: Vec<Vertex>,
    i: Vec<u32>,
    /// To read a picture's one size and to draw its next.
    from: glow::Framebuffer,
    to: glow::Framebuffer,
}

impl Batch {
    pub unsafe fn new(gl: &glow::Context) -> Result<Batch, String> {
        Ok(Batch {
            vao: gl.create_vertex_array()?,
            vertices: gl.create_buffer()?,
            indices: gl.create_buffer()?,
            program: None,
            v: vec![],
            i: vec![],
            from: gl.create_framebuffer()?,
            to: gl.create_framebuffer()?,
        })
    }

    /// What `Painter::set_texture` does, but the graphics chip makes the smaller sizes of a new picture: iOS's `glGenerateMipmap`
    /// keeps the CPU some 17 ms for each megapixel.
    pub unsafe fn upload(&mut self, painter: &mut Painter, id: TextureId, mut d: ImageDelta) {
        let sizes = d.options.mipmap_mode == Some(TextureFilter::Linear) && d.options.minification == TextureFilter::Linear && d.pos.is_none();
        if sizes {
            d.options.mipmap_mode = None;
        }
        painter.set_texture(id, &d);
        let Some(tex) = painter.texture(id).filter(|_| sizes) else { return };
        let gl = painter.gl().clone();
        let [w, h] = [d.image.width() as i32, d.image.height() as i32];
        let side = |v: i32, level: i32| (v >> level).max(1);
        let last = w.max(h).max(1).ilog2() as i32;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        for l in 1..=last {
            gl.tex_image_2d(glow::TEXTURE_2D, l, glow::RGBA8 as i32, side(w, l), side(h, l), 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        let prev = super::current_fbo();
        gl.disable(glow::SCISSOR_TEST);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.from));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.to));
        for l in 1..=last {
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), l - 1);
            gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), l);
            gl.blit_framebuffer(0, 0, side(w, l - 1), side(h, l - 1), 0, 0, side(w, l), side(h, l), glow::COLOR_BUFFER_BIT, glow::LINEAR);
        }
        for end in [glow::READ_FRAMEBUFFER, glow::DRAW_FRAMEBUFFER] {
            gl.framebuffer_texture_2d(end, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
    }

    /// What `Painter::paint_primitives` does.
    pub unsafe fn paint(&mut self, painter: &mut Painter, size: [u32; 2], scale: f32, prims: &[ClippedPrimitive]) {
        let gl = painter.gl().clone();
        // With nothing to draw it still sets its shader, blending and viewport, and leaves them set.
        painter.paint_primitives(size, scale, &[]);
        if self.program.is_none() {
            let Some(program) = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::CURRENT_PROGRAM) as u32).map(glow::NativeProgram) else { return };
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vertices));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.indices));
            for (name, n, kind, at) in [("a_pos", 2, glow::FLOAT, offset_of!(Vertex, pos)), ("a_tc", 2, glow::FLOAT, offset_of!(Vertex, uv)), ("a_srgba", 4, glow::UNSIGNED_BYTE, offset_of!(Vertex, color))] {
                if let Some(place) = gl.get_attrib_location(program, name) {
                    gl.enable_vertex_attrib_array(place);
                    gl.vertex_attrib_pointer_f32(place, n, kind, false, size_of::<Vertex>() as i32, at as i32);
                }
            }
            self.program = Some(program);
        }
        (self.v.clear(), self.i.clear());
        for p in prims {
            if let Primitive::Mesh(m) = &p.primitive {
                let first = self.v.len() as u32;
                self.v.extend_from_slice(&m.vertices);
                self.i.extend(m.indices.iter().map(|i| i + first));
            }
        }
        gl.bind_vertex_array(Some(self.vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vertices));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytemuck::cast_slice(&self.v), glow::STREAM_DRAW);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.indices));
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(&self.i), glow::STREAM_DRAW);
        gl.enable(glow::SCISSOR_TEST);
        let mut from = 0;
        for p in prims {
            match &p.primitive {
                Primitive::Mesh(m) => {
                    let first = from;
                    from += m.indices.len();
                    let Some(texture) = painter.texture(m.texture_id) else { continue };
                    let [x0, x1] = [p.clip_rect.min.x, p.clip_rect.max.x].map(|x| ((x * scale).round() as i32).clamp(0, size[0] as i32));
                    let [y0, y1] = [p.clip_rect.min.y, p.clip_rect.max.y].map(|y| ((y * scale).round() as i32).clamp(0, size[1] as i32));
                    gl.scissor(x0, size[1] as i32 - y1.max(y0), (x1 - x0).max(0), (y1 - y0).max(0));
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.draw_elements(glow::TRIANGLES, m.indices.len() as i32, glow::UNSIGNED_INT, (first * size_of::<u32>()) as i32);
                }
                Primitive::Callback(_) => {
                    painter.paint_primitives(size, scale, std::slice::from_ref(p));
                    gl.bind_vertex_array(Some(self.vao));
                    gl.enable(glow::SCISSOR_TEST);
                }
            }
        }
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.disable(glow::SCISSOR_TEST);
    }
}
