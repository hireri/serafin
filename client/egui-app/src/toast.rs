//! Toast notifications. `toast::error(..)` / `toast::info(..)` work from any thread; `show` paints them bottom-centre, above the mini player (`lift`).

use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, FontId, Rect, Sense, Stroke};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_millis(3500);
const MAX_W: f32 = 420.;
const PAD_X: f32 = 18.;
const PAD_Y: f32 = 10.;
const MAX: usize = 4;

struct Toast {
    text: String,
    error: bool,
    until: Instant,
    life: Duration,
    /// A button, by its label: runs once when pressed.
    undo: Option<(&'static str, Box<dyn FnOnce() + Send>)>,
    /// Avatar bubble (initial, colour) in front of the text.
    avatar: Option<(char, Color32)>,
}

static QUEUE: Mutex<Vec<Toast>> = Mutex::new(Vec::new());
/// Extra height phone toasts sit above the bottom edge (dock and mini player); set by the phone shell each frame.
static PHONE_LIFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_phone_lift(px: f32) {
    PHONE_LIFT.store(px.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

static CTX: Mutex<Option<Context>> = Mutex::new(None);

pub fn init(ctx: &Context) {
    *CTX.lock().unwrap() = Some(ctx.clone());
}

pub fn error(text: impl Into<String>) {
    push(text.into(), true);
}

pub fn info(text: impl Into<String>) {
    push(text.into(), false);
}

/// A message with an Undo button.
pub fn undo(text: impl Into<String>, undo: impl FnOnce() + Send + 'static) {
    offer(text, "Undo", undo);
}

/// A message with a button that does something about it.
pub fn offer(text: impl Into<String>, label: &'static str, act: impl FnOnce() + Send + 'static) {
    let life = LIFETIME + Duration::from_millis(1500);
    push_with(Toast { text: text.into(), error: false, until: Instant::now() + life, life, undo: Some((label, Box::new(act))), avatar: None });
}

fn push(text: String, error: bool) {
    push_with(Toast { text, error, until: Instant::now() + LIFETIME, life: LIFETIME, undo: None, avatar: None });
}

fn push_with(new: Toast) {
    {
        let mut q = QUEUE.lock().unwrap();
        // A repeated message refreshes the existing toast instead of stacking.
        match q.iter_mut().find(|t| t.text == new.text) {
            Some(t) => *t = new,
            None => {
                q.push(new);
                if q.len() > MAX {
                    q.remove(0);
                }
            }
        }
    }
    if let Some(c) = &*CTX.lock().unwrap() {
        c.request_repaint();
    }
}

pub fn show(ctx: &Context, t: &Theme, lift: f32) {
    const ENTER: f32 = 0.12;
    let phone = crate::phone::is_phone();
    let lift = lift + if phone { f32::from_bits(PHONE_LIFT.load(std::sync::atomic::Ordering::Relaxed)) } else { 0. };
    let now = Instant::now();
    let mut q = QUEUE.lock().unwrap();
    q.retain(|x| x.until > now);
    let Some(soonest) = q.iter().map(|x| x.until).min() else { return };
    ctx.request_repaint_after(soonest - now);
    let mut dismissed = None;
    let mut undone = None;
    egui::Area::new(egui::Id::unique("toasts")).order(egui::Order::Tooltip).anchor(Align2::CENTER_BOTTOM, [0., -(16. + lift)]).show(ctx, |ui| ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.y = 8.;
        // Each toast is sized to its own text (wrapping only past MAX_W), never to a shared width.
        for (i, x) in q.iter().enumerate() {
            let age = (x.life - (x.until - now)).as_secs_f32();
            let k = (age / ENTER).clamp(0., 1.);
            if k < 1. {
                ctx.request_repaint();
            }
            let e = k;
            let liquid = crate::glass::liquid_on();
            // Liquid glass pill (phone and desktop) or phone light pill / desktop solid pill.
            let (bg, ink, edge) = if liquid {
                let ink = if x.error {
                    if t.dark { Color32::from_rgb(0xff, 0x8a, 0x95) } else { Color32::from_rgb(0xb0, 0x2a, 0x3a) }
                } else if t.dark {
                    t.tx
                } else {
                    Color32::from_gray(16)
                };
                (Color32::TRANSPARENT, ink, Color32::TRANSPARENT)
            } else if phone {
                let ink = if x.error { Color32::from_rgb(0xb0, 0x2a, 0x3a) } else { Color32::from_rgb(0x1a, 0x12, 0x14) };
                (Color32::from_rgb(0xf4, 0xf1, 0xf0), ink, Color32::TRANSPARENT)
            } else {
                (t.s2, if x.error { Color32::from_rgb(0xe5, 0x6b, 0x6b) } else { t.tx }, t.edge())
            };
            let font = if phone { crate::gfx::font_w(13., crate::gfx::Weight::Semi) } else { FontId::proportional(13.) };
            let (left, right, btn_w) = (if x.avatar.is_some() { 6. + 22. + 8. } else { PAD_X }, if x.undo.is_some() { 6. } else { PAD_X }, x.undo.as_ref().map_or(0., |u| 28. + crate::gfx::text_w(ui.painter(), u.0, crate::gfx::font_w(13., crate::gfx::Weight::Bold)).max(36.)));
            let gap = if x.undo.is_some() { 14. } else { 0. };
            // Never wider than the window, its button included.
            let room = (ctx.content_rect().width() - 24. - left - right - btn_w - gap).max(80.);
            let galley = ui.painter().layout(x.text.clone(), font, ink.gamma_multiply(e), (MAX_W - 2. * PAD_X).min(room));
            let h = if x.undo.is_some() || x.avatar.is_some() { 46. } else { galley.size().y.max(16.) + 2. * PAD_Y };
            let size = vec2(left + galley.size().x + gap + btn_w + right, h);
            let (rect, r) = ui.allocate_exact_size(size, Sense::click());
            let p = ui.painter();
            if liquid {
                crate::liquid::toast_bg(p, t, rect, e);
            } else {
                p.rect(rect, if phone { 23. } else { 255. }, bg.gamma_multiply(e), Stroke::new(1., edge.gamma_multiply(e)), egui::StrokeKind::Inside);
            }
            if let Some((c, col)) = x.avatar {
                let ctr = pos2(rect.min.x + 6. + 11., rect.center().y);
                p.circle_filled(ctr, 11., col.gamma_multiply(e));
                p.text(ctr, Align2::CENTER_CENTER, c, FontId::proportional(11.), Color32::WHITE.gamma_multiply(e));
            }
            let gy = if x.undo.is_some() || x.avatar.is_some() { rect.center().y - galley.size().y / 2. } else { rect.min.y + PAD_Y };
            p.galley(pos2(rect.min.x + left, gy), galley, ink);
            if let Some((label, _)) = &x.undo {
                let b = Rect::from_min_size(pos2(rect.max.x - 6. - btn_w, rect.center().y - 17.), vec2(btn_w, 34.));
                let hit = if liquid {
                    crate::liquid::with_on_glass(true, || {
                        let fill = crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32).gamma_multiply(e);
                        let (hit, gel) = crate::liquid::plain_press_button(ui, t, ("undo", i), b, 17., fill, true);
                        let undo_ink = if t.dark { t.ax } else { Color32::from_rgb(0x7a, 0x2a, 0x36) };
                        ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, *label, crate::gfx::font_w(13. * gel.scale, crate::gfx::Weight::Bold), undo_ink.gamma_multiply(e));
                        hit
                    })
                } else {
                    let hit = ui.interact(b, ui.scope_id().with(("undo", i)), Sense::click());
                    let p = ui.painter();
                    let undo_bg = Color32::from_rgba_unmultiplied(0x1a, 0x12, 0x14, if hit.is_pointer_button_down_on() { 48 } else { 24 });
                    let undo_ink = Color32::from_rgb(0x7a, 0x2a, 0x36);
                    p.rect_filled(b, 17., undo_bg.gamma_multiply(e));
                    p.text(b.center(), Align2::CENTER_CENTER, *label, crate::gfx::font_w(13., crate::gfx::Weight::Bold), undo_ink.gamma_multiply(e));
                    hit
                };
                if hit.clicked() {
                    undone = Some(i);
                }
            } else if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                dismissed = Some(i);
            }
        }
    }));
    if let Some(i) = undone {
        let f = q.remove(i).undo;
        drop(q);
        if let Some((_, f)) = f {
            f();
        }
    } else if let Some(i) = dismissed {
        q.remove(i);
    }
}
