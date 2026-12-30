//! Dialogs for history sync (link, unlink, enter or confirm a code) and the terms page: centred cards on desktop,
//! bottom sheets on the phone.

use crate::app::App;
use crate::gfx::*;
use crate::modal::{self, Kind};
use crate::phone::sheet;
use eframe::egui::{self, pos2, vec2, Color32, Context, Id, Rect, RichText, Sense, Ui};

pub enum Link {
    /// This device's code, shown as a QR and as text.
    Show(String),
    Unlink,
    /// Another device, to be unlinked from here.
    Remove(crate::sync::Known),
    /// A code being typed or pasted.
    Enter(String),
    /// A code that arrived through a deep link, waiting for a yes.
    Confirm(String),
    Terms,
}

const STEPS: [&str; 3] = ["Open your phone's camera", "Point it at this code", "Tap Open in Serafin, then Link"];
const ERR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x80);

/// Per-dialog state kept in egui memory: whether another device was online when it opened (so a new one is news), the
/// phone's code section being open, and the phone sheet sliding out.
#[derive(Clone, Copy, Default)]
struct St {
    was_online: Option<bool>,
    own_code: bool,
    closing: bool,
}

fn st_id() -> Id {
    Id::NULL.with("link-st")
}

/// The code in groups of 8 so it is easy to read and to compare.
fn groups(code: &str) -> String {
    code.as_bytes().chunks(8).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

pub(crate) fn pair(code: &str) -> bool {
    let r = crate::sync::pair(code);
    match &r {
        Ok(()) => crate::toast::info("Linked"),
        Err(e) => crate::toast::error(e.clone()),
    }
    r.is_ok()
}

/// The sync connection in a few words: (dot colour, text, still trying).
fn status(t: &crate::theme::Theme) -> (Color32, String, bool) {
    let s = crate::sync::status();
    match (s.connected, s.peers, &s.error) {
        (true, 0, _) => (t.tm, "Waiting for your other device…".into(), true),
        (true, n, _) => (t.ax, if n == 1 { "Your other device is online".into() } else { format!("{n} other devices online") }, false),
        (false, _, Some(e)) if !e.is_empty() => (ERR, "Can't reach the server, retrying…".into(), true),
        _ => (t.tm, "Connecting…".into(), true),
    }
}

impl App {
    pub(crate) fn link_modal(&mut self, ctx: &Context) {
        if let Some(code) = crate::sync::take_pending_link() {
            self.link = Some(Link::Confirm(code));
        }
        if self.link.is_none() {
            return ctx.data_mut(|d| d.remove::<St>(st_id()));
        }
        let mut st = ctx.data(|d| d.get_temp::<St>(st_id())).unwrap_or_default();
        let online = crate::sync::status().peers > 0;
        st.was_online.get_or_insert(online);
        // Linked just now: someone came online that was not there when the dialog opened.
        let linked_now = matches!(self.link, Some(Link::Show(_))) && st.was_online == Some(false) && online;
        let close = if crate::phone::is_phone() { self.link_sheet(ctx, &mut st, linked_now) } else { self.link_card(ctx, linked_now) };
        if close {
            self.link = None;
            ctx.data_mut(|d| d.remove::<St>(st_id()));
        } else {
            ctx.data_mut(|d| d.insert_temp(st_id(), st));
        }
    }

    /// Desktop: a centred card. True when it should close.
    fn link_card(&mut self, ctx: &Context, linked_now: bool) -> bool {
        let Some(link) = self.link.as_mut() else { return true };
        let t = &self.t;
        let (mut answer, mut done, mut removed) = (None, false, None);
        let closed = match link {
            Link::Show(_) if linked_now => modal::show(ctx, t, "link-show", 420., |c| {
                c.success("Linked", "Listening history and settings are syncing now.");
                if c.done("Done") {
                    answer = Some(false);
                }
            }),
            Link::Show(code) => modal::show(ctx, t, "link-show", 420., |c| {
                c.title(icon!("phone"), "Link your phone");
                c.qr_steps(&crate::sync::link_url(code), 168., &STEPS);
                c.text("Linking another computer? Paste this code there:", false);
                if c.code("link-copy", &groups(code)) {
                    c.ui.ctx().copy_text(code.clone());
                    crate::toast::info("Code copied");
                }
                let (dot, text, busy) = status(t);
                if c.status_done(dot, &text, busy, "Done") {
                    answer = Some(false);
                }
            }),
            Link::Unlink => modal::show(ctx, t, "link-unlink", 360., |c| {
                c.title(icon!("linkbrk"), "Unlink this device?");
                c.text("Your history and settings stay on this device. Link again with a new code to resume.", true);
                answer = c.actions("Unlink", Kind::Danger, true);
            }),
            Link::Remove(d) => modal::show(ctx, t, "link-remove", 380., |c| {
                c.title(icon!("linkbrk"), &format!("Unlink {}?", d.name));
                c.text(&remove_text(d), true);
                answer = c.actions("Unlink", Kind::Danger, true);
            }),
            Link::Enter(text) => modal::show(ctx, t, "link-enter", 360., |c| {
                c.title(icon!("mlink"), "Enter a code");
                c.text("Paste the code or link shown on your other device.", false);
                c.field("code", "", text, "Paste a code or link");
                let ok = !text.trim().is_empty();
                answer = c.actions("Link", Kind::Primary, ok);
                if ok && modal::enter(c.ui.ctx()) {
                    answer = Some(true);
                }
            }),
            Link::Confirm(_) => modal::show(ctx, t, "link-confirm", 360., |c| {
                c.title(icon!("mlink"), "Link this device?");
                c.text("Your listening history and settings will sync with the device that showed this code.", true);
                answer = c.actions("Link", Kind::Primary, true);
            }),
            Link::Terms => modal::show(ctx, t, "terms", 460., |c| {
                c.title(icon!("lock"), "Terms & privacy");
                let h = (ctx.content_rect().height() * 0.6).min(460.);
                c.scroll(h, |ui| terms(ui, t, 14., 13.));
                if c.done("Close") {
                    answer = Some(false);
                }
            }),
        };
        if answer == Some(true) {
            match link {
                Link::Unlink => {
                    crate::sync::unlink();
                    done = true;
                }
                Link::Remove(d) => {
                    removed = Some(d.clone());
                    done = true;
                }
                Link::Enter(code) | Link::Confirm(code) => done = pair(code),
                _ => {}
            }
        }
        if let Some(d) = removed {
            self.unlink_other(&d);
        }
        closed || answer == Some(false) || done
    }

    fn unlink_other(&mut self, d: &crate::sync::Known) {
        crate::sync::remove(&d.dev);
        self.devs.peers.retain(|p| p.dev != d.dev);
        crate::toast::info(format!("Unlinked {}", d.name));
    }

    /// Phone: a bottom sheet that slides out before the dialog is dropped. True when it is gone.
    fn link_sheet(&mut self, ctx: &Context, st: &mut St, linked_now: bool) -> bool {
        let Some(link) = self.link.as_mut() else { return true };
        let t = self.t.clone();
        let id = match link {
            Link::Show(_) => "link-show",
            Link::Unlink => "link-unlink",
            Link::Remove(_) => "link-remove",
            Link::Enter(_) => "link-enter",
            Link::Confirm(_) => "link-confirm",
            Link::Terms => "terms",
        };
        if st.closing {
            let mut open = false;
            sheet::sheet(ctx, &t, id, &mut open, |_| {});
            return !sheet::visible(ctx, id);
        }
        let mut open = true;
        let mut pairing: Option<String> = None;
        let mut removed = None;
        match link {
            Link::Show(code) => sheet::sheet(ctx, &t, id, &mut open, |ui| {
                if linked_now {
                    sheet::title(ui, &t, "Linked");
                    sheet::message(ui, &t, "Listening history and settings are syncing now.", 15.);
                    ui.add_space(8.);
                    if wide_button(ui, &t, "Done", true) {
                        st.closing = true;
                    }
                    return;
                }
                sheet::title(ui, &t, "Link a device");
                sheet::message(ui, &t, &format!("On your computer, open Settings › Your devices and press Link. Then scan the code with this {}'s camera.", crate::remote::device_word()), 15.);
                status_row(ui, &t);
                ui.add_space(4.);
                if let Some(c) = paste_row(ui, &t) {
                    pairing = Some(c);
                }
                sheet::divider(ui, &t);
                let title = format!("Show this {}'s code", crate::remote::device_word());
                let row = sheet::Item::new(&title).desc("To link from another phone or a computer").icon(icon!("mlink"));
                if sheet::row(ui, &t, &row, st.own_code).clicked() {
                    st.own_code = !st.own_code;
                }
                if st.own_code {
                    own_code(ui, &t, code);
                }
            }),
            Link::Enter(_) => sheet::sheet(ctx, &t, id, &mut open, |ui| {
                sheet::title(ui, &t, "Enter a code");
                sheet::message(ui, &t, "Paste the code or link shown on your other device.", 15.);
                if let Some(c) = paste_row(ui, &t) {
                    pairing = Some(c);
                }
            }),
            Link::Unlink => {
                if sheet::confirm_sheet(ctx, &t, id, &mut open, "Unlink this device?", "Your history and settings stay on this device. Link again with a new code to resume.", "Unlink", crate::modal::Kind::Danger) == Some(true) {
                    crate::sync::unlink();
                }
            }
            Link::Remove(d) => {
                if sheet::confirm_sheet(ctx, &t, id, &mut open, &format!("Unlink {}?", d.name), &remove_text(d), "Unlink", crate::modal::Kind::Danger) == Some(true) {
                    removed = Some(d.clone());
                }
            }
            Link::Confirm(code) => {
                if sheet::confirm_sheet(ctx, &t, id, &mut open, "Link this device?", "Your listening history and settings will sync with the device that showed this code.", "Link", crate::modal::Kind::Primary) == Some(true) {
                    pairing = Some(code.clone());
                }
            }
            Link::Terms => sheet::full_sheet(ctx, &t, id, &mut open, false, false, |ui| {
                sheet::title(ui, &t, "Terms & privacy");
                ui.add_space(4.);
                terms(ui, &t, 16., 15.);
                ui.add_space(12.);
            }),
        }
        if let Some(c) = pairing {
            // A pasted code stays open on failure so it can be fixed.
            if pair(&c) || matches!(link, Link::Confirm(_)) {
                open = false;
            }
        }
        if !open {
            st.closing = true;
        }
        if let Some(d) = removed {
            self.unlink_other(&d);
        }
        false
    }
}

/// What unlinking `d` does, and who else it takes along.
fn remove_text(d: &crate::sync::Known) -> String {
    let old: Vec<String> = crate::sync::known().into_iter().filter(|k| k.dev != d.dev && !k.follows()).map(|k| k.name).collect();
    let mut s = "It stops syncing, and can't read anything your devices share from now on, even if it is lost or offline. What it already has stays on it.".to_string();
    if !old.is_empty() {
        s += &format!(" {} on an older Serafin and will need linking again.", if let [one] = &old[..] { format!("{one} is") } else { format!("{} are", old.join(" and ")) });
    }
    s
}

/// The terms text: `**line**` headings, paragraphs between.
fn terms(ui: &mut Ui, t: &crate::theme::Theme, head: f32, body: f32) {
    for line in crate::settings::TERMS.lines() {
        match line.strip_prefix("**").and_then(|l| l.strip_suffix("**")) {
            Some(h) => {
                ui.add_space(10.);
                ui.label(RichText::new(h).font(font_w(head, Weight::Bold)).color(t.tx));
                ui.add_space(2.);
            }
            None if !line.is_empty() => {
                ui.label(RichText::new(line).font(font(body)).color(t.tm));
            }
            None => {}
        }
    }
}

fn status_row(ui: &mut Ui, t: &crate::theme::Theme) {
    let (dot, text, busy) = status(t);
    let a = if busy {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        0.45 + 0.55 * (ui.input(|i| i.time) as f32 * 3.).sin().abs()
    } else {
        1.
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    ui.painter().circle_filled(pos2(r.min.x + 9., r.center().y), 5., dot.gamma_multiply(a));
    trunc(ui.painter(), pos2(r.min.x + 22., r.center().y), r.width() - 26., &text, font(14.), t.tm);
}

/// A pill field and a Link button, like the party sheet's join row. Some(code) when Link is pressed with something in it.
fn paste_row(ui: &mut Ui, t: &crate::theme::Theme) -> Option<String> {
    let id = Id::NULL.with("link-paste");
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
    let bw = 84.;
    let field = Rect::from_min_max(r.min, pos2(r.max.x - bw - 8., r.max.y));
    ui.painter().rect_filled(field, 24., t.s3);
    let te = ui.put(
        field.shrink2(vec2(18., 0.)),
        egui::TextEdit::singleline(&mut text).frame(egui::Frame::NONE).font(font(16.)).text_color(t.tx).align(egui::Align2::LEFT_CENTER)
            .hint_text(RichText::new("Paste a code or link").color(t.tm)).desired_width(field.width() - 36.),
    );
    crate::phone::ime::bind(ui.ctx(), &te, &mut text);
    let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let go = Rect::from_min_max(pos2(r.max.x - bw, r.min.y), r.max);
    let hit = (sheet::button(ui, "Link", t.axc, t.tx, go) || enter) && !text.trim().is_empty();
    let out = hit.then(|| text.trim().to_string());
    ui.data_mut(|d| d.insert_temp(id, if hit { String::new() } else { text }));
    out
}

/// This phone's code as a QR, the grouped text and a Copy button.
fn own_code(ui: &mut Ui, t: &crate::theme::Theme, code: &str) {
    ui.add_space(8.);
    let size = 200f32.min(ui.available_width());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), size), Sense::hover());
    let ppp = ui.ctx().pixels_per_point();
    let side = modal::paint_qr(ui.painter(), ppp, &crate::sync::link_url(code), pos2(r.center().x - size / 2., r.min.y), size);
    let _ = side;
    ui.add_space(10.);
    let g = ui.painter().layout(groups(code), egui::FontId::monospace(14.), t.tm, ui.available_width() - 8.);
    let (gr, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 12.), Sense::hover());
    ui.painter().galley(pos2(gr.center().x - g.size().x / 2., gr.min.y), g, t.tm);
    if wide_button(ui, t, "Copy code", false) {
        ui.ctx().copy_text(code.into());
        crate::toast::info("Code copied");
    }
}

fn wide_button(ui: &mut Ui, t: &crate::theme::Theme, label: &str, primary: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
    let bg = if primary { t.axc } else { t.s3 };
    sheet::button(ui, label, bg, t.tx, r)
}
