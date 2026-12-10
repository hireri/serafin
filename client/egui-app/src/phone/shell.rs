//! Phone UI: top bar, dock (tab pill + search bar) and the sources chips bar. Mockup: `.top`, `.dock`, `.navpill`, `.sbtn`, `.srcbar`, `.ind`, `syncInd`.

use super::gesture::{haptic, Haptic};
use crate::app::{App, Route};
use crate::gfx::{bezier, font, font_w, icon, text_w, tween, trunc, Weight};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Rect, Sense, Ui};

pub const TOP_H: f32 = 52.;
/// Narrowest a source pill in the search bar gets.
const MIN_PILL: f32 = 92.;
pub const DOCK_H: f32 = 64.;
pub const DOCK_H_MINI: f32 = 56.;
pub const DOCK_H_COMPACT: f32 = 52.;
pub const DOCK_SIDE: f32 = 12.;
/// Gap between the dock's bottom and the screen's bottom edge when the gesture bar is the mockup's 24.
pub const DOCK_GAP: f32 = 18.;
pub const DOCK_MINI_GAP: f32 = 8.;
const TABS: [(&str, &str, &str); 3] = [("Home", icon!("home"), icon!("homef")), ("Library", icon!("lib"), icon!("lib")), ("History", icon!("hist"), icon!("histf"))];

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Tab {
    #[default]
    Home,
    Library,
    History,
}

impl Tab {
    pub(crate) fn index(self) -> usize {
        self as usize
    }
    pub(crate) fn at(i: usize) -> Tab {
        [Tab::Home, Tab::Library, Tab::History][i.min(2)]
    }
}

/// Dock, search and drag state.
#[derive(Default)]
pub struct Dock {
    pub tab: Tab,
    pub searching: bool,
    pub q: String,
    /// When `q` last changed; the search runs once typing pauses.
    pub q_at: f64,
    /// Selected chip of the sources bar (0 = everywhere).
    pub src: usize,
    /// Pill drag: (press x, tab index at the press, drag started).
    drag: Option<(f32, usize, bool, f32)>,
    /// Indicator position in tab units as drawn, where it glided from, when, and the tab it is heading to.
    ind: f32,
    ind_from: f32,
    ind_t0: f64,
    ind_to: usize,
    focus: bool,
    /// Top of the sources bar last frame, so the search page can end above it.
    pub src_top: f32,
    /// How far the dock has become the search bar, last frame (0..1).
    pub search_k: f32,
    pub collapsed: bool,
    pub(crate) scroll_acc: f32,
    pub collapse_k: f32,
    pub mini_dock_k: f32,
    hov: Option<usize>,
    pub dev: bool,
    /// Top-level page transition: the page shown (tab index, 3 = search), the one fading out, and when it began.
    pub shown: usize,
    pub prev: Option<(usize, crate::app::Loc)>,
    /// Where the app was last frame: what `prev` draws once the dock has moved on.
    pub last: Option<crate::app::Loc>,
    pub t0: f64,
    /// Page slide in progress: (the page on top, the one under it).
    pub slide: Option<(crate::app::Loc, crate::app::Loc)>,
    /// History length last frame, which tells a push from a pop.
    pub depth: usize,
    /// Page depth last frame while searching: going deeper from the results means the query was used.
    save_depth: usize,
    /// Most played songs for the empty search page, gathered when search opens.
    pub top: Option<Vec<crate::data::Item>>,
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn dock_ease(x: f32) -> f32 {
    bezier(0.3, 0.9, 0.25, 1., x)
}

impl App {
    /// Switches the bottom tab: Home and Library are the Home route, History its own.
    pub(crate) fn phone_tab(&mut self, tab: Tab) {
        if self.phone.dock.searching {
            self.phone_commit_search();
        }
        self.phone.dock.searching = false;
        self.phone.dock.collapsed = false;
        self.phone.dock.scroll_acc = 0.;
        let route = if tab == Tab::History { Route::History } else { Route::Home };
        if self.phone.dock.tab != tab || self.route != route || self.sel.is_some() {
            self.visit(self.here().tab_root(route, tab));
        }
    }

    /// Remembers the typed query once it has been used (Enter, a result opened or played, search closed), not at every pause in
    /// typing. A shorter query that this one extends is replaced by it, and a longer one it is the start of is kept as it was.
    pub(crate) fn phone_commit_search(&mut self) {
        let q = self.phone.dock.q.trim().to_string();
        if q.is_empty() || !self.opts.keep_search || self.private.is_some() {
            return;
        }
        let lq = q.to_lowercase();
        if let Some(at) = self.recents.iter().position(|s| s.to_lowercase().starts_with(&lq)) {
            let s = self.recents.remove(at);
            self.recents.insert(0, s);
            return;
        }
        self.recents.retain(|s| !lq.starts_with(&s.to_lowercase()));
        self.recents.insert(0, q);
        self.recents.truncate(5);
    }

    pub(crate) fn phone_search_open(&mut self, on: bool) {
        if !on && self.phone.dock.searching {
            self.phone_commit_search();
        }
        let d = &mut self.phone.dock;
        if on {
            d.top = None;
            d.collapsed = false;
            d.scroll_acc = 0.;
        }
        if d.searching != on {
            d.searching = on;
            d.focus = on;
        }
    }

    /// Updates dock collapse state from the active page's vertical scroll delta.
    pub(crate) fn phone_dock_scroll(&mut self, ctx: &Context) {
        if self.phone.dock.searching || self.route == Route::Settings || self.phone.anim.e() > 0.05 || super::scroll::modal(ctx) {
            self.phone.dock.scroll_acc = 0.;
            return;
        }
        let ps = super::scroll::page_scroll(ctx);
        if !ps.active {
            return;
        }
        let d = &mut self.phone.dock;
        if ps.delta < -0.1 && ps.offset <= 4. {
            d.collapsed = false;
            d.scroll_acc = 0.;
        } else if ps.delta > 0.1 {
            if d.scroll_acc < 0. {
                d.scroll_acc = 0.;
            }
            d.scroll_acc += ps.delta;
            if d.scroll_acc >= 36. && ps.offset > 24. {
                d.collapsed = true;
                d.scroll_acc = 0.;
            }
        } else if ps.delta < -0.1 {
            if d.scroll_acc > 0. {
                d.scroll_acc = 0.;
            }
            d.scroll_acc += ps.delta;
            if d.scroll_acc <= -24. {
                d.collapsed = false;
                d.scroll_acc = 0.;
            }
        }
    }

    /// Fixed top bar: logo, party pill (or the Listen together button), profile.
    pub(crate) fn phone_top_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let t = self.t;
        let ui = &mut App::region(ui, bar);
        let cy = bar.center().y;
        icon(ui, icon!("serafin"), pos2(bar.min.x + 30., cy), 32., t.ax);
        // Profile, 44 wide hit area with the picture inside.
        let me = Rect::from_center_size(pos2(bar.max.x - 30., cy), vec2(44., 44.));
        let r = ui.interact(me, ui.scope_id().with("me"), Sense::click());
        let pic = self.youtube_user().and_then(|u| u.0);
        let name = self.user_name().unwrap_or_else(|| self.me.0.clone());
        self.avatar(ui, pic.as_deref(), me.center(), 17., Some(&name));
        if self.private.is_some() {
            let c = me.center() + vec2(12., 12.);
            ui.painter().circle_filled(c, 8., t.s0);
            ui.painter().circle_filled(c, 6.5, t.ax);
            icon(ui, icon!("lock"), c, 9., t.on_ax);
        }
        if r.clicked() {
            (self.settings_tab, self.settings_q) = (crate::settings::Tab::General, String::new());
            self.go(Route::Settings);
        }
        self.phone_party_pill(ui, me.min.x - 2., cy);
    }

    /// Dock and search bar. `e` is how open the player is (the dock sinks with it). Returns `(search_k, mini_dock_k)`.
    pub(crate) fn phone_dock(&mut self, ui: &mut Ui, full: Rect, lift: f32, e: f32, ime: f32) -> (f32, f32) {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let now = ctx.input(|i| i.time);
        let searching = self.phone.dock.searching;
        let k = tween(&ctx, Id::NULL.with("dock-k"), searching as u8 as f32, 0.42, dock_ease);
        let kv = k.clamp(0., 1.);
        let has = self.pl.song().is_some();
        let has_k = super::motion::tick(&ctx, Id::NULL.with("dock-has-pl"), has as u8 as f32, super::motion::P).clamp(0., 1.);
        let collapse_target = if self.phone.dock.collapsed && !searching { 1. } else { 0. };
        let c = super::motion::tick(&ctx, Id::NULL.with("dock-min"), collapse_target, super::motion::P).clamp(0., 1.);
        let c_eff = c * (1. - kv);
        let c_player = c_eff * has_k;
        let c_wide = c_eff * (1. - has_k);
        let nav_circle = (kv + c_player).min(1.);
        self.phone.dock.search_k = kv;
        self.phone.dock.collapse_k = c_eff;
        self.phone.dock.mini_dock_k = c_player;
        if e > 0.999 && !searching {
            return (kv, c_player);
        }
        let sink = e * (super::mini::BOTTOM + lift);
        // The keyboard lifts the bar while searching.
        let up = lift_for_ime(full, ime, lift) * kv;
        let h = DOCK_H - (DOCK_H - DOCK_H_MINI) * c_player - (DOCK_H - DOCK_H_COMPACT) * c_wide;
        let dock = Rect::from_min_size(pos2(full.min.x + DOCK_SIDE, full.max.y - lift - DOCK_GAP - h - up + sink), vec2(full.width() - 2. * DOCK_SIDE, h));
        let w = dock.width();
        let sb_w_closed = h;
        let nav_w_wide = w - sb_w_closed - 10.;
        let nav_w = mix(nav_w_wide, h, nav_circle);
        let nav = Rect::from_min_size(dock.min, vec2(nav_w, h));
        let sb = Rect::from_min_max(pos2(dock.min.x + mix(w - sb_w_closed, 74., kv), dock.min.y), dock.max);
        let p = ui.painter().clone();
        let live = e < 0.2;
        super::scroll::block(&ctx, Rect::from_min_max(pos2(full.min.x, nav.min.y - 6.), full.max), false);

        // Fade of the page under the dock (mockup `.dock::before`); gone while searching.
        let fade_h = mix(118., 96., c_eff);
        let fade = Rect::from_min_max(pos2(full.min.x, full.max.y - fade_h), pos2(full.max.x, full.max.y));
        crate::gfx::fade_down(&p, Rect::from_min_max(fade.min, pos2(fade.max.x, fade.min.y + fade_h * 0.62)), t.s0.gamma_multiply((1. - kv) * 0.6));
        p.rect_filled(Rect::from_min_max(pos2(fade.min.x, fade.min.y + fade_h * 0.62), fade.max), 0., t.s0.gamma_multiply((1. - kv) * 0.6));

        for r in [nav, sb] {
            crate::glass::bar(&p, r, h / 2., t.s2.gamma_multiply(0.6), t.tx.gamma_multiply(0.09), 1.);
        }

        // Tab pill: its own element. It glides to the tapped tab, follows a drag, and fades with collapse/search.
        let s = h / DOCK_H;
        let pad_x = mix(4., 6., nav_circle) * s;
        let pad_y = 6. * s;
        let inner = Rect::from_min_max(pos2(nav.min.x + pad_x, nav.min.y + pad_y), pos2(nav.max.x - pad_x, nav.max.y - pad_y));
        let slot = inner.width() / 3.;
        let normal_cx = |x: f32| inner.min.x + (x + 0.5) * slot;
        let to_nav = |cx: f32| mix(cx, nav.center().x, nav_circle);
        let cur = self.phone.dock.tab.index();
        let held = self.phone.dock.drag.filter(|d| d.2).map(|d| d.1 as f32);
        let nav_open = !searching && live;
        let collapsed_circle = !searching && (self.phone.dock.collapsed && has || c_player > 0.35);
        let nr = ui.interact(nav, ui.scope_id().with("nav"), Sense::click_and_drag());
        let nr_on = nav_open || (searching && live);
        let mut drag_x = None;
        if nr_on && !searching && !collapsed_circle {
            if nr.drag_started() {
                self.phone.dock.collapsed = false;
                self.phone.dock.scroll_acc = 0.;
                // Grabbing the pill keeps the grab point under the finger; grabbing another tab brings the pill to the finger.
                let o = ctx.input(|i| i.pointer.press_origin()).map_or(0., |o| o.x);
                let s0 = (o - inner.min.x) / slot - 0.5;
                let anchor = if (s0 - cur as f32).abs() <= 0.5 { cur as f32 - s0 } else { 0. };
                self.phone.dock.drag = Some((anchor, cur, true, cur as f32));
            }
            if let (true, Some(mut d), Some(pos)) = (nr.dragged(), self.phone.dock.drag, nr.interact_pointer_pos()) {
                let raw = (pos.x - inner.min.x) / slot - 0.5 + d.0;
                // Past either end the pill resists instead of stopping dead.
                d.3 = if raw < 0. { (raw * 0.3).max(-0.3) } else if raw > 2. { (2. + (raw - 2.) * 0.3).min(2.3) } else { raw };
                drag_x = Some(d.3);
                self.phone.dock.drag = Some(d);
            }
        }
        let _ = held;
        let hov = drag_x.map(|x| x.round().clamp(0., 2.) as usize);
        if hov.is_some() && hov != self.phone.dock.hov {
            if self.phone.dock.hov.is_some() {
                haptic(Haptic::Tick);
            }
        }
        self.phone.dock.hov = hov;
        // The finger moves the pill one to one; on a tap or on release it glides with the mockup's .5s cubic-bezier(.32,.72,0,1).
        let ind = {
            let d = &mut self.phone.dock;
            if let Some(x) = drag_x {
                (d.ind, d.ind_from, d.ind_t0, d.ind_to) = (x, x, now, cur);
            } else {
                if d.ind_to != cur {
                    (d.ind_from, d.ind_t0, d.ind_to) = (d.ind, now, cur);
                }
                let k = ((now - d.ind_t0) / 0.5).clamp(0., 1.) as f32;
                d.ind = if crate::gfx::reduced_motion() { cur as f32 } else { d.ind_from + (cur as f32 - d.ind_from) * bezier(0.32, 0.72, 0., 1., k) };
                if k < 1. {
                    ctx.request_repaint();
                }
            }
            d.ind
        };
        let pill_a = (1. - (nav_circle * 4.).min(1.)) * if live { 1. } else { 0. };
        if pill_a > 0.01 {
            let c = to_nav(normal_cx(ind));
            let pw = mix(slot - 4. * s, inner.height(), nav_circle);
            let pr = Rect::from_center_size(pos2(c, nav.center().y), vec2(pw, inner.height()));
            // Grows the instant a finger lands on the pill or drags it, and settles back on release.
            let on_pill = nr.is_pointer_button_down_on() && !collapsed_circle && !searching && (drag_x.is_some() || ctx.input(|i| i.pointer.interact_pos()).is_some_and(|q| (q.x - c).abs() < slot / 2.));
            let grab = crate::gfx::Calm::calm_bool_ease(&ctx, Id::NULL.with("pill-grab"), on_pill, 0.14, crate::gfx::ease_out);
            let scale = 1. + 0.09 * grab;
            let pr = Rect::from_center_size(pr.center(), pr.size() * scale);
            crate::glass::bar(&p, pr, pr.height() / 2., t.axc.gamma_multiply(0.62), t.tx.gamma_multiply(0.12), pill_a);
        }
        // Tabs: icon over label; the labels fold away and the other tabs fade as the bar becomes a circle.
        let icon_k = mix(1., 0.88, c_eff);
        let la = (1. - nav_circle * 2.).max(0.);
        for (i, (label, off, on)) in TABS.into_iter().enumerate() {
            let active = i == cur;
            let cx = to_nav(normal_cx(i as f32));
            let a = if active { 1. } else { 1. - (nav_circle * 3.).min(1.) };
            if a < 0.01 {
                continue;
            }
            let lit = active || hov == Some(i);
            let ink = if lit { t.tx } else { t.tm }.gamma_multiply(a);
            let dy = if active { mix(-8.5 * s, 0., nav_circle) } else { -8.5 * s };
            let press = nr.is_pointer_button_down_on()
                && drag_x.is_none()
                && (if collapsed_circle { active } else { ctx.input(|i| i.pointer.interact_pos()).is_some_and(|q| (q.x - cx).abs() < slot / 2.) });
            let down = crate::gfx::Calm::calm_bool_ease(&ctx, Id::NULL.with(("tab-press", i)), press, 0.1, crate::gfx::ease_out);
            let from = crate::gfx::mark(ui);
            crate::gfx::icon_scaled(ui, if active && kv < 0.5 { on } else { off }, pos2(cx, nav.center().y + dy), 24., icon_k, ink);
            if la > 0. {
                p.text(pos2(cx, nav.center().y + 13. * s), Align2::CENTER_CENTER, label, font_w(11. * mix(1., 0.9, c_wide), if lit { Weight::Semi } else { Weight::Medium }), ink.gamma_multiply(la));
            }
            crate::gfx::squish(ui, from, pos2(cx, nav.center().y), 1. - 0.08 * down);
        }
        if nr_on {
            if searching {
                if nr.clicked() {
                    let tab = self.phone.dock.tab;
                    self.phone_tab(tab);
                }
            } else if collapsed_circle {
                if nr.clicked() {
                    haptic(Haptic::Tick);
                    self.phone.dock.collapsed = false;
                    self.phone.dock.scroll_acc = 0.;
                }
            } else if nr.clicked() {
                if let Some(pos) = nr.interact_pointer_pos() {
                    let i = (((pos.x - inner.min.x) / slot).floor().max(0.) as usize).min(2);
                    haptic(Haptic::Tick);
                    self.phone.dock.collapsed = false;
                    self.phone.dock.scroll_acc = 0.;
                    self.phone_tab(Tab::at(i));
                }
            }
            if nr.drag_stopped() {
                if !collapsed_circle {
                    if let Some((_, from, true, pos)) = self.phone.dock.drag {
                        let to = pos.round() as usize;
                        if to != from {
                            self.phone_tab(Tab::at(to));
                        }
                    }
                }
                self.phone.dock.drag = None;
            }
        }

        // Search button, growing into the bar.
        let sr = ui.interact(sb, ui.scope_id().with("sbtn"), Sense::click());
        let ink = if searching { t.tx } else { t.tm };
        crate::gfx::icon_scaled(ui, icon!("search"), pos2(sb.min.x + sb_w_closed / 2., sb.center().y), 24., icon_k, ink);
        if live && !searching && sr.clicked() {
            self.phone_search_open(true);
        }
        let (a, dim) = (((kv - 0.45) * 3.).clamp(0., 1.), 0.);
        let _ = dim;
        if a > 0.01 {
            let edit = Rect::from_min_max(pos2(sb.min.x + 20. + 24. + 10., sb.min.y + 10.), pos2(sb.max.x - 20. - 28., sb.max.y - 10.));
            ui.scope(|ui| {
                ui.set_opacity(a);
                let id = Id::NULL.with("phone-q");
                let te = ui.put(edit, egui::TextEdit::singleline(&mut self.phone.dock.q).id(id).frame(egui::Frame::NONE).font(font(16.)).text_color(t.tx).margin(egui::Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER).hint_text(egui::RichText::new("Search songs, artists, commands").color(t.tm)).desired_width(edit.width()));
                if std::mem::take(&mut self.phone.dock.focus) {
                    te.request_focus();
                }
                // A page opened from the results takes the keyboard down with it.
                if !searching {
                    te.surrender_focus();
                }
                if te.changed() | super::ime::bind(&ctx, &te, &mut self.phone.dock.q) {
                    self.phone.dock.q_at = now;
                }
                if te.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                    self.phone.dock.q_at = f64::NEG_INFINITY;
                    ctx.memory_mut(|m| m.surrender_focus(id));
                    self.phone_commit_search();
                }
                let clr = Rect::from_center_size(pos2(sb.max.x - 20. - 6., sb.center().y), vec2(44., 44.));
                if !self.phone.dock.q.is_empty() {
                    icon(ui, icon!("x"), clr.center(), 18., t.tm);
                    if ui.interact(clr, id.with("clr"), Sense::click()).clicked() {
                        self.phone.dock.q.clear();
                        te.request_focus();
                    }
                }
            });
        }
        (kv, c_player)
    }

    /// Runs the typed search once typing pauses; keeps the submitted query the page shows in step.
    pub(crate) fn phone_search_tick(&mut self, ctx: &Context) {
        let depth = self.back.len();
        if self.phone.dock.searching && depth > self.phone.dock.save_depth {
            self.phone_commit_search();
        }
        self.phone.dock.save_depth = if self.phone.dock.searching { depth } else { 0 };
        let d = &mut self.phone.dock;
        if d.q.trim() == self.submitted {
            return;
        }
        let wait = 0.35 - (ctx.input(|i| i.time) - d.q_at);
        if wait > 0. {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        self.submitted = d.q.trim().to_owned();
    }

    /// Sources chips above the search bar: one chip per search source, "Everywhere" first.
    pub(crate) fn phone_src_bar(&mut self, ui: &mut Ui, full: Rect, lift: f32, ime: f32, k: f32) {
        let t = self.t;
        // One provider: nothing to pick between, so the bar gives way to the mini player.
        let a = ((k - 0.2) / 0.8).clamp(0., 1.);
        let srcs = if a < 0.01 { Vec::new() } else { self.sources.typed_for("search") };
        let a = if srcs.len() < 2 { 0. } else { a };
        if a < 0.01 {
            self.phone.dock.src_top = full.max.y;
            return;
        }
        let up = lift_for_ime(full, ime, lift) * k;
        let bottom = full.max.y - lift - 98. - up + (1. - a) * 10.;
        let bar = Rect::from_min_max(pos2(full.min.x + DOCK_SIDE, bottom - 50.), pos2(full.max.x - DOCK_SIDE, bottom));
        self.phone.dock.src_top = bar.min.y;
        super::scroll::block(ui.ctx(), bar, false);
        let mut labels = vec![("Everywhere".to_string(), String::new())];
        labels.extend(srcs);
        let ui = &mut App::region(ui, bar.expand2(vec2(0., 30.)));
        ui.set_opacity(a);
        crate::glass::bar(ui.painter(), bar, 22., t.s2.gamma_multiply(0.6), t.tx.gamma_multiply(0.09), a);
        let inner = bar.shrink(8.);
        // Each pill is its logo and name with a minimum width; spare room is shared out evenly, and a bar that is too full scrolls.
        let font = font_w(13., Weight::Semi);
        let want: Vec<f32> = labels.iter().map(|(l, _)| (text_w(ui.painter(), l, font.clone()) + 14. + 18. + 6. + 14.).max(MIN_PILL)).collect();
        let gaps = 6. * (labels.len() - 1) as f32;
        let spare = (inner.width() - want.iter().sum::<f32>() - gaps).max(0.);
        let widths: Vec<f32> = want.iter().map(|w| w + spare / want.len() as f32).collect();
        let total = widths.iter().sum::<f32>() + gaps;
        let off_id = Id::NULL.with("src-off");
        let over = (total - inner.width()).max(0.);
        // The strip runs the bar's full width, so pills slide out under its rounded ends instead of stopping at the padding.
        let off = if over > 0. { super::home::hscroll(ui, off_id, bar, total + 16., false) } else { 0. };
        let ui = &mut App::region(ui, bar);
        let mut x = inner.min.x - off;
        for (i, ((l, ty), cw)) in labels.iter().zip(&widths).enumerate() {
            let r = Rect::from_min_size(pos2(x, inner.min.y), vec2(*cw, inner.height()));
            x += cw + 6.;
            if r.max.x < bar.min.x || r.min.x > bar.max.x {
                continue;
            }
            let on = self.phone.dock.src == i;
            let hit = ui.interact(r.intersect(bar), off_id.with(i), Sense::click());
            if on {
                clipped_pill(ui.painter(), r, bar, 22., t.tx);
            } else if hit.is_pointer_button_down_on() {
                clipped_pill(ui.painter(), r, bar, 22., t.s3);
            }
            let ink = if on { t.s0 } else { t.tx };
            // Logo and name, centered together.
            let tw = text_w(ui.painter(), l, font.clone());
            let x0 = r.center().x - (18. + 6. + tw) / 2.;
            let c = pos2(x0 + 9., r.center().y);
            if ty.is_empty() {
                icon(ui, icon!("grid"), c, 18., ink);
            } else {
                super::controls::source_logo(ui, ty, c, 18., ink);
            }
            ui.painter().text(pos2(x0 + 18. + 6., r.center().y), Align2::LEFT_CENTER, l, font_w(13., if on { Weight::Semi } else { Weight::Medium }), ink);
            if hit.clicked() {
                self.phone.dock.src = i;
            }
        }
    }
}

/// How far the keyboard pushes the search bar up: its height minus the space the dock's own margin already leaves.
pub(super) fn lift_for_ime(full: Rect, ime: f32, lift: f32) -> f32 {
    if ime <= 0. {
        return 0.;
    }
    (ime - lift - DOCK_GAP + 12.).clamp(0., full.height() * 0.6)
}

/// Soft keyboard height in points (0 on desktop or when hidden).
pub fn ime(_ctx: &Context) -> f32 {
    #[cfg(target_os = "android")]
    {
        return crate::android::ime_px() / _ctx.pixels_per_point();
    }
    #[allow(unreachable_code)]
    0.
}

/// A short title bar text; kept here so pages and sheets share the top bar's metrics.
#[allow(dead_code)]
pub fn title(p: &egui::Painter, at: egui::Pos2, w: f32, text: &str, color: Color32) {
    trunc(p, at, w, text, font_w(30., Weight::Bold), color);
}

/// A stadium `r` filled only where it lies inside the rounded rect `bar` (corner radius `rad`): each outline point is pulled in
/// to the bar's edge at its height, which is the exact cut for a shape sliding sideways under rounded ends.
fn clipped_pill(p: &egui::Painter, r: Rect, bar: Rect, rad: f32, fill: Color32) {
    let edge = |y: f32| {
        let d = (y - bar.min.y).min(bar.max.y - y).clamp(0., rad);
        rad - (rad * rad - (rad - d) * (rad - d)).max(0.).sqrt()
    };
    let (cr, n) = (r.height() / 2., 12);
    let mut pts = Vec::with_capacity(2 * n + 2);
    // Left cap top -> bottom, then right cap bottom -> top.
    for (cx, from) in [(r.min.x + cr, std::f32::consts::FRAC_PI_2), (r.max.x - cr, -std::f32::consts::FRAC_PI_2)] {
        for i in 0..=n {
            let a = from + std::f32::consts::PI * i as f32 / n as f32;
            pts.push(pos2(cx + a.cos() * cr, r.center().y - a.sin() * cr));
        }
    }
    for q in &mut pts {
        let e = edge(q.y);
        q.x = q.x.clamp(bar.min.x + e, bar.max.x - e);
    }
    p.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::NONE));
}
