//! Phone UI: the party. Top-bar bubbles pill (the desktop's, via `App::party_button`), the room strip for the player, and the
//! room / start / end sheets. Mockup: `roomSheet`, `startSheet`, `endSheet`, `.room`, `refreshParty`.

use super::sheet::{self, button, message, title};
use crate::app::App;
use crate::gfx::{font, font_w, icon, trunc, Weight};
use crate::party::{Closed, MAX};
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Rect, Sense, Ui};

/// Height of the room strip in the player.
pub const ROOM_H: f32 = 52.;
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xc3, 0x6e);
const ROSE: Color32 = Color32::from_rgb(0xff, 0x9f, 0xb4);
const CREAM: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xf0);
const INK: Color32 = Color32::from_rgb(0x1a, 0x12, 0x14);

#[derive(Default)]
pub struct PartyUi {
    pub sheet: bool,
    pub end: bool,
    /// Code typed in the start sheet.
    code: String,
    /// The nudge was counted for this player opening.
    counted: bool,
}

type Act = Box<dyn FnOnce(&mut App)>;

/// Opens the room sheet (or, outside a party, the start / join sheet).
pub fn open_room_sheet(app: &mut App) {
    app.phone.party.sheet = true;
}

/// A pasted or typed party code: 8 letters and digits (a dash in the middle is fine), at least one of each.
pub fn is_code(s: &str) -> bool {
    let s = s.trim();
    let ok = s.len() >= 8 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && s.chars().filter(|c| *c != '-').count() == 8;
    ok && s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_alphabetic())
}

/// "Seen twice, then gone": whether the "Listen together" nudge still shows.
fn nudge(ctx: &Context) -> (u8, bool) {
    ctx.data_mut(|d| d.get_persisted::<(u8, bool)>(Id::NULL.with("party-nudge"))).unwrap_or((0, false))
}

fn set_nudge(ctx: &Context, v: (u8, bool)) {
    ctx.data_mut(|d| d.insert_persisted(Id::NULL.with("party-nudge"), v));
}

impl App {
    /// The bubbles pill, or the party button while alone, with its right edge at `right`. A tap opens the sheet.
    pub(crate) fn phone_party_pill(&mut self, ui: &mut Ui, right: f32, cy: f32) {
        self.party_button(ui, right, cy, false);
        self.party_open = None;
        let hit = Rect::from_center_size(self.party_btn.center(), vec2(self.party_btn.width().max(48.) + 4., 48.));
        if ui.interact(hit, ui.scope_id().with("party-hit"), Sense::click()).clicked() {
            open_room_sheet(self);
        }
    }

    /// Join row at the top of the search results while the typed text looks like a party code.
    pub(crate) fn phone_code_row(&mut self, ui: &mut Ui, rect: Rect) {
        let code = self.phone.dock.q.trim().to_uppercase();
        let t = self.t;
        let row = Rect::from_min_size(rect.min + vec2(16., 6.), vec2(rect.width() - 32., 60.));
        let hit = ui.interact(row, ui.scope_id().with("code-row"), Sense::click());
        let p = ui.painter();
        if hit.is_pointer_button_down_on() {
            p.rect_filled(row, 16., Color32::from_white_alpha(18));
        }
        let ic = Rect::from_min_size(row.min + vec2(0., 6.), vec2(48., 48.));
        p.rect_filled(ic, 10., t.axc);
        icon(ui, icon!("party"), ic.center(), 24., t.tx);
        let tx = ic.max.x + 12.;
        trunc(p, pos2(tx, row.center().y - 9.), row.max.x - tx - 90., &format!("Join party {code}"), font_w(15., Weight::Semi), t.tx);
        trunc(p, pos2(tx, row.center().y + 10.), row.max.x - tx - 90., if self.party.room.is_some() { "Leaves your current party" } else { "Listen together" }, font(13.), t.tm);
        let jb = Rect::from_center_size(pos2(row.max.x - 30., row.center().y), vec2(60., 36.));
        p.rect_filled(jb, 18., CREAM);
        p.text(jb.center(), Align2::CENTER_CENTER, "Join", font_w(14., Weight::Semi), INK);
        if hit.clicked() {
            let (name, av, ctx) = (self.party_name(), self.my_avatar(), ui.ctx().clone());
            if self.party.room.is_some() {
                self.party.leave();
            }
            self.party.join(&ctx, &code, &name, &av);
            self.phone.dock.q.clear();
            self.phone_search_open(false);
            self.phone.party.sheet = true;
        }
    }

    /// The room strip for the expanded player: listeners and sync state while in a party (tap: room sheet), else the dismissible
    /// "Listen together" nudge (shown twice). Returns the height it needs, 0 when nothing shows.
    pub fn room_strip(&mut self, ui: &mut Ui, rect: Rect) -> f32 {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let r = Rect::from_min_size(rect.min, vec2(rect.width(), ROOM_H));
        let (seen, off) = nudge(&ctx);
        let room = self.party.room.as_ref();
        if room.is_none() && (off || seen >= 2) {
            return 0.;
        }
        let hit = ui.interact(r, ui.scope_id().with("room-strip"), Sense::click());
        let p = ui.painter().clone();
        p.rect_filled(r, 20., Color32::from_black_alpha(if hit.is_pointer_button_down_on() { 0x66 } else { 0x44 }));
        match room {
            Some(room) => {
                let live: Vec<(String, String, String)> = room.members.iter().filter(|m| m.connected).map(|m| (m.id.clone(), m.name.clone(), if m.avatar.is_empty() && m.id == room.me { self.my_avatar() } else { m.avatar.clone() })).collect();
                let n = live.len();
                let syncing: Vec<&str> = room.members.iter().filter(|m| m.connected && room.waiting.contains(&m.id)).map(|m| m.name.as_str()).collect();
                let line = if syncing.is_empty() { format!("{n} listening · all in sync") } else { format!("{n} listening · {} syncing…", syncing.join(", ")) };
                let mut x = r.min.x + 14. + 16.;
                for (i, (_, name, pic)) in live.iter().take(5).enumerate() {
                    let c = pos2(x + i as f32 * 25., r.center().y);
                    p.circle_filled(c, 17.5, Color32::from_rgb(0x2c, 0x22, 0x24));
                    self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), c, 16., Some(name));
                }
                x += (live.len().min(5) as f32 - 1.) * 25. + 16. + 12.;
                trunc(&p, pos2(x, r.center().y - 9.), r.max.x - x - 40., "Listening party", font_w(15., Weight::Bold), t.tx);
                trunc(&p, pos2(x, r.center().y + 10.), r.max.x - x - 40., &line, font(12.5), t.tm);
                p.text(pos2(r.max.x - 18., r.center().y), Align2::CENTER_CENTER, "›", font(22.), t.tm);
            }
            None => {
                p.rect_stroke(r, 20., egui::Stroke::new(1., Color32::from_white_alpha(34)), egui::StrokeKind::Inside);
                let c = pos2(r.min.x + 14. + 18., r.center().y);
                p.circle_filled(c, 18., Color32::from_white_alpha(20));
                icon(ui, icon!("party"), c, 22., t.tm);
                let x = c.x + 18. + 12.;
                trunc(&p, pos2(x, r.center().y - 9.), r.max.x - x - 56., "Listen together", font_w(15., Weight::Bold), t.tx);
                trunc(&p, pos2(x, r.center().y + 10.), r.max.x - x - 56., "Start a room or join with a code", font(12.5), t.tm);
                let x_btn = Rect::from_center_size(pos2(r.max.x - 26., r.center().y), vec2(44., 44.));
                icon(ui, icon!("x"), x_btn.center(), 18., t.tm);
                if ui.interact(x_btn, ui.scope_id().with("nudge-x"), Sense::click()).clicked() {
                    set_nudge(&ctx, (seen, true));
                    crate::toast::info("Hidden. You can still start a party from the top bar");
                    return 0.;
                }
                if !self.phone.party.counted {
                    self.phone.party.counted = true;
                    set_nudge(&ctx, (seen + 1, off));
                }
            }
        }
        if hit.clicked() {
            open_room_sheet(self);
        }
        ROOM_H + 8.
    }

    /// Room / start / join sheet and the end-party confirmation. Call every frame from the shell.
    pub(crate) fn phone_party_sheets(&mut self, ctx: &Context) {
        let t = self.t;
        if self.phone.anim.is_mini() {
            self.phone.party.counted = false;
        }
        let mut open = self.phone.party.sheet;
        let mut act: Option<Act> = None;
        sheet::sheet(ctx, &t, "party", &mut open, |ui| act = self.party_sheet(ui, &t));
        self.phone.party.sheet = open;
        if let Some(f) = act {
            f(self);
        }
        let others = self.party.room.as_ref().map_or(0, |r| r.members.iter().filter(|m| m.connected && m.id != r.me).count());
        let msg = format!("This ends the party for {others} other{}.", if others == 1 { "" } else { "s" });
        let mut end = self.phone.party.end;
        if let Some(yes) = sheet::confirm_sheet(ctx, &t, "party-end", &mut end, "End the party?", &msg, "End party") {
            if yes {
                self.party.leave();
                crate::toast::info("Party ended");
            }
        }
        self.phone.party.end = end;
    }

    fn party_sheet(&mut self, ui: &mut Ui, t: &Theme) -> Option<Act> {
        let ctx = ui.ctx().clone();
        let mut act: Option<Act> = None;
        let w = ui.available_width();
        let busy = self.party.busy();
        let blocked = busy.is_some() || self.sp.busy;
        let (name, av) = (self.party_name(), self.my_avatar());
        if let Some(room) = &self.party.room {
            let host = room.is_host();
            let n = room.members.iter().filter(|m| m.connected).count();
            title(ui, t, "Listening party");
            let sub = if self.party.reconnecting { "Reconnecting…".to_string() } else if host { format!("You're hosting · {n} of {MAX}") } else { format!("{n} of {MAX} listening") };
            message(ui, t, &sub, 14.);
            // Code card.
            let (c, _) = ui.allocate_exact_size(vec2(w, 72.), Sense::hover());
            let p = ui.painter();
            p.rect_filled(c, 16., t.s1);
            let left = (MAX as usize).saturating_sub(room.members.len());
            p.text(c.min + vec2(16., 20.), Align2::LEFT_CENTER, if left == 0 { "PARTY CODE · FULL".to_string() } else { format!("PARTY CODE · {left} LEFT") }, font_w(11., Weight::Semi), t.tm);
            p.text(c.min + vec2(16., 46.), Align2::LEFT_CENTER, &room.code, egui::FontId::monospace(19.), t.tx);
            let copy = Rect::from_center_size(pos2(c.max.x - 12. - 35., c.center().y), vec2(70., 38.));
            if button_small(ui, "Copy", t.s3, t.tx, copy) {
                ctx.copy_text(room.code.clone());
                crate::toast::info("Code copied");
            }
            ui.add_space(8.);
            if host && !room.requests.is_empty() {
                label(ui, t, "Wants to join");
                for (id, who, pic) in room.requests.iter().take(5) {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 60.), Sense::hover());
                    self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), pos2(r.min.x + 24., r.center().y), 20., Some(who));
                    let (yes, no) = (Rect::from_center_size(pos2(r.max.x - 30. - 22. - 6., r.center().y), vec2(78., 36.)), Rect::from_center_size(pos2(r.max.x - 22., r.center().y), vec2(44., 44.)));
                    trunc(ui.painter(), pos2(r.min.x + 56., r.center().y - 9.), yes.min.x - r.min.x - 62., who, font_w(16., Weight::Medium), t.tx);
                    trunc(ui.painter(), pos2(r.min.x + 56., r.center().y + 10.), yes.min.x - r.min.x - 62., "Asked to join", font(13.), t.tm);
                    if button_small(ui, "Let in", CREAM, INK, yes) {
                        let id = id.clone();
                        act = Some(Box::new(move |a: &mut App| a.party.answer_join(&id, true)));
                    }
                    icon(ui, icon!("x"), no.center(), 18., t.tm);
                    if ui.interact(no, ui.scope_id().with(("no", id)), Sense::click()).clicked() {
                        let id = id.clone();
                        act = Some(Box::new(move |a: &mut App| a.party.answer_join(&id, false)));
                    }
                }
            }
            label(ui, t, "Listeners");
            for m in &room.members {
                let you = m.id == room.me;
                let (r, _) = ui.allocate_exact_size(vec2(w, 60.), Sense::hover());
                let c = pos2(r.min.x + 24., r.center().y);
                let pic = if m.avatar.is_empty() && you { av.as_str() } else { m.avatar.as_str() };
                if m.connected {
                    self.avatar(ui, Some(pic).filter(|u| !u.is_empty()), c, 20., Some(&m.name));
                } else {
                    ui.painter().circle_filled(c, 20., t.s3);
                    ui.painter().text(c, Align2::CENTER_CENTER, m.name.chars().next().unwrap_or('?').to_uppercase().to_string(), font_w(15., Weight::Semi), t.tf);
                }
                let (state, col) = if !m.connected {
                    ("Offline".to_string(), t.tm)
                } else if room.waiting.contains(&m.id) {
                    ("Syncing…".to_string(), AMBER)
                } else if you && !host && self.party.stray() {
                    ("Out of sync".to_string(), ROSE)
                } else if let Some((_, ms)) = room.drifting.iter().find(|d| d.0 == m.id && m.id != room.host_id) {
                    (format!("Out of sync ({:+.1}s)", *ms as f32 / 1000.), ROSE)
                } else {
                    ("Synced".to_string(), t.tm)
                };
                let kick = host && !you;
                let tw = r.width() - 56. - if kick { 48. } else { 24. };
                let nm = format!("{}{}", if m.id == room.host_id { "♛ " } else { "" }, if you { "You".to_string() } else { m.name.clone() });
                trunc(ui.painter(), pos2(r.min.x + 56., r.center().y - 9.), tw, &nm, font_w(16., Weight::Medium), if m.connected { t.tx } else { t.tm });
                trunc(ui.painter(), pos2(r.min.x + 56., r.center().y + 10.), tw, &state, font(13.), col);
                if kick {
                    let x = Rect::from_center_size(pos2(r.max.x - 22., r.center().y), vec2(44., 44.));
                    icon(ui, icon!("x"), x.center(), 18., t.tm);
                    if ui.interact(x, ui.scope_id().with(("kick", &m.id)), Sense::click()).clicked() {
                        let id = m.id.clone();
                        act = Some(Box::new(move |a: &mut App| a.party.kick(&id)));
                    }
                }
            }
            if !self.opts.party_auto_sync && !host && (self.party.stray() || room.drifting.iter().any(|d| d.0 == room.me)) {
                ui.add_space(6.);
                let (r, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
                if button(ui, "Sync with the host", t.s3, t.tx, r) {
                    act = Some(Box::new(|a: &mut App| a.party.resync()));
                }
            }
            if host {
                ui.add_space(8.);
                let (r, _) = ui.allocate_exact_size(vec2(w, 56.), Sense::hover());
                ui.painter().rect_filled(r, 16., t.s1);
                ui.painter().text(r.left_center() + vec2(16., 0.), Align2::LEFT_CENTER, "Let people in automatically", font_w(15., Weight::Medium), t.tx);
                let mut on = self.opts.party_auto_accept;
                if crate::settings::toggle(ui, t, "phone-party-auto", r.max.x - 16., r.center().y, &mut on) {
                    act = Some(Box::new(move |a: &mut App| a.opts.party_auto_accept = on));
                }
            }
            ui.add_space(14.);
            let others = room.members.iter().filter(|m| m.connected && m.id != room.me).count();
            let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
            if button(ui, if host { "End party" } else { "Leave party" }, Color32::from_rgb(0x7a, 0x2a, 0x36), t.tx, r) {
                act = Some(Box::new(move |a: &mut App| {
                    a.phone.party.sheet = false;
                    if host && others > 0 {
                        a.phone.party.end = true;
                    } else if host {
                        a.party.leave();
                    } else {
                        a.party.close(Closed::Left);
                    }
                }));
            }
            return act;
        }
        if let Some((host, pos, pic)) = self.party.pending.clone() {
            title(ui, t, "Waiting for the host");
            let (r, _) = ui.allocate_exact_size(vec2(w, 72.), Sense::hover());
            ui.painter().rect_filled(r, 16., t.s1);
            self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), pos2(r.min.x + 14. + 26., r.center().y), 26., Some(&host));
            trunc(ui.painter(), pos2(r.min.x + 92., r.center().y - 9.), w - 104., &host, font_w(16., Weight::Bold), t.tx);
            trunc(ui.painter(), pos2(r.min.x + 92., r.center().y + 10.), w - 104., &if pos > 1 { format!("Host · number {pos} in line") } else { "Host · hasn't answered yet".to_string() }, font(13.), t.tm);
            ui.add_space(12.);
            let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
            if button(ui, "Cancel request", t.s3, t.tx, r) {
                act = Some(Box::new(|a: &mut App| a.party.leave()));
            }
            return act;
        }
        if let Some(closed) = self.party.closed.clone() {
            let (head, body, retry) = match closed {
                Closed::Refused(_) => ("Request declined", String::new(), false),
                Closed::Full => ("This party is full", format!("{MAX} of {MAX} are listening."), false),
                Closed::Unreachable => ("Can't reach the party server", String::new(), true),
                Closed::Removed => ("You were removed", String::new(), false),
                Closed::Ended => ("The party has ended", String::new(), false),
                Closed::Left => ("You left the party", String::new(), false),
                Closed::Other(m) => ("Something went wrong", m, true),
            };
            title(ui, t, head);
            if !body.is_empty() {
                message(ui, t, &body, 15.);
            }
            ui.add_space(8.);
            let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
            if button(ui, if retry { "Try again" } else { "Join another party" }, CREAM, INK, r) {
                act = Some(Box::new(|a: &mut App| a.party.closed = None));
            }
            if !retry {
                ui.add_space(8.);
                let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
                if button(ui, "Start your own", t.s3, t.tx, r) {
                    let (n, c, a2) = (name.clone(), ctx.clone(), av.clone());
                    act = Some(Box::new(move |a: &mut App| a.party.create(&c, &n, &a2)));
                }
            }
            return act;
        }
        // Not in a party.
        title(ui, t, "Listen together");
        message(ui, t, &format!("Make a room and listen with up to {MAX} people. Everyone can add songs and control playback, and it all stays in step."), 15.);
        ui.add_space(6.);
        let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
        if button(ui, if busy == Some(false) { "Starting…" } else { "Start a party" }, if blocked { t.s3 } else { t.axc }, t.tx, r) && !blocked {
            let (n, c, a2) = (name.clone(), ctx.clone(), av.clone());
            act = Some(Box::new(move |a: &mut App| {
                a.party.create(&c, &n, &a2);
                crate::toast::info("Starting a party…");
            }));
        }
        label(ui, t, "Or join one");
        let (r, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
        let jw = 84.;
        let field = Rect::from_min_max(r.min, pos2(r.max.x - jw - 8., r.max.y));
        ui.painter().rect_filled(field, 24., t.s1);
        let te = ui.put(field.shrink2(vec2(18., 0.)), egui::TextEdit::singleline(&mut self.phone.party.code).frame(egui::Frame::NONE).font(font(16.)).text_color(t.tx)
            .align(egui::Align2::LEFT_CENTER).hint_text(egui::RichText::new("Enter a party code or link").color(t.tm)).desired_width(field.width() - 36.));
        let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let go = Rect::from_min_max(pos2(r.max.x - jw, r.min.y), r.max);
        if (button(ui, if busy == Some(true) { "Joining…" } else { "Join" }, CREAM, INK, go) || enter) && !self.phone.party.code.trim().is_empty() && !blocked {
            let (n, c, a2, code) = (name, ctx.clone(), av, self.phone.party.code.clone());
            act = Some(Box::new(move |a: &mut App| {
                a.party.join(&c, &code, &n, &a2);
                a.phone.party.code.clear();
            }));
        }
        act
    }
}

fn label(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_space(10.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
    ui.painter().text(r.left_center() + vec2(4., 0.), Align2::LEFT_CENTER, text.to_uppercase(), font_w(11., Weight::Semi), t.tm);
}

/// Small pill button (the sheet's own are 52 high).
fn button_small(ui: &mut Ui, text: &str, bg: Color32, fg: Color32, r: Rect) -> bool {
    let hit = crate::gfx::press(ui, ("pbtn", text, r.min.x as i32), r);
    ui.painter().rect_filled(r, r.height() / 2., bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font_w(13., Weight::Semi), fg);
    hit.clicked()
}
