//! Phone UI: the party. The room strip for the player and the room / start / end sheets.
//! Mockup: `roomSheet`, `startSheet`, `endSheet`, `.room`, `refreshParty`.

use super::sheet::{self, button, message, title};
use crate::app::{App, PlayerView};
use crate::gfx::{bezier, blur_galley, font, font_w, icon, reduced_motion, trunc, tween, Weight};
use crate::party::{Closed, MemberStatus, MAX, REACTIONS};
use crate::theme::Theme;
use eframe::egui::{self, lerp, pos2, vec2, Align2, Color32, Context, Id, Rect, Sense, Ui};

/// Height of the room strip in the player.
pub const ROOM_H: f32 = 44.;
/// Gap between the lyrics peek pill and the party pill when both are shown (matches the bottom dock).
const PILL_GAP: f32 = 10.;
const LYR_DUR: f32 = 0.35;
const BUBBLE_SCALE: f32 = 1.15;
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xc3, 0x6e);
const ROSE: Color32 = Color32::from_rgb(0xff, 0x9f, 0xb4);
const CREAM: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xf0);
const INK: Color32 = Color32::from_rgb(0x1a, 0x12, 0x14);

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn dock_ease(x: f32) -> f32 {
    bezier(0.3, 0.9, 0.25, 1., x)
}

fn lyr_ease(x: f32) -> f32 {
    bezier(0.41, 0., 0.12, 0.99, x)
}

#[derive(Default)]
struct LyricsPeekAnim {
    key: String,
    cur: Option<usize>,
    /// Lines on their way out.
    out: Vec<Gone>,
    back: bool,
    t0: f64,
    shown: bool,
    pan: f32,
}

/// A line leaving the peek: where it left from and is going (in travel heights), its alpha and blur then, when, and its pan.
#[derive(Clone, Copy)]
struct Gone {
    line: Option<usize>,
    from: f32,
    to: f32,
    a: f32,
    sigma: f32,
    t0: f64,
    pan: f32,
}

#[derive(Default)]
pub struct PartyUi {
    pub sheet: bool,
    pub end: bool,
    /// Code typed in the start sheet.
    code: String,
    /// The nudge was counted for this player opening.
    counted: bool,
    /// Animated visibility of the lyrics peek pill (0..1), so opening the lyrics page fades/collapses it smoothly.
    lyr_vis: f32,
    peek: LyricsPeekAnim,
}

type Act = Box<dyn FnOnce(&mut App)>;

/// Opens the room sheet (or, outside a party, the start / join sheet).
pub fn open_room_sheet(app: &mut App) {
    app.phone.party.sheet = true;
}

/// A pasted party invite: the link or the bare 64-hex secret.
pub fn is_code(s: &str) -> bool {
    crate::party::parse_invite(s).is_some()
}

/// "Seen twice, then gone": whether the "Listen together" nudge still shows.
fn nudge(ctx: &Context) -> (u8, bool) {
    ctx.data_mut(|d| d.get_persisted::<(u8, bool)>(Id::NULL.with("party-nudge"))).unwrap_or((0, false))
}

fn set_nudge(ctx: &Context, v: (u8, bool)) {
    ctx.data_mut(|d| d.insert_persisted(Id::NULL.with("party-nudge"), v));
}

impl App {
    /// Join row at the top of the search results while the typed text is a party invite.
    pub(crate) fn phone_code_row(&mut self, ui: &mut Ui, rect: Rect) {
        let code = self.phone.dock.q.trim().to_string();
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
        trunc(p, pos2(tx, row.center().y - 9.), row.max.x - tx - 90., "Join this party", font_w(15., Weight::Semi), t.tx);
        trunc(p, pos2(tx, row.center().y + 10.), row.max.x - tx - 90., if self.party.room.is_some() { "Leaves your current party" } else { "Listen together" }, font(13.), t.tm);
        let jb = Rect::from_center_size(pos2(row.max.x - 30., row.center().y), vec2(60., 36.));
        let join_hit = super::liquid::pill_button(ui, &t, "code-row-join", jb, "Join", super::liquid::MaterialKind::Regular, Some(CREAM), INK, 14.);
        if hit.clicked() || join_hit.clicked() {
            let (name, av, ctx) = (self.party_name(), self.party_avatar(), ui.ctx().clone());
            if self.party.room.is_some() {
                self.party.leave();
            }
            self.party.join(&ctx, &code, &name, &av);
            self.phone.dock.q.clear();
            self.phone_search_open(false);
            self.phone.party.sheet = true;
        }
    }

    /// Whether the lyrics peek pill is applicable (synced lyrics available and not already in the lyrics view).
    fn lyrics_peek_applicable(&self) -> bool {
        let open = self.view == PlayerView::Lyrics;
        !open && self.pl.lyrics_now().is_ok_and(|l| l.synced && !l.lines.is_empty())
    }

    /// Whether the party pill is applicable (in a room, or the "Listen together" nudge hasn't been dismissed/exhausted).
    pub(crate) fn party_strip_applicable(&self, ctx: &Context) -> bool {
        if self.party.room.is_some() {
            return true;
        }
        let (seen, off) = nudge(ctx);
        !off && seen < 2
    }

    /// The player strip above the scrubber: lyrics peek on the left and party on the right, each shown only when applicable.
    /// When both apply, lyrics peek fills the left and the party sits compact on the right (avatar cluster in a room, icon otherwise);
    /// tapping either opens its view/sheet immediately without toggling the layout.
    pub fn room_strip(&mut self, ui: &mut Ui, rect: Rect) -> f32 {
        let ctx = ui.ctx().clone();
        let want_lyr = self.lyrics_peek_applicable();
        let has_party = self.party_strip_applicable(&ctx);
        let lyr_vis = tween(&ctx, Id::NULL.with("strip-lyr-vis"), want_lyr as u8 as f32, 0.32, dock_ease).clamp(0., 1.);
        self.phone.party.lyr_vis = lyr_vis;
        if lyr_vis <= 0.01 {
            self.phone.party.peek.shown = false;
        }
        if lyr_vis <= 0.01 && !has_party {
            return 0.;
        }
        let r = Rect::from_min_size(rect.min, vec2(rect.width(), ROOM_H));
        let (lyr_slot, party_slot) = match (lyr_vis > 0.01, has_party) {
            (true, true) => {
                let compact_w = self.party_compact_w(&ctx);
                let w = r.width();
                let dual_lyr_w = (w - compact_w - PILL_GAP).max(0.);
                let dual_party_x = w - compact_w;
                let lyr_r = Rect::from_min_size(r.min, vec2(dual_lyr_w * lyr_vis, ROOM_H));
                let party_r = Rect::from_min_max(pos2(r.min.x + mix(0., dual_party_x, lyr_vis), r.min.y), r.max);
                (Some((lyr_r, dual_lyr_w, lyr_vis, false)), Some((party_r, 1. - lyr_vis)))
            }
            (true, false) => {
                let dy = (1. - lyr_vis) * 8.;
                (Some((r.translate(vec2(0., dy)), r.width(), lyr_vis, true)), None)
            }
            (false, true) => (None, Some((r, 1.))),
            (false, false) => return 0.,
        };
        if let Some((lr, steady_w, vis, solo)) = lyr_slot {
            self.lyrics_peek_pill(ui, lr, steady_w, vis, solo, want_lyr);
        }
        if let Some((pr, exp)) = party_slot {
            self.party_strip_pill(ui, pr, exp);
        }
        ROOM_H + 12.
    }

    fn party_bubble_bounds(&self, ctx: &Context) -> (f32, f32, bool) {
        let alone = self.party.room.is_some() && self.party.faces.iter().filter(|f| !f.gone).count() <= 1;
        let here = self.party.faces.iter().filter(|f| !f.gone).map(|f| f.at);
        let (x0, w) = crate::party_bubbles::capsule(here.chain(alone.then_some(crate::party_bubbles::SPACE)));
        let secs = if reduced_motion() { 0. } else { 0.42 };
        let spring = |x| bezier(0.3, 1.25, 0.5, 1., x);
        let x0 = tween(ctx, Id::NULL.with("strip-party-bx0"), x0, secs, spring);
        let w = tween(ctx, Id::NULL.with("strip-party-bw"), w, secs, spring);
        (x0, w, alone)
    }

    fn party_compact_w(&self, ctx: &Context) -> f32 {
        match self.party.room.as_ref() {
            Some(_) => {
                let (_, bw, _) = self.party_bubble_bounds(ctx);
                (bw * BUBBLE_SCALE + 10.).max(ROOM_H)
            }
            None => ROOM_H,
        }
    }

    fn lyrics_peek_pill(&mut self, ui: &mut Ui, r: Rect, steady_w: f32, vis: f32, solo: bool, interactive: bool) {
        if r.width() < 4. || vis <= 0.01 {
            return;
        }
        let t = self.t;
        let ctx = ui.ctx().clone();
        let hit = interactive.then(|| ui.interact(r, ui.scope_id().with("lyrics-peek"), Sense::click()));
        let gel = hit.as_ref().map(|h| super::liquid::PressEffect::update(ui, h, 1.0));
        let body = gel.as_ref().map_or(r, |g| g.rect);
        let base_op = ui.opacity();
        let steady_avail = (steady_w - (ROOM_H - 4.) - 14.).max(8.);
        ui.scope(|ui| {
            ui.set_opacity(base_op * vis);
            let from_pill = if solo && vis < 0.999 { Some(crate::gfx::mark(ui)) } else { None };
            let p = ui.painter().clone();
            paint_pill(&p, &t, body, ui.opacity(), gel.as_ref());
            let cy = r.center().y;
            if r.width() >= ROOM_H * 0.55 {
                icon(ui, icon!("mnote"), pos2(r.min.x + ROOM_H * 0.5, cy), 18., t.tx);
            }

            let content_a = ((vis - 0.35) / 0.65).clamp(0., 1.);
            if content_a > 0.01 {
                let text_clip = Rect::from_min_max(pos2(r.min.x + ROOM_H - 4., r.min.y + 2.), pos2(r.max.x - 14., r.max.y - 2.));
                if text_clip.width() > 8. {
                    let lp = p.with_clip_rect(text_clip.intersect(p.clip_rect()));
                    let pos = self.pl.pos;
                    let dur = self.pl.dur();
                    let playing = self.pl.playing;
                    let vid = self.pl.song().map_or("", |s| s.vid());
                    if let Ok(l) = self.pl.lyrics_now() {
                        let bg = |i: usize| l.voices.get(i).is_some_and(|v| v.bg);
                        let cur = (0..l.lines.len()).rfind(|&i| !bg(i) && l.lines[i].0 <= pos);
                        let now = ctx.input(|i| i.time);
                        let dt = ctx.input(|i| i.unstable_dt).min(0.1);
                        let key = format!("{vid}:{}:{}", l.provider, l.lines.len());
                        let pk = &mut self.phone.party.peek;
                        if pk.key != key || !pk.shown {
                            *pk = LyricsPeekAnim { key, cur, out: vec![], back: false, t0: f64::NEG_INFINITY, shown: true, pan: -1. };
                        } else if pk.cur != cur {
                            // Where the line on show has got to: it leaves from there.
                            let ek = if reduced_motion() { 1. } else { lyr_ease(((now - pk.t0) as f32 / LYR_DUR).clamp(0., 1.)) };
                            let was = if pk.back { -1. } else { 1. };
                            pk.back = match (cur, pk.cur) {
                                (Some(c), Some(pr)) => c < pr,
                                (None, Some(_)) => true,
                                _ => false,
                            };
                            let to = if pk.back { 1. } else { -1. };
                            pk.out.push(Gone { line: pk.cur, from: was * (1. - ek), to, a: lerp(crate::gfx::UNSUNG..=1., ek), sigma: (1. - ek) * 1.2, t0: now, pan: pk.pan });
                            pk.cur = cur;
                            pk.t0 = now;
                            pk.pan = 0.;
                        }
                        let still = reduced_motion();
                        let k = if still { 1. } else { ((now - pk.t0) as f32 / LYR_DUR).clamp(0., 1.) };
                        let ek = lyr_ease(k);
                        pk.out.retain(|g| !still && ((now - g.t0) as f32) < LYR_DUR);
                        if k < 1. || !pk.out.is_empty() {
                            ctx.request_repaint();
                        }
                        let dir = if pk.back { -1. } else { 1. };
                        let travel = ROOM_H * 0.55;
                        let layer = ui.layer_id();
                        let settled = vis >= 0.99;

                        let draw_line = |idx: Option<usize>, dy: f32, a: f32, sigma: f32, is_cur: bool, pan: &mut f32, prev_pan: f32| {
                            if a <= 0.01 {
                                return;
                            }
                            let gap = idx.is_none_or(|i| l.lines[i].1.is_empty());
                            if gap {
                                let (start, end) = match idx {
                                    Some(i) => {
                                        let s = l.lines[i].0;
                                        let e = (i + 1..l.lines.len()).find(|&j| !bg(j)).map_or(dur.max(s + 1.), |j| l.lines[j].0);
                                        (s, e)
                                    }
                                    None => {
                                        let e = l.lines.iter().enumerate().find(|(j, _)| !bg(*j)).map_or(1., |(_, line)| line.0).max(0.5);
                                        (0., e)
                                    }
                                };
                                let q = if still { 0. } else { (1. - (end - pos) / 0.7).clamp(0., 1.) };
                                let out_a = 1. - q * q;
                                let (rad0, step) = (3.5, 11.);
                                let prog = ((pos - start) / (end - 0.7 - start).max(0.1)).clamp(0., 1.);
                                for dot in 0..3 {
                                    let f = ((prog - dot as f32 * 0.3) / 0.4).clamp(0., 1.);
                                    let hop = if still { 0. } else { (f * std::f32::consts::PI).sin() };
                                    let lit = (f * 2.).min(1.);
                                    let lit = lit * lit * (3. - 2. * lit);
                                    let at = pos2(text_clip.min.x + rad0 + 4. + dot as f32 * step, cy + dy - hop * rad0 * 1.2);
                                    let glow = 0.3 * hop + 0.1 * lit;
                                    if glow > 0.005 {
                                        crate::gfx::glow(&lp, at, rad0 * (1.7 + 0.5 * hop), t.tx.gamma_multiply(glow * a * out_a));
                                    }
                                    lp.circle_filled(at, rad0 * lerp(0.82..=1., lit), t.tx.gamma_multiply(lerp(0.28..=1., lit) * a * out_a));
                                }
                                if is_cur && playing && !still {
                                    ctx.request_repaint();
                                }
                                return;
                            }
                            let i = idx.unwrap();
                            let ws_slice = l.words.get(i).map_or(&[][..], Vec::as_slice);
                            let g = lp.layout_job(crate::gfx::lyrics_layout_job(
                                &l.lines[i].1,
                                ws_slice,
                                egui::TextFormat::simple(font_w(14., Weight::Semi), Color32::WHITE),
                                f32::INFINITY,
                                egui::Align::Min,
                            ));
                            let avail = steady_avail;
                            let over = (g.size().x - avail).max(0.);
                            let sx = if over > 0.5 {
                                if is_cur {
                                    if settled || *pan < 0. {
                                        let pan_to = if let Some(ws) = l.words.get(i).filter(|w| !w.is_empty()) {
                                            let active_w = ws.iter().rfind(|w| w.s <= pos).unwrap_or(&ws[0]);
                                            let frac = ((pos - active_w.s) / (active_w.e - active_w.s).max(0.12)).clamp(0., 1.);
                                            let head_x = word_head_x(&g, active_w.from, active_w.to, frac);
                                            (head_x - avail * 0.45).clamp(0., over)
                                        } else {
                                            let start = l.lines[i].0;
                                            let end = (i + 1..l.lines.len()).find(|&j| !bg(j)).map_or(dur.max(start + 2.), |j| l.lines[j].0);
                                            let f = ((pos - start) / (end - start).max(0.5)).clamp(0., 1.);
                                            ((f - 0.12) / 0.76).clamp(0., 1.) * over
                                        };
                                        if *pan < 0. || still || (pan_to - *pan).abs() <= 0.25 {
                                            *pan = pan_to;
                                        } else {
                                            *pan += (pan_to - *pan) * (8. * dt).min(1.);
                                        }
                                        if settled && ((pan_to - *pan).abs() > 0.25 || playing) {
                                            ctx.request_repaint();
                                        }
                                    }
                                    (*pan).clamp(0., over)
                                } else {
                                    prev_pan.clamp(0., over)
                                }
                            } else {
                                0.
                            };
                            let start_idx = crate::gfx::mark(ui).0;
                            let at = pos2(text_clip.min.x - sx, cy - g.size().y * 0.5 + dy);
                            let dim = a.min(content_a * crate::gfx::UNSUNG);
                            match l.sweeping(i, pos) {
                                Some(_) if sigma >= 1. => blur_galley(&lp, &g, at, t.tx, a, sigma),
                                Some(ws) => {
                                    if sigma > 0.01 {
                                        crate::gfx::blurred(&lp, &g, at, t.tx.gamma_multiply(a * sigma), 1);
                                    }
                                    crate::gfx::word_line(&lp, &g, at, ws, pos, t.tx, [dim, a].map(|a| a * (1. - sigma).max(0.)), if still { 0. } else { 1.4 });
                                    if playing {
                                        ctx.request_repaint();
                                    }
                                }
                                None => blur_galley(&lp, &g, at, t.tx, a, sigma),
                            }
                            if over > 0.5 {
                                let fl = (sx / 12.).clamp(0., 1.);
                                let fr = ((over - sx) / 12.).clamp(0., 1.);
                                if fl > 0.01 || fr > 0.01 {
                                    let (x0, x1) = (text_clip.min.x, text_clip.max.x);
                                    crate::gfx::fade_painted(&ctx, layer, start_idx, &[], |pt| {
                                        let l_a = if fl > 0.01 { lerp(1.0..=((pt.x - x0) / 16.).clamp(0., 1.), fl) } else { 1. };
                                        let r_a = if fr > 0.01 { lerp(1.0..=((x1 - pt.x) / 18.).clamp(0., 1.), fr) } else { 1. };
                                        l_a * r_a
                                    });
                                }
                            }
                        };

                        for g in pk.out.clone() {
                            let q = lyr_ease(((now - g.t0) as f32 / LYR_DUR).clamp(0., 1.));
                            let sigma = if still { 0. } else { lerp(g.sigma..=1.4, q) };
                            draw_line(g.line, lerp(g.from..=g.to, q) * travel, content_a * g.a * (1. - q), sigma, false, &mut pk.pan, g.pan);
                        }
                        let in_a = content_a * lerp(crate::gfx::UNSUNG..=1., ek);
                        let in_sigma = if still { 0. } else { (1. - ek) * 1.2 };
                        draw_line(pk.cur, dir * (1. - ek) * travel, in_a, in_sigma, true, &mut pk.pan, 0.);
                    }
                }
            }
            if let Some(from) = from_pill {
                crate::gfx::squish(ui, from, r.center(), 0.95 + 0.05 * vis);
            }
        });

        if hit.is_some_and(|h| h.clicked()) {
            self.view = PlayerView::Lyrics;
            self.pl.scroll = 0.;
        }
    }

    fn party_strip_pill(&mut self, ui: &mut Ui, r: Rect, exp: f32) {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let (seen, off) = nudge(&ctx);
        let hit = ui.interact(r, ui.scope_id().with("room-strip"), Sense::click());
        let gel = super::liquid::PressEffect::update(ui, &hit, 1.0);
        let body = gel.rect;
        let p = ui.painter().clone();
        paint_pill(&p, &t, body, ui.opacity(), Some(&gel));
        let cy = r.center().y;
        let content_a = ((exp - 0.35) / 0.65).clamp(0., 1.);
        let mut dismissed = false;

        if self.party.room.is_some() {
            let (n, line) = {
                let room = self.party.room.as_ref().unwrap();
                let n = room.members.iter().filter(|m| m.connected).count();
                let syncing: Vec<&str> = room
                    .members
                    .iter()
                    .filter(|m| {
                        m.connected
                            && (room.waiting.contains(&m.id)
                                || room.member_status.get(&m.id).is_some_and(|(s, _)| matches!(s, MemberStatus::Matching | MemberStatus::Loading)))
                    })
                    .map(|m| m.name.as_str())
                    .collect();
                let line = if syncing.is_empty() { format!("{n} listening · all in sync") } else { format!("{n} listening · {} syncing…", syncing.join(", ")) };
                (n, line)
            };
            let _ = n;
            let (bx0, bw, alone) = self.party_bubble_bounds(&ctx);
            let cluster_w = (bw * BUBBLE_SCALE + 10.).max(ROOM_H);
            let host_x = r.min.x + cluster_w * 0.5 - (bx0 + bw * 0.5) * BUBBLE_SCALE;
            let secs = |s: f32| if reduced_motion() { 0. } else { s };
            let spring = |x| bezier(0.3, 1.25, 0.5, 1., x);

            // Scattered bubble cluster (same layout as the top-bar party pill).
            let mut face_centers: Vec<(String, egui::Pos2)> = Vec::with_capacity(self.party.faces.len());
            ui.scope(|ui| {
                ui.shrink_clip_rect(r);
                let ik = tween(&ctx, Id::NULL.with("strip-party-alone"), alone as u8 as f32, secs(0.28), crate::gfx::ease_out);
                if ik > 0.001 {
                    let c = pos2(host_x + crate::party_bubbles::SPACE[0] * BUBBLE_SCALE, cy);
                    let rad = crate::party_bubbles::SPACE[2] * 0.5 * BUBBLE_SCALE * (0.3 + 0.7 * ik);
                    crate::party::empty_seat(
                        ui.painter(),
                        c,
                        rad - 0.75,
                        Color32::WHITE.gamma_multiply(0.2 * ik),
                        Color32::WHITE.gamma_multiply(0.65 * ik),
                    );
                }
                let mut order: Vec<usize> = (0..self.party.faces.len()).collect();
                order.sort_by(|&a, &b| self.party.faces[b].at[0].abs().total_cmp(&self.party.faces[a].at[0].abs()));
                for i in order {
                    let f = &self.party.faces[i];
                    let fk = tween(&ctx, Id::NULL.with(("strip-party-face", f.serial)), (!f.gone) as u8 as f32, secs(0.28), crate::gfx::ease_out);
                    if fk <= 0.001 {
                        continue;
                    }
                    let [x, y, d] = std::array::from_fn(|j| tween(&ctx, Id::NULL.with(("strip-party-seat", f.serial, j)), f.at[j], secs(0.42), spring));
                    let c = pos2(host_x + x * BUBBLE_SCALE, cy + y * BUBBLE_SCALE);
                    let rad = d * 0.5 * BUBBLE_SCALE * (0.3 + 0.7 * fk);
                    if !f.gone {
                        face_centers.push((f.id.clone(), c));
                    }
                    let asking = self.party.room.as_ref().is_some_and(|rm| rm.requests.iter().any(|q| q.0 == f.id) && !rm.members.iter().any(|m| m.connected && m.id == f.id));
                    let st = self.party.room.as_ref().and_then(|rm| rm.member_status.get(&f.id).map(|(s, _)| *s));
                    let sitting = !asking && st == Some(MemberStatus::SittingOut);
                    let loading_or_matching = !asking
                        && !sitting
                        && (matches!(st, Some(MemberStatus::Matching | MemberStatus::Loading))
                            || self.party.room.as_ref().is_some_and(|rm| rm.waiting.contains(&f.id)));
                    let see_through = tween(&ctx, Id::NULL.with(("strip-party-asking", f.serial)), asking as u8 as f32, secs(0.28), crate::gfx::ease_out);
                    let blink = if !asking || reduced_motion() {
                        0.5
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_millis(40));
                        0.5 + 0.2 * (ctx.input(|in_| in_.time) * std::f64::consts::TAU / 1.6).sin() as f32
                    };
                    let dim = if sitting { 0.38 } else { 1. };
                    let solid = (1. - see_through * (1. - blink)) * dim;
                    let av = f.avatar.clone();
                    let nm = f.name.clone();
                    ui.scope(|ui| {
                        ui.set_opacity(fk.clamp(0., 1.) * solid);
                        ui.painter().circle_filled(c, rad + 1.5, t.s0);
                        self.avatar(ui, Some(av.as_str()).filter(|u| !u.is_empty()), c, rad, Some(&nm));
                    });
                    if loading_or_matching {
                        crate::party::paint_bubble_ring(&ctx, ui.painter(), c, rad, fk.clamp(0., 1.), t.ax);
                    }
                }
            });
            crate::party::paint_reactions(ui, r, &self.party.reactions, &face_centers, t.tx);
            p.rect_stroke(body, body.height() / 2., egui::Stroke::new(1., Color32::from_white_alpha(28)), egui::StrokeKind::Inside);

            if content_a > 0.01 {
                let clip = r.shrink2(vec2(4., 0.));
                ui.scope(|ui| {
                    ui.set_opacity(content_a);
                    ui.set_clip_rect(clip.intersect(ui.clip_rect()));
                    let cp = ui.painter().clone();
                    let x = r.min.x + cluster_w + 2.;
                    let tw = (r.max.x - x - 34.).max(0.);
                    trunc(&cp, pos2(x, cy - 7.5), tw, "Listening party", font_w(13.5, Weight::Semi), t.tx);
                    trunc(&cp, pos2(x, cy + 8.), tw, &line, font(11.5), t.tm);
                    cp.text(pos2(r.max.x - 16., cy - 1.), Align2::CENTER_CENTER, "›", font(20.), t.tm);
                });
            }
        } else {
            let c = pos2(r.min.x + ROOM_H * 0.5, cy);
            if content_a > 0.01 {
                p.circle_filled(c, 14., Color32::from_white_alpha((22. * content_a).round() as u8));
            }
            icon(ui, icon!("party"), c, 17., t.tx);
            if content_a > 0.01 {
                let clip = r.shrink2(vec2(4., 0.));
                ui.scope(|ui| {
                    ui.set_opacity(content_a);
                    ui.set_clip_rect(clip.intersect(ui.clip_rect()));
                    let cp = ui.painter().clone();
                    let x = c.x + 14. + 10.;
                    let tw = (r.max.x - x - 48.).max(0.);
                    trunc(&cp, pos2(x, cy - 7.5), tw, "Listen together", font_w(13.5, Weight::Semi), t.tx);
                    trunc(&cp, pos2(x, cy + 8.), tw, "Start a room or join with a code", font(11.5), t.tm);
                    let x_btn = Rect::from_center_size(pos2(r.max.x - 22., cy), vec2(40., 40.));
                    icon(ui, icon!("x"), x_btn.center(), 16., t.tm);
                    if ui.interact(x_btn, ui.scope_id().with("nudge-x"), Sense::click()).clicked() {
                        set_nudge(&ctx, (seen, true));
                        crate::toast::info("Hidden. You can still start a party from the player menu");
                        dismissed = true;
                    }
                });
                if !dismissed && exp > 0.5 && !self.phone.party.counted {
                    self.phone.party.counted = true;
                    set_nudge(&ctx, (seen + 1, off));
                }
            }
        }
        if !dismissed && hit.clicked() {
            open_room_sheet(self);
        }
    }

    /// Whether the strip has anything to show in this view, whatever is still fading.
    pub fn room_wanted(&self, ctx: &Context) -> bool {
        self.lyrics_peek_applicable() || self.party_strip_applicable(ctx)
    }

    /// The room above the player's controls [`room_strip`] takes, 12 of it a gap: 0 while nothing shows.
    pub fn room_strip_h(&self, ctx: &Context) -> f32 {
        if self.room_wanted(ctx) || self.phone.party.lyr_vis > 0.01 {
            ROOM_H + 12.
        } else {
            0.
        }
    }

    /// Room / start / join sheet and the end-party confirmation. Call every frame from the shell.
    pub(crate) fn phone_party_sheets(&mut self, ctx: &Context) {
        let t = self.t;
        if self.phone.anim.is_mini() {
            self.phone.party.counted = false;
            self.phone.party.peek.shown = false;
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
        if let Some(yes) = sheet::confirm_sheet(ctx, &t, "party-end", &mut end, "End the party?", &msg, "End party", crate::modal::Kind::Danger) {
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
        let (name, av) = (self.party_name(), self.party_avatar());
        let glass = super::player::has_backdrop(&ctx);
        let card_bg = if glass { t.tx.gamma_multiply(0.07) } else { t.s1 };
        let btn_bg = if glass { t.tx.gamma_multiply(0.12) } else { t.s3 };
        if let Some(room) = &self.party.room {
            let host = room.is_host();
            let n = room.members.iter().filter(|m| m.connected).count();
            title(ui, t, "Listening party");
            let sub = if self.party.reconnecting { "Reconnecting…".to_string() } else if host { format!("You're hosting · {n} of {MAX}") } else { format!("{n} of {MAX} listening") };
            message(ui, t, &sub, 14.);
            // Code card.
            let (c, _) = ui.allocate_exact_size(vec2(w, 72.), Sense::hover());
            let p = ui.painter();
            p.rect_filled(c, 16., card_bg);
            let left = (MAX as usize).saturating_sub(room.members.len());
            let link = crate::party::invite_url(&room.code);
            p.text(c.min + vec2(16., 20.), Align2::LEFT_CENTER, if left == 0 { "INVITE LINK · FULL".to_string() } else { format!("INVITE LINK · {left} LEFT") }, font_w(11., Weight::Semi), t.tm);
            trunc(p, c.min + vec2(16., 46.), c.width() - 32. - 100., link.split_once("://").map_or(link.as_str(), |s| s.1), egui::FontId::monospace(13.), t.tx);
            let copy = Rect::from_center_size(pos2(c.max.x - 12. - 45., c.center().y), vec2(90., 38.));
            if button_small(ui, t, "Copy link", btn_bg, t.tx, copy) {
                ctx.copy_text(link);
                crate::toast::info("Invite link copied");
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
                    if button_small(ui, t, "Let in", CREAM, INK, yes) {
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
                let status = room.member_status.get(&m.id).map(|(s, _)| *s);
                let you_sitting = you && (self.party.sitting_out.is_some() || status == Some(MemberStatus::SittingOut));
                let (state, col) = if !m.connected {
                    ("Offline".to_string(), t.tm)
                } else if status == Some(MemberStatus::SittingOut) || you_sitting {
                    ("Sitting out".to_string(), AMBER)
                } else if status == Some(MemberStatus::Matching) {
                    ("Matching…".to_string(), AMBER)
                } else if status == Some(MemberStatus::Loading) || room.waiting.contains(&m.id) {
                    ("Loading…".to_string(), AMBER)
                } else if you && !host && self.party.stray() {
                    ("Out of sync".to_string(), ROSE)
                } else if let Some((_, ms)) = room.drifting.iter().find(|d| d.0 == m.id && m.id != room.host_id) {
                    (format!("Out of sync ({:+.1}s)", *ms as f32 / 1000.), ROSE)
                } else {
                    ("Synced".to_string(), t.tm)
                };
                let kick = host && !you;
                let retry_w = 74.;
                let tw = r.width() - 56. - if kick { 48. } else if you_sitting { retry_w + 12. } else { 24. };
                let nm = format!("{}{}", if m.id == room.host_id { "♛ " } else { "" }, if you { "You".to_string() } else { m.name.clone() });
                trunc(ui.painter(), pos2(r.min.x + 56., r.center().y - 9.), tw, &nm, font_w(16., Weight::Medium), if m.connected { t.tx } else { t.tm });
                trunc(ui.painter(), pos2(r.min.x + 56., r.center().y + 10.), tw, &state, font(13.), col);
                if you_sitting {
                    let rb = Rect::from_center_size(pos2(r.max.x - retry_w * 0.5, r.center().y), vec2(retry_w, 34.));
                    if button_small(ui, t, "Retry", CREAM, INK, rb) {
                        let c = ctx.clone();
                        act = Some(Box::new(move |a: &mut App| a.party_retry(&c)));
                    }
                }
                if kick {
                    let x = Rect::from_center_size(pos2(r.max.x - 22., r.center().y), vec2(44., 44.));
                    icon(ui, icon!("x"), x.center(), 18., t.tm);
                    if ui.interact(x, ui.scope_id().with(("kick", &m.id)), Sense::click()).clicked() {
                        let id = m.id.clone();
                        act = Some(Box::new(move |a: &mut App| a.party.kick(&id)));
                    }
                }
            }
            label(ui, t, "React");
            let (rrow, _) = ui.allocate_exact_size(vec2(w, 42.), Sense::hover());
            let rgap = 6.;
            let rbw = (w - rgap * 5.) / 6.;
            for (idx, emoji) in REACTIONS.iter().enumerate() {
                let br = Rect::from_min_size(pos2(rrow.min.x + idx as f32 * (rbw + rgap), rrow.min.y), vec2(rbw, 42.));
                let (hit, gel) = super::liquid::plain_press_button(ui, t, ("preact", idx), br, 12., btn_bg, glass);
                ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, *emoji, font(18. * gel.scale), t.tx);
                if hit.clicked() {
                    let em = (*emoji).to_string();
                    act = Some(Box::new(move |a: &mut App| a.party.react(&em)));
                }
            }
            if !self.opts.party_auto_sync && !host && (self.party.stray() || room.drifting.iter().any(|d| d.0 == room.me)) {
                ui.add_space(6.);
                let (r, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
                if button(ui, "Sync with the host", btn_bg, t.tx, r) {
                    act = Some(Box::new(|a: &mut App| a.party.resync()));
                }
            }
            if host {
                ui.add_space(8.);
                let (r, _) = ui.allocate_exact_size(vec2(w, 56.), Sense::hover());
                ui.painter().rect_filled(r, 16., card_bg);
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
            ui.painter().rect_filled(r, 16., card_bg);
            self.avatar(ui, Some(pic.as_str()).filter(|u| !u.is_empty()), pos2(r.min.x + 14. + 26., r.center().y), 26., Some(&host));
            trunc(ui.painter(), pos2(r.min.x + 92., r.center().y - 9.), w - 104., &host, font_w(16., Weight::Bold), t.tx);
            trunc(ui.painter(), pos2(r.min.x + 92., r.center().y + 10.), w - 104., &if pos > 1 { format!("Host · number {pos} in line") } else { "Host · hasn't answered yet".to_string() }, font(13.), t.tm);
            ui.add_space(12.);
            let (r, _) = ui.allocate_exact_size(vec2(w, 52.), Sense::hover());
            if button(ui, "Cancel request", btn_bg, t.tx, r) {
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
                if button(ui, "Start your own", btn_bg, t.tx, r) {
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
        if button(ui, if busy == Some(false) { "Starting…" } else { "Start a party" }, if blocked { btn_bg } else { t.axc }, t.tx, r) && !blocked {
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
        ui.painter().rect_filled(field, 24., card_bg);
        let te = ui.put(field.shrink2(vec2(18., 0.)), egui::TextEdit::singleline(&mut self.phone.party.code).frame(egui::Frame::NONE).font(font(16.)).text_color(t.tx)
            .align(egui::Align2::LEFT_CENTER).hint_text(egui::RichText::new("Paste an invite link").color(t.tm)).desired_width(field.width() - 36.));
        super::ime::bind(ui.ctx(), &te, &mut self.phone.party.code);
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
fn button_small(ui: &mut Ui, t: &Theme, text: &str, bg: Color32, fg: Color32, r: Rect) -> bool {
    let (hit, gel) = super::liquid::plain_press_button(ui, t, ("pbtn", text, r.min.x as i32), r, r.height() / 2., bg, super::player::has_backdrop(ui.ctx()));
    ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, text, font_w(13. * gel.scale, Weight::Semi), fg);
    hit.clicked()
}

fn paint_pill(p: &egui::Painter, t: &Theme, r: Rect, alpha: f32, press: Option<&super::liquid::PressEffect>) {
    let corner = crate::glass::capsule((r.width(), r.height()));
    let radius = r.width().min(r.height()) * 0.5;
    super::liquid::surface(
        p,
        t,
        r,
        corner,
        radius,
        super::liquid::MaterialKind::Clear,
        alpha,
        press,
        Some((Color32::from_black_alpha(72), 0.5)),
    );
}

fn word_head_x(g: &egui::Galley, from: usize, to: usize, frac: f32) -> f32 {
    let Some(row) = g.rows.first() else { return 0. };
    let glyphs = &row.row.glyphs;
    if glyphs.is_empty() {
        return 0.;
    }
    let a = from.min(glyphs.len() - 1);
    let b = to.saturating_sub(1).clamp(a, glyphs.len() - 1);
    let x0 = glyphs[a].pos.x;
    let x1 = glyphs[b].pos.x + glyphs[b].advance_width;
    lerp(x0..=x1, frac)
}
