//! Phone UI: the opening a pairing code is scanned through, shaped like the code it is for. The camera is Android's (`Scan.kt`),
//! or the iPhone's (`ios.rs`), which hands its picture and any code it reads in here.

use super::sheet;
use crate::gfx::*;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Color32, ColorImage, Context, Id, Rect, Sense, Ui};
use std::sync::Mutex;

/// The newest picture not shown yet, and a pairing code that was read.
static FRAME: Mutex<Option<ColorImage>> = Mutex::new(None);
static FOUND: Mutex<Option<String>> = Mutex::new(None);

const LIVE: i32 = 1;
const DENIED: i32 = 2;
const BLOCKED: i32 = 3;
const NO_CAMERA: i32 = 4;

#[derive(Clone, Default)]
struct St {
    cam: i32,
    polled: f64,
    tex: Option<egui::TextureHandle>,
}

fn id() -> Id {
    Id::NULL.with("scan")
}

fn poll(_ask: bool) -> i32 {
    #[cfg(target_os = "android")]
    return crate::android::poll_scan(_ask);
    #[cfg(target_os = "ios")]
    return crate::ios::poll_scan(_ask);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    NO_CAMERA
}

/// The camera's newest picture.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn picture(img: ColorImage) {
    *FRAME.lock().unwrap() = Some(img);
    crate::host::wake_ui();
}

/// What a code in front of the camera says.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn read(text: &str) {
    if let Some(code) = pairing(text) {
        *FOUND.lock().unwrap() = Some(code);
        crate::host::wake_ui();
    }
}

/// Only a pairing code or link of ours: any address may end in 64 hex digits.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
fn pairing(text: &str) -> Option<String> {
    let ours = text.contains("/pair#") || text.starts_with("serafin://pair") || text.trim().len() == 64;
    crate::sync::parse_code(text).filter(|_| ours)
}

/// The opening, in the middle of `ui`; the code once one is seen. Asks for the camera when it first shows.
pub fn view(ui: &mut Ui, t: &Theme) -> Option<String> {
    let (ctx, now) = (ui.ctx().clone(), ui.input(|i| i.time));
    let old = ctx.data(|d| d.get_temp::<St>(id()));
    let fresh = old.is_none();
    if fresh {
        (*FRAME.lock().unwrap(), *FOUND.lock().unwrap()) = (None, None);
    }
    let mut st = old.unwrap_or(St { cam: 0, polled: now, tex: None });
    if fresh || now - st.polled > 0.15 {
        (st.cam, st.polled) = (poll(fresh), now);
    }
    if let Some(img) = FRAME.lock().unwrap().take() {
        match &mut st.tex {
            Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
            None => st.tex = Some(ctx.load_texture("scan", img, egui::TextureOptions::LINEAR)),
        }
    }

    let side = 280f32.min(ui.available_width()).min(super::layout::screen(&ctx).height() * 0.5);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
    let r = Rect::from_center_size(row.center(), vec2(side, side));
    let p = ui.painter().clone();
    p.rect_filled(r, rad(28.), Color32::from_black_alpha(if t.dark { 90 } else { 24 }));
    let live = st.cam == LIVE && st.tex.is_some();
    let k = tween(&ctx, id().with("live"), live as u8 as f32, if reduced_motion() { 0. } else { 0.25 }, ease_out);
    if let Some(tex) = st.tex.as_ref().filter(|_| k > 0.) {
        let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
        p.add(egui::epaint::RectShape::filled(r, rad(28.), Color32::WHITE.gamma_multiply(k)).with_texture(tex.id(), uv));
    }
    // A code's three corners, to line it up with.
    let ink = t.tx.lerp_to_gamma(Color32::WHITE, k).gamma_multiply(0.25 + 0.7 * k);
    let q = side * 0.2;
    for (x, y) in [(0., 0.), (1., 0.), (0., 1.)] {
        let free = side - 28. - q;
        let eye = Rect::from_min_size(r.min + vec2(14. + x * free, 14. + y * free), vec2(q, q));
        p.rect_stroke(eye, rad(16.), egui::Stroke::new(5., ink), egui::StrokeKind::Inside);
        p.rect_filled(eye.shrink(q * 0.3), rad(6.), ink);
    }

    match st.cam {
        _ if live => {}
        DENIED | BLOCKED | NO_CAMERA => {
            let text = if st.cam == NO_CAMERA { "The camera isn't available right now" } else { "Serafin needs the camera to read the code" };
            let mut job = egui::text::LayoutJob::simple(text.into(), font_w(14., Weight::Semi), t.tx, side * 0.68);
            job.halign = egui::Align::Center;
            let g = p.layout_job(job);
            let button = st.cam != NO_CAMERA;
            let y = r.center().y - (g.size().y + if button { 56. } else { 0. }) / 2.;
            let h = g.size().y;
            p.galley(pos2(r.center().x, y), g, t.tx);
            let b = Rect::from_min_size(pos2(r.center().x - 68., y + h + 12.), vec2(136., 44.));
            if button && sheet::button(ui, if st.cam == BLOCKED { "Open settings" } else { "Allow camera" }, t.ax, t.on_ax, b) {
                if st.cam == BLOCKED {
                    #[cfg(target_os = "android")]
                    crate::android::open_app_settings();
                    #[cfg(target_os = "ios")]
                    crate::ios::open_app_settings();
                } else {
                    st.cam = poll(true);
                }
            }
        }
        _ => crate::page::spinner(&p, r.center(), 12., now as f32, t.tm),
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(150));
    ctx.data_mut(|d| d.insert_temp(id(), st));
    FOUND.lock().unwrap().take()
}

/// Lets go of the camera; called for as long as the opening is gone.
pub fn close(ctx: &Context) {
    if ctx.data_mut(|d| d.remove_temp::<St>(id())).is_some() {
        #[cfg(target_os = "android")]
        crate::android::stop_scan();
        #[cfg(target_os = "ios")]
        crate::ios::stop_scan();
    }
}

/// `px`, `n` a side, turned clockwise by a multiple of 90 degrees.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn turned(px: &[Color32], n: usize, turn: i32) -> Vec<Color32> {
    let l = n - 1;
    (0..n * n)
        .map(|i| {
            let (x, y) = (i % n, i / n);
            px[match turn {
                90 => (l - x) * n + y,
                180 => (l - y) * n + l - x,
                270 => x * n + l - y,
                _ => i,
            }]
        })
        .collect()
}

#[cfg(target_os = "android")]
mod native {
    use super::*;
    use jni::objects::{JByteBuffer, JClass, JString};
    use jni::sys::jint;
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_Scanner_nativeFrame(
        env: JNIEnv, _: JClass, w: jint, h: jint, y: JByteBuffer, u: JByteBuffer, v: JByteBuffer, ys: jint, uvs: jint, uvp: jint, turn: jint,
    ) {
        let (w, h, ys, uvs, uvp) = (w as usize, h as usize, ys as usize, uvs as usize, uvp as usize);
        // The planes belong to the camera's Image, which stays open until this returns.
        let plane = |b: &JByteBuffer| -> Option<&[u8]> {
            let (p, n) = (env.get_direct_buffer_address(b).ok()?, env.get_direct_buffer_capacity(b).ok()?);
            Some(unsafe { std::slice::from_raw_parts(p, n) })
        };
        // The middle square, from an even pixel since colour is shared by two.
        let n = w.min(h) & !1;
        let (cx, cy) = ((w - n) / 4, (h - n) / 4);
        let px = (|| {
            let uv = cy * uvs + cx * uvp;
            crate::video::native::yuv_to_rgb(n, n, plane(&y)?.get(cy * 2 * ys + cx * 2..)?, plane(&u)?.get(uv..)?, plane(&v)?.get(uv..)?, ys, uvs, uvp)
        })();
        if let Some(px) = px {
            picture(ColorImage::new([n, n], turned(&px, n, turn)));
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_Scanner_nativeText(mut env: JNIEnv, _: JClass, text: JString) {
        let Ok(text) = env.get_string(&text).map(String::from) else { return };
        read(&text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_codes_pair() {
        let code = "ab".repeat(32);
        assert_eq!(pairing(&crate::sync::link_url(&code)), Some(code.clone()));
        assert_eq!(pairing(&code), Some(code.clone()));
        assert_eq!(pairing(&format!("https://example.com/commit/{code}")), None);
    }

    #[test]
    fn the_picture_turns_clockwise() {
        let c = |n| Color32::from_gray(n);
        let px = [c(1), c(2), c(3), c(4)];
        assert_eq!(turned(&px, 2, 90), [c(3), c(1), c(4), c(2)]);
        assert_eq!(turned(&px, 2, 270), [c(2), c(4), c(1), c(3)]);
        assert_eq!(turned(&turned(&px, 2, 90), 2, 90), turned(&px, 2, 180));
    }
}
