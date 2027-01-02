//! Full-window view of a page's cover or artist picture: it grows out of the hero over a darkening scrim.
//! Click or Esc sends it back; right-click offers to copy or save it.

use crate::gfx::Hold as _;
use crate::app::{App, Route};
use crate::gfx::*;
use crate::menu::{show_sized, Item};
use eframe::egui::{self, lerp, pos2, vec2, Align2, Area, Color32, Context, Id, Key, Order, Rect, Sense};
use std::io::Read;

const COPY: usize = 0;
const SAVE: usize = 1;

pub struct Viewer {
    pub url: String,
    title: String,
    /// The page it was opened on; leaving it drops the viewer.
    page: (Route, Option<(&'static str, String)>),
    /// The hero art's slot and corner radius, kept current by the hero.
    pub from: Rect,
    pub radius: f32,
    /// How far it had grown last frame.
    k: f32,
    closing: bool,
    menu: Option<egui::Pos2>,
}

fn anim_id() -> Id {
    Id::NULL.with("viewer-anim")
}

fn base_id() -> Id {
    Id::NULL.with("viewer-base")
}

/// The largest version of a cover worth showing or saving.
fn full_url(url: &str) -> String {
    // SoundCloud names its sizes instead of taking dimensions.
    sized_url(url, 1200).replace("-t300x300.", "-t500x500.")
}

/// Blocking: the picture's bytes, as served.
fn fetch(url: &str) -> Option<Vec<u8>> {
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).ok();
    }
    let mut bytes = vec![];
    let full = ureq::get(&full_url(url)).call();
    // Not every picture has the larger variant, so fall back to the address the page uses.
    full.or_else(|_| ureq::get(url).call()).ok()?.into_reader().read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn copy(ctx: Context, url: String, title: String) {
    std::thread::spawn(move || match fetch(&url) {
        Some(bytes) => copy_bytes(&ctx, &title, bytes),
        None => crate::toast::error("Couldn't copy the image"),
    });
}

/// Puts a picture on the clipboard. Blocking.
pub(crate) fn copy_bytes(ctx: &Context, title: &str, bytes: Vec<u8>) {
    {
        #[cfg(target_os = "android")]
        {
            let _ = ctx;
            if crate::android::copy_image(&file_name(title, &bytes), &bytes) {
                crate::toast::info("Image copied");
            } else {
                crate::toast::error("Couldn't copy the image");
            }
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (ctx, title);
            if crate::ios::copy_image(&bytes) { crate::toast::info("Image copied") } else { crate::toast::error("Couldn't copy the image") }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        match image::load_from_memory(&bytes).ok() {
            Some(img) => {
                let _ = title;
                let img = img.to_rgba8();
                ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()));
                ctx.request_repaint();
                crate::toast::info("Image copied");
            }
            None => crate::toast::error("Couldn't copy the image"),
        }
    }
}

#[cfg(not(target_os = "ios"))]
/// A file name for `title` that every platform accepts, with the extension matching the bytes.
fn file_name(title: &str, bytes: &[u8]) -> String {
    let stem: String = title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).take(80).collect();
    let stem = stem.trim().trim_start_matches('.');
    let ext = image::guess_format(bytes).ok().and_then(|f| f.extensions_str().first().copied()).unwrap_or("jpg");
    format!("{}.{ext}", if stem.is_empty() { "cover" } else { stem })
}

fn save(url: String, title: String) {
    std::thread::spawn(move || match fetch(&url) {
        Some(bytes) => save_bytes(&title, bytes),
        None => crate::toast::error("Couldn't download the image"),
    });
}

/// Asks where to put a picture and writes it there; phones keep it with the others. Blocking.
pub(crate) fn save_bytes(title: &str, bytes: Vec<u8>) {
    #[cfg(target_os = "ios")]
    let _ = title; // Photos names its own
    {
        #[cfg(target_os = "android")]
        if crate::android::save_image(&file_name(title, &bytes), &bytes) { crate::toast::info("Saved to Pictures/Serafin") } else { crate::toast::error("Couldn't save the image") }
        #[cfg(target_os = "ios")]
        if crate::ios::save_image(&bytes) { crate::toast::info("Saved to Photos") } else { crate::toast::error("Allow Serafin to add photos in Settings") }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let Some(path) = rfd::FileDialog::new().set_title("Save image").set_file_name(file_name(title, &bytes)).save_file() else { return };
            match std::fs::write(&path, bytes) {
                Ok(()) => crate::toast::info("Image saved"),
                Err(e) => crate::toast::error(format!("Couldn't save the image: {e}")),
            }
        }
    }
}

impl Viewer {
    /// Opacity of an edge-to-edge header's own picture. That one lies under the page's title and buttons and the viewer's copy over
    /// them, so the copy fades in on top of it and only then does it go, instead of the picture jumping to the front.
    pub fn left_behind(&self) -> f32 {
        1. - ((self.k - 0.3) / 0.4).clamp(0., 1.)
    }
}

impl App {
    pub fn open_viewer(&mut self, ctx: &Context, url: &str, title: &str, from: Rect, radius: f32) {
        // Caught on its way back: turn round from where it is.
        if let Some(v) = self.viewer.as_mut().filter(|v| v.closing && v.url == url) {
            v.closing = false;
            return ctx.request_repaint();
        }
        // Seed the tween at 0 so the first frame starts on the hero.
        tween_set(ctx, anim_id(), 0.);
        tween_set(ctx, base_id(), 0.);
        self.ctx_menu = None;
        self.viewer = Some(Viewer { url: url.into(), title: title.into(), page: (self.route, self.sel.clone()), from, radius, k: 0., closing: false, menu: None });
    }

    pub fn image_viewer(&mut self, ctx: &Context) {
        let t = self.t;
        let page = (self.route, self.sel.clone());
        let Some(v) = self.viewer.as_mut() else { return };
        if v.page != page {
            self.viewer = None;
            return;
        }
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        if esc && v.menu.is_none() && !v.closing {
            v.closing = true;
            ctx.request_repaint();
        }
        let peek = crate::phone::scroll::peek(ctx);
        let secs = if reduced_motion() { 0.001 } else if v.closing { 0.22 } else { 0.3 };
        let k = if !v.closing && peek > 0. {
            let base = tween(ctx, base_id(), 1., secs, ease_out_soft);
            let k = base * (1. - 0.25 * peek);
            // Seed the close/cancel tween at the peeked progress so releasing back doesn't snap to 1.
            tween_set(ctx, anim_id(), k);
            k
        } else {
            let k = tween(ctx, anim_id(), if v.closing { 0. } else { 1. }, secs, ease_out_soft);
            tween_set(ctx, base_id(), k);
            k
        };
        // Dropped after this frame's overlay is drawn: the page skipped its own art while the viewer was up, so dropping it here
        // first would leave one frame with neither on screen.
        let done = v.closing && k <= 0.001;
        v.k = k;
        let shown = if v.radius > 0. { 1. } else { crate::player::ease_in_out((k / 0.35).clamp(0., 1.)) };
        let scr = ctx.content_rect();
        let phone = crate::phone::is_phone();
        let frame = if phone { crate::phone::frame(ctx, scr) } else { scr };
        // The hero's own texture is already loaded; the large one replaces it when it arrives.
        let Some(small) = cover_texture(ctx, &v.url, v.from.size()) else {
            self.viewer = None;
            return;
        };
        let aspect = small.size.x / small.size.y;
        let max_h = if phone { (frame.height() - 160.).max(160.) * 0.82 } else { frame.height() * 0.82 };
        let max_w = if phone { frame.width() * 0.88 } else { frame.width() * 0.82 };
        let h = max_h.min(max_w / aspect).min(800.);
        let center = if phone { pos2(frame.center().x, frame.center().y - 32.) } else { frame.center() };
        let to = Rect::from_center_size(center, vec2(h * aspect, h));
        // Barely moving while it fades, or the copy and the page's own would be seen side by side.
        let go = if v.radius > 0. { k } else { k * k };
        let at = |a: egui::Pos2, b: egui::Pos2| pos2(lerp(a.x..=b.x, go), lerp(a.y..=b.y, go));
        let rect = Rect::from_min_max(at(v.from.min, to.min), at(v.from.max, to.max));
        let corners = rad(lerp(v.radius..=12., go));
        let large = full_url(&v.url);
        touch_cover(ctx, &large);
        let big = match egui::Image::new(large.clone()).load_for_size(ctx, to.size()) {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                ctx.loaders().image.lock().iter().for_each(|l| l.forget(&large));
                Some(texture)
            }
            _ => None,
        };

        let framed = v.radius > 0.;
        let mut dismiss = false;
        let mut right = None;
        let mut picked = None;
        let live = !v.closing;
        if live {
            crate::phone::scroll::block(ctx, scr, true);
        }
        // No fade-in of its own: the hero it replaces vanishes at once, so a fading area reads as a blink.
        Area::new(Id::unique("viewer")).order(Order::Foreground).fixed_pos(scr.min).fade_in(false).interactable(live).show(ctx, |ui| {
            let r = ui.allocate_rect(scr, if live { Sense::click_and_drag() } else { Sense::hover() }); // also keeps clicks and the wheel off the page
            ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((215. * k) as u8));
            shadow(ui.painter(), rect, corners.nw as f32, 16, 40, (lerp(71.0..=120., k) * shown) as u8);
            let tex = big.unwrap_or(small);
            // Cropped like the hero at the start, the whole picture by the end.
            let uv = crop_uv(tex.size.x / tex.size.y, rect.width() / rect.height());
            egui::Image::new(tex).fit_to_exact_size(rect.size()).uv(uv).corner_radius(corners).tint(Color32::WHITE.gamma_multiply(shown)).paint_at(ui, rect);
            // The cover's hairline comes back on the way home rather than on arrival.
            if framed {
                glint(ui, rect, corners, Color32::WHITE.gamma_multiply(1. - go));
            }
            crate::gfx::glint(ui, rect, corners, Color32::WHITE.gamma_multiply(shown));
            if phone {
                let alpha = ((k - 0.35) / 0.65).clamp(0., 1.);
                let gap = 12.;
                let btn_w = ((frame.width() - 48. - gap) / 2.).clamp(120., 164.);
                let btn_h = 44.;
                let by = (to.max.y + 20.).min(frame.max.y - btn_h - 32.) + (1. - alpha) * 10.;
                let b0 = Rect::from_min_size(pos2(to.center().x - btn_w - gap / 2., by), vec2(btn_w, btn_h));
                let b1 = Rect::from_min_size(pos2(to.center().x + gap / 2., by), vec2(btn_w, btn_h));
                let mut btn_hit = false;
                if alpha > 0.01 {
                    let liquid = crate::glass::liquid_on();
                    if liquid {
                        crate::glass::new_layer(ctx);
                    }
                    let f = font_w(14., Weight::Semi);
                    for (id, br, ic, label) in [(COPY, b0, icon!("mlink"), "Copy image"), (SAVE, b1, icon!("msave"), "Save image")] {
                        let hit = if !v.closing && alpha > 0.5 {
                            Some(ui.interact(br, ui.scope_id().with(("viewer-btn", id)), Sense::click()))
                        } else {
                            None
                        };
                        let fg = if liquid {
                            let gel = hit.as_ref().map(|h| crate::liquid::PressEffect::update(ui, h, 1.));
                            let body = gel.as_ref().map_or(br, |g| g.rect);
                            let corner = crate::glass::capsule((body.width(), body.height()));
                            let bd = crate::liquid::surface_adaptive(ui.painter(), &t, ui.scope_id().with(("viewer-glass", id)), body, corner, 22., crate::liquid::MaterialKind::Regular, alpha, gel.as_ref(), None, true);
                            bd.ink_theme(&t).tx
                        } else {
                            let down = hit.as_ref().is_some_and(|h| h.is_pointer_button_down_on());
                            shadow(ui.painter(), br, 22., 6, 18, (80. * alpha) as u8);
                            ui.painter().rect_filled(br, rad(22.), if down { t.s3 } else { t.s2 }.gamma_multiply(alpha));
                            t.tx
                        }
                        .gamma_multiply(alpha);
                        let lead = 18. + 8. + text_w(ui.painter(), label, f.clone());
                        icon(ui, ic, pos2(br.center().x - lead / 2. + 9., br.center().y), 18., fg);
                        ui.painter().text(pos2(br.center().x - lead / 2. + 26., br.center().y), Align2::LEFT_CENTER, label, f.clone(), fg);
                        if hit.is_some_and(|h| h.clicked()) {
                            picked = Some(id);
                            btn_hit = true;
                        }
                    }
                }
                let over_btn = r.interact_pointer_pos().is_some_and(|p| b0.contains(p) || b1.contains(p));
                dismiss = r.clicked() && !btn_hit && !over_btn;
            } else {
                dismiss = r.clicked();
                right = r.interact_pointer_pos().filter(|p| r.menu_click() && rect.contains(*p));
            }
        });

        // A press outside the menu, or Esc, only closes the menu.
        let had_menu = v.menu.is_some();
        if let Some(pos) = v.menu {
            let mut open = true;
            picked = show_sized(ctx, &t, "viewer-menu", &mut open, pos, Rect::NOTHING, &[Item::Action(COPY, "Copy image", Some(icon!("mlink"))), Item::Action(SAVE, "Save image…", Some(icon!("msave")))], 160.);
            if !open || picked.is_some() || esc {
                v.menu = None;
            }
        }
        if right.is_some() && !v.closing {
            v.menu = right;
        } else if !had_menu && dismiss {
            v.closing = true;
            ctx.request_repaint();
        }
        if done {
            self.viewer = None;
            ctx.request_repaint(); // the hero draws its art again
            return;
        }
        match picked {
            Some(COPY) => copy(ctx.clone(), v.url.clone(), v.title.clone()),
            Some(SAVE) => save(v.url.clone(), v.title.clone()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_names_are_safe_and_match_the_bytes() {
        assert_eq!(file_name("AC/DC: Live?", b"\x89PNG\r\n\x1a\n"), "AC_DC_ Live_.png");
        assert_eq!(file_name(" .. ", b"nonsense"), "cover.jpg");
    }

    #[test]
    fn full_size_addresses() {
        assert_eq!(full_url("https://x/a=w544-h544-l90-rj"), "https://x/a=w1200-h1200-l90-rj");
        assert_eq!(full_url("https://i1.sndcdn.com/a-t300x300.jpg"), "https://i1.sndcdn.com/a-t500x500.jpg");
    }
}
