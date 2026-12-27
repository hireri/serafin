//! Characters drawn by iOS itself. Its Chinese font keeps its shapes in a way egui can't read, and it hands out no other.

use super::Obj;
use eframe::egui::{epaint::text::{GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph}, vec2, Color32, ColorImage, FontFamily};
use objc2::{class, msg_send, rc::autoreleasepool};
use objc2_core_foundation::{CGFloat, CGPoint, CGSize};
use objc2_foundation::NSString;
use std::ffi::c_void;

extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, stride: usize, space: *mut c_void, info: u32) -> *mut c_void;
    fn CGContextRelease(context: *mut c_void);
    fn CGContextTranslateCTM(context: *mut c_void, x: CGFloat, y: CGFloat);
    fn CGContextScaleCTM(context: *mut c_void, x: CGFloat, y: CGFloat);
    fn UIGraphicsPushContext(context: *mut c_void);
    fn UIGraphicsPopContext();
}

/// Asked only for what no font has.
pub fn rasterizer() -> GlyphRasterizer {
    GlyphRasterizer::new("serafin::ios", |ask: &GlyphRasterizerRequest<'_>| autoreleasepool(|_| unsafe { draw(ask) }))
}

unsafe fn draw(ask: &GlyphRasterizerRequest<'_>) -> Option<RasterizedGlyph> {
    let weight: CGFloat = match ask.family {
        FontFamily::Name(n) => match &**n {
            "w500" => 0.23,
            "w600" => 0.3,
            "w800" => 0.56,
            _ => 0.4,
        },
        _ => 0.,
    };
    let text = NSString::from_str(ask.cluster);
    let font: Obj = msg_send![class!(UIFont), systemFontOfSize: ask.font_size_px as CGFloat, weight: weight];
    let white: Obj = msg_send![class!(UIColor), whiteColor];
    let look: Obj = msg_send![class!(NSMutableDictionary), dictionary];
    let _: () = msg_send![&*look, setObject: &*font, forKey: &*NSString::from_str("NSFont")];
    let _: () = msg_send![&*look, setObject: &*white, forKey: &*NSString::from_str("NSColor")];
    let size: CGSize = msg_send![&*text, sizeWithAttributes: &*look];
    let up: CGFloat = msg_send![&*font, ascender];
    // Room on every side for what reaches out of its box.
    let pad = (ask.font_size_px * 0.25).ceil() as usize;
    let (w, h) = (size.width.ceil() as usize + 2 * pad, size.height.ceil() as usize + 2 * pad);
    if !(1. ..=2048.).contains(&size.width) || h > 2048 {
        return None;
    }
    let mut px = vec![0u8; w * h * 4];
    let space = CGColorSpaceCreateDeviceRGB();
    // 1 is premultiplied RGBA.
    let context = CGBitmapContextCreate(px.as_mut_ptr().cast(), w, h, 8, w * 4, space, 1);
    CGColorSpaceRelease(space);
    if context.is_null() {
        return None;
    }
    // UIKit counts from the top.
    CGContextTranslateCTM(context, 0., h as CGFloat);
    CGContextScaleCTM(context, 1., -1.);
    UIGraphicsPushContext(context);
    let _: () = msg_send![&*text, drawAtPoint: CGPoint { x: pad as CGFloat + ask.subpixel_offset_px as CGFloat, y: pad as CGFloat }, withAttributes: &*look];
    UIGraphicsPopContext();
    CGContextRelease(context);
    let pixels: Vec<Color32> = px.chunks_exact(4).map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
    let is_color = pixels.iter().any(|p| p.r() != p.g() || p.g() != p.b());
    Some(RasterizedGlyph {
        bitmap: GlyphBitmap { image: ColorImage::new([w, h], pixels), offset_px: vec2(-(pad as f32), -(up.round() as f32) - pad as f32), is_color },
        advance_px: size.width as f32,
    })
}
