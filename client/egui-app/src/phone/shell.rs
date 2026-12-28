//! Phone UI: top bar, dock (tab pill + search bar) and the sources chips bar. Mockup: `.top`, `.dock`, `.navpill`, `.sbtn`, `.srcbar`, `.ind`, `syncInd`.

use super::gesture::{haptic, Haptic};
use crate::app::{App, Route};
use crate::gfx::{font, font_w, icon, trunc, Weight};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Rect, Sense, Ui};

pub const TOP_H: f32 = 52.;
/// Narrowest a source pill in the search bar gets.
/// Dock and mini player sizes follow BitChord's (`FloatingBottomBar.kt`, `MiniPlayer.kt`); the search circle stays its own.
pub const DOCK_H: f32 = 62.;
pub const DOCK_H_MINI: f32 = 48.;
pub const DOCK_H_COMPACT: f32 = 48.;
/// Space between the tabs and the search circle.
const DOCK_SPLIT: f32 = 10.;
pub const DOCK_SIDE: f32 = 19.;
/// The collapsed circles stand further in.
pub const DOCK_SIDE_INLINE: f32 = 28.;
/// The dock and the mini player over it get no wider than this.
pub const DOCK_MAX: f32 = 560.;
/// Gap between the dock's bottom and the screen's bottom edge when the gesture bar is the mockup's 24.
pub const DOCK_GAP: f32 = 30.;
pub const DOCK_MINI_GAP: f32 = 14.;
/// Width of the resting dock in `span`: the tabs, the gap and the search circle. The mini player over it is as wide.
pub fn rest_width(span: Rect) -> f32 {
    (span.width() - 2. * DOCK_SIDE).min(380.)
}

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
    /// How far the dock has gone out of the way of settings, 0..1.
    pub away: f32,
    /// The link in `q` last sent to be looked up, so it is asked for once.
    pub asked: String,
    /// Selected source chip on the search page (0 = everywhere), and the selected kind of result.
    pub src: usize,
    pub src_menu: bool,
    pub ty: usize,
    /// Pill drag: (press x, tab index at the press, drag started).
    drag: Option<(f32, usize, bool, f32)>,
    pub(crate) focus: bool,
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
    /// A page that was still sliding out when the slide was taken over: it carries on by itself.
    pub ghost: Option<(crate::app::Loc, super::motion::Spring)>,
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
        self.recents.truncate(crate::palette::RECENTS);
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

    /// The profile picture in its own round of glass, floating at the page's top right. Opens Settings.
    pub(crate) fn phone_top_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let t = self.t;
        let ui = &mut App::region(ui, bar);
        let cy = bar.center().y;
        let me = Rect::from_center_size(pos2(bar.max.x - 12. - 22., cy), vec2(44., 44.));
        let id = ui.scope_id().with("me");
        let r = ui.interact(me, id, Sense::click());
        let gel = super::liquid::PressEffect::update(ui, &r, 1.);
        let me = gel.rect;
        super::liquid::surface_adaptive(ui.painter(), &t, id, me, crate::glass::capsule((me.width(), me.height())), me.height() / 2., super::liquid::MaterialKind::Regular, 1., Some(&gel), None, true);
        let pic = crate::profile::picture_uri();
        let name = self.profile_name().unwrap_or_else(|| self.me.0.clone());
        self.avatar(ui, pic.as_deref(), me.center(), 17., Some(&name));
        if self.private.is_some() {
            let c = me.center() + vec2(12., 12.);
            ui.painter().circle_filled(c, 8., t.s0);
            ui.painter().circle_filled(c, 6.5, t.ax);
            icon(ui, icon!("lock"), c, 9., t.on_ax);
        }
        if r.clicked() {
            self.open_settings(ui.ctx(), crate::settings::Tab::Me);
        }
    }

    /// Dock: the rust-glass tab bar, the search bubble beside it, and the mini player that docks between them. Scrolling
    /// down collapses the bar into a left circle (the player takes the middle); while searching the left circle closes
    /// search and the bubble grows into the search field. Returns `(search_k, mini_dock_k)`.
    pub(crate) fn phone_dock(&mut self, ui: &mut Ui, full: Rect, lift: f32, e: f32, ime: f32) -> (f32, f32) {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let frame_dt = super::liquid::dt(&ctx);
        let searching = self.phone.dock.searching;
        let dock_spring = if crate::glass::liquid_on() {
            super::liquid::Tuning::new(0.38, 0.80)
        } else {
            super::liquid::Tuning::new(0.30, 1.0)
        };
        let kv_raw = super::liquid::spring(&ctx, Id::NULL.with("dock-k-sp"), searching as u8 as f32, dock_spring, frame_dt);
        let kv = kv_raw.clamp(0., 1.);
        let has = self.pl.song().is_some();
        let has_k = super::motion::tick(&ctx, Id::NULL.with("dock-has-pl"), has as u8 as f32, super::motion::P).clamp(0., 1.);
        // Sideways the tabs stand in a rail, which never folds.
        let rail = super::layout::rail(full);
        let collapse_target = if self.phone.dock.collapsed && !searching && !rail { 1. } else { 0. };
        let c_raw = super::liquid::spring(&ctx, Id::NULL.with("dock-min-sp"), collapse_target, dock_spring, frame_dt);
        let c = c_raw.clamp(0., 1.);
        let c_eff = c * (1. - kv);
        let c_player = c_eff * has_k;
        let c_wide = c_eff * (1. - has_k);
        let c_eff_geo = c_raw * (1. - kv);
        let c_player_geo = c_eff_geo * has_k;
        let c_wide_geo = c_eff_geo * (1. - has_k);
        let nav_circle_target = (searching || (self.phone.dock.collapsed && has && !rail)) as u8 as f32;
        let nav_circle_raw = super::liquid::spring(&ctx, Id::NULL.with("dock-nav-circle-sp"), nav_circle_target, dock_spring, frame_dt);
        let nav_circle = nav_circle_raw.clamp(0., 1.);
        self.phone.dock.search_k = kv;
        self.phone.dock.collapse_k = c_eff;
        self.phone.dock.mini_dock_k = c_player;
        if e > 0.999 && !searching {
            return (kv_raw, c_player_geo);
        }
        let sink = e * (super::mini::BOTTOM + lift);
        // The keyboard lifts the bar while searching.
        let up = (lift_for_ime(full, ime, lift) * kv_raw).max(0.);
        let h = (DOCK_H - (DOCK_H - DOCK_H_MINI) * c_player_geo - (DOCK_H - DOCK_H_COMPACT) * c_wide_geo).clamp(44., 70.);
        let span = super::layout::dock_span(full);
        let mut sb_t = t;
        let sb = if rail {
            self.phone_rail(ui, full, e, ime, kv);
            Rect::NOTHING
        } else {
        // At rest the tabs and search sit together in the middle; collapsed or searching, they spread to the sides.
        let bar_w = rest_width(span) - DOCK_SPLIT - DOCK_H;
        let dock_w = mix(mix(rest_width(span), span.width() - 2. * DOCK_SIDE_INLINE, c_player), span.width() - 2. * DOCK_SIDE, kv);
        let dock = Rect::from_min_size(pos2(span.center().x - dock_w / 2., full.max.y - lift - DOCK_GAP - h - up + sink), vec2(dock_w, h));
        if e < 0.05 {
            super::lift::under_bar(&ctx, dock.min.y);
        }
        let w = dock.width();
        let sb_w_closed = h;
        let nav_w_wide = bar_w.min(w - sb_w_closed - DOCK_SPLIT);
        let nav_w = mix(nav_w_wide, h, nav_circle_raw).clamp(h * 0.90, nav_w_wide + DOCK_SPLIT);
        let nav = Rect::from_min_size(dock.min, vec2(nav_w, h));
        let sb_x = mix(w - sb_w_closed, h + DOCK_SPLIT, kv_raw).max(nav_w + DOCK_SPLIT).min(w - sb_w_closed * 0.90);
        let sb = Rect::from_min_max(pos2(dock.min.x + sb_x, dock.min.y), dock.max);
        let p = ui.painter().clone();
        let live = e < 0.2;
        super::scroll::block(&ctx, Rect::from_min_max(pos2(span.min.x, nav.min.y - 6.), pos2(span.max.x, full.max.y)), false);

        // Fade of the page under the dock (mockup `.dock::before`); gone while searching.
        let fade_h = mix(118., 96., c_eff);
        let fade = Rect::from_min_max(pos2(full.min.x, full.max.y - fade_h), pos2(full.max.x, full.max.y));
        crate::gfx::fade_down(&p, Rect::from_min_max(fade.min, pos2(fade.max.x, fade.min.y + fade_h * 0.62)), t.s0.gamma_multiply((1. - kv) * (1. - self.phone.dock.away) * 0.6));
        p.rect_filled(Rect::from_min_max(pos2(fade.min.x, fade.min.y + fade_h * 0.62), fade.max), 0., t.s0.gamma_multiply((1. - kv) * (1. - self.phone.dock.away) * 0.6));

        if crate::glass::liquid_on() {
            let mut sel = self.phone.dock.tab.index();
            match super::tabbar::show(ui, &t, nav, nav_w_wide, Id::NULL.with("phone-tabbar"), &TABS, &mut sel, nav_circle_raw, kv, live, 1.0) {
                super::tabbar::TabBarAction::Select(i) => {
                    haptic(Haptic::Tick);
                    self.phone_tab(Tab::at(i));
                }
                super::tabbar::TabBarAction::Expand => {
                    haptic(Haptic::Tick);
                    if searching {
                        let tab = self.phone.dock.tab;
                        self.phone_tab(tab);
                    } else {
                        self.phone.dock.collapsed = false;
                        self.phone.dock.scroll_acc = 0.;
                    }
                }
                super::tabbar::TabBarAction::None => {}
            }

            // Search bubble: a circle at rest, growing into the search bar.
            let (tapped, sbt) = super::tabbar::search_bubble_themed(ui, &t, sb, Id::NULL.with("phone-search-bubble"), live && !searching, 1. - kv, 1.);
            sb_t = sbt;
            if tapped {
                haptic(Haptic::Tick);
                self.phone_search_open(true);
            }
        } else {
            // The same surface and lift as the mini player above it.
            let t = super::liquid::backdrop(&ctx, Id::NULL.with("phone-mini-glass"), t.dark, false).ink_theme(&t);
            sb_t = t;
            let rd = crate::gfx::rad(h / 2.);
            for r in [nav, sb] {
                crate::gfx::shadow(&p, r, rd, 6, 24, 110);
                p.rect_filled(r, rd, t.s2);
                p.rect_stroke(r, rd, egui::Stroke::new(1., t.tx.gamma_multiply(0.09)), egui::StrokeKind::Inside);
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
            // The finger moves the pill one to one; on a tap or on release it glides with a critically damped spring.
            let ind_id = Id::NULL.with("dock-ind-sp");
            let ind = if let Some(x) = drag_x {
                ctx.data_mut(|m| m.get_temp_mut_or_default::<super::liquid::Spring>(ind_id).set(x));
                x
            } else {
                super::liquid::spring(&ctx, ind_id, cur as f32, super::liquid::Tuning::new(0.28, 1.0), frame_dt)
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
                let pr_rd = crate::gfx::rad(pr.height() / 2.);
                p.rect_filled(pr, pr_rd, t.tx.gamma_multiply(0.10 * pill_a));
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
                let ink = if lit { t.ax } else { t.tm }.gamma_multiply(a);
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
            crate::gfx::hold_hint(&sr, icon!("search"));
            let ink = crate::theme::mix(t.tm, t.tx, kv);
            crate::gfx::icon_scaled(ui, icon!("search"), pos2(sb.min.x + sb_w_closed / 2., sb.center().y), 24., icon_k, ink);
            if live && !searching && sr.clicked() {
                self.phone_search_open(true);
            }
        }
            sb
        };
        let searching = self.phone.dock.searching;
        if !searching {
            self.phone.dock.focus = false;
        }
        let edit_id = search_edit_id();
        let a = if rail { 0. } else { ((kv - 0.30) / 0.45).clamp(0., 1.) };
        if a > 0.01 {
            self.phone_search_edit(ui, sb, &sb_t, a);
        } else if searching && self.phone.dock.focus {
            ctx.request_repaint();
        } else if !searching && ctx.memory(|m| m.has_focus(edit_id)) {
            ctx.memory_mut(|m| m.surrender_focus(edit_id));
        }
        (kv_raw, c_player_geo)
    }

    /// The text being searched, over the glass `sb` of the search bar.
    fn phone_search_edit(&mut self, ui: &mut Ui, sb: Rect, sb_t: &crate::theme::Theme, a: f32) {
        let (ctx, edit_id, searching) = (ui.ctx().clone(), search_edit_id(), self.phone.dock.searching);
        let now = ctx.input(|i| i.time);
        let edit = Rect::from_min_max(pos2(sb.min.x + 20. + 24. + 10., sb.min.y + 10.), pos2((sb.max.x - 20. - 28.).max(sb.min.x + 55.), sb.max.y - 10.));
        ui.scope(|ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(sb.shrink2(vec2(10., 4.))));
            ui.set_opacity(a);
            let te = ui.put(
                edit,
                egui::TextEdit::singleline(&mut self.phone.dock.q)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .font(font(16.))
                    .text_color(sb_t.tx)
                    .margin(egui::Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER)
                    .hint_text(egui::RichText::new("Search songs, artists, commands").color(sb_t.tm))
                    .desired_width(edit.width()),
            );
            if searching && std::mem::take(&mut self.phone.dock.focus) {
                te.request_focus();
                ctx.request_repaint();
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
                ctx.memory_mut(|m| m.surrender_focus(edit_id));
                self.phone_commit_search();
            }
            let clr = Rect::from_center_size(pos2(sb.max.x - 20. - 6., sb.center().y), vec2(44., 44.));
            if !self.phone.dock.q.is_empty() {
                let clr_r = ui.interact(clr, edit_id.with("clr"), Sense::click());
                if crate::glass::liquid_on() {
                    if clr_r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let pe = super::liquid::PressEffect::update(ui, &clr_r, 1.0);
                    let base = if sb_t.dark { Color32::WHITE } else { Color32::BLACK };
                    let hl = base.gamma_multiply(0.05 * pe.hover + 0.08 * pe.amount.max(0.0));
                    if hl.a() > 0 {
                        ui.painter().circle_filled(pe.rect.center(), 18. * pe.scale, hl);
                    }
                    crate::gfx::icon_scaled(ui, icon!("x"), pe.rect.center(), 18., pe.scale, sb_t.tm);
                } else {
                    icon(ui, icon!("x"), clr.center(), 18., sb_t.tm);
                }
                if clr_r.clicked() {
                    self.phone.dock.q.clear();
                    te.request_focus();
                }
            }
        });
    }

    /// Beside a rail the search field heads the search page (`page`) and is drawn with it, so it slides, fades and is
    /// covered as the page is.
    pub(super) fn phone_search_field(&mut self, ui: &mut Ui, page: Rect) {
        let t = self.t;
        let field = Rect::from_min_size(page.min + vec2(0., 8.), vec2((page.width() - 80.).min(640.), 52.));
        let bed = super::liquid::swell(ui.ctx(), search_edit_id(), field);
        let ft = super::liquid::surface_adaptive(ui.painter(), &t, search_edit_id().with("glass"), bed, crate::glass::rounded((bed.width(), bed.height()), bed.height() / 2.), bed.height() / 2., super::liquid::MaterialKind::Regular, 1., None, None, true).ink_theme(&t);
        icon(ui, icon!("search"), pos2(field.min.x + 26., field.center().y), 22., ft.tm);
        self.phone_search_edit(ui, field, &ft, 1.);
    }

    /// The sideways dock: the tabs in a column at the left with the search circle under them, stepping aside for the
    /// keyboard and the open player. The search field is the search page's own ([`phone_search_field`](Self::phone_search_field)).
    fn phone_rail(&mut self, ui: &mut Ui, full: Rect, e: f32, ime: f32, kv: f32) {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let m = super::layout::metrics(&ctx, full);
        let short = full.height() < 600.;
        let (step, find) = if short { (58., 52.) } else { (66., 72.) };
        let h = step * 3. + 12.;
        let x = full.min.x + DOCK_SIDE - e * 130.;
        // Centred, but clear of the back button above it on a short screen.
        let pill = Rect::from_min_size(pos2(x, (full.center().y - (h + 10. + find) / 2.).max(full.min.y + m.top + TOP_H + 6.)), vec2(72., h));
        let circle = Rect::from_min_size(pos2(x + (72. - find) / 2., pill.max.y + 10.), vec2(find, find));
        let p = ui.painter().clone();
        // Typing: the keyboard has the screen's bottom and the rail is out of the way.
        if ime > 0. || e > 0.99 {
            return;
        }
        super::scroll::block(&ctx, pill.union(circle).expand(6.), false);
        let (searching, live) = (self.phone.dock.searching, e < 0.2);
        let cur = self.phone.dock.tab.index();
        let mut go = None;
        let find_hit;
        if crate::glass::liquid_on() {
            let mut sel = cur;
            if let super::tabbar::TabBarAction::Select(i) = super::tabbar::show(ui, &t, pill, pill.height(), Id::NULL.with("phone-rail"), &TABS, &mut sel, 0., kv, live, 1.) {
                go = Some(i);
            }
            let id = Id::NULL.with("phone-rail-find");
            find_hit = super::tabbar::search_bubble_themed(ui, &t, circle, id, live && !searching, 1., 1.).0;
            if kv > 0.01 {
                // Chosen: the shade the bar puts under its tab, and the icon in the accent colour.
                let dark = super::liquid::backdrop(&ctx, id, t.dark, true).darkness;
                p.circle_filled(circle.center(), find / 2. - 4., Color32::from_black_alpha((mix(0.09, 0.5, dark) * 255.) as u8).gamma_multiply(kv));
                icon(ui, icon!("search"), circle.center(), 24. * (find / 64.).clamp(0.84, 1.), t.ax.gamma_multiply(kv));
            }
        } else {
            // The flat dock's own look (`phone_dock`), standing up.
            let line = |a: f32| egui::Stroke::new(1., t.tx.gamma_multiply(a));
            for r in [pill, circle] {
                crate::gfx::shadow(&p, r, crate::gfx::rad(r.width() / 2.), 6, 24, 110);
                p.rect_filled(r, crate::gfx::rad(r.width() / 2.), t.s2);
                p.rect_stroke(r, crate::gfx::rad(r.width() / 2.), line(0.09), egui::StrokeKind::Inside);
            }
            let slot = |i: f32| Rect::from_min_size(pill.min + vec2(6., 6. + step * i), vec2(60., step));
            let nr = ui.interact(pill, ui.scope_id().with("rail-nav"), Sense::click_and_drag());
            let at = nr.interact_pointer_pos().map(|q| ((q.y - pill.min.y - 6.) / step - 0.5).clamp(0., 2.));
            let (sp, dt) = (Id::NULL.with("rail-ind-sp"), super::liquid::dt(&ctx));
            let ind = if let Some(x) = at.filter(|_| live && nr.dragged()) {
                ctx.data_mut(|m| m.get_temp_mut_or_default::<super::liquid::Spring>(sp).set(x));
                x
            } else {
                super::liquid::spring(&ctx, sp, cur as f32, super::liquid::Tuning::new(0.28, 1.0), dt)
            };
            if live && (nr.clicked() || nr.drag_stopped()) {
                go = Some(at.unwrap_or(ind).round().clamp(0., 2.) as usize);
            }
            let chosen = |r: Rect, a: f32| {
                let rd = crate::gfx::rad(r.width().min(r.height()) / 2.);
                p.rect_filled(r, rd, t.tx.gamma_multiply(0.10 * a));
            };
            chosen(slot(ind), 1. - kv);
            for (i, (label, off, on)) in TABS.into_iter().enumerate() {
                let (c, lit) = (slot(i as f32).center(), i == cur && !searching);
                let ink = if lit { t.ax } else { t.tm };
                icon(ui, if lit { on } else { off }, c - vec2(0., 8.5), 24., ink);
                p.text(c + vec2(0., 13.), Align2::CENTER_CENTER, label, font_w(11., if lit { Weight::Semi } else { Weight::Medium }), ink);
            }
            chosen(circle.shrink(6.), kv);
            icon(ui, icon!("search"), circle.center(), 24., crate::theme::mix(t.tm, t.tx, kv));
            find_hit = ui.interact(circle, ui.scope_id().with("rail-search"), Sense::click()).clicked() && live && !searching;
        }
        if let Some(i) = go {
            haptic(Haptic::Tick);
            self.phone_tab(Tab::at(i));
        } else if find_hit {
            haptic(Haptic::Tick);
            self.phone_search_open(true);
        }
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
        // A link stays in the bar until it has been turned into a search.
        if crate::openlink::is_music_link(&d.q) {
            if d.asked != d.q {
                d.asked = d.q.clone();
                crate::openlink::set_pending(&d.q, false);
                ctx.request_repaint();
            }
            return;
        }
        d.asked.clear();
        self.submitted = d.q.trim().to_owned();
    }
}

fn search_edit_id() -> Id {
    Id::NULL.with("phone-search-edit")
}

/// How far the keyboard pushes the search bar up: its height minus the space the dock's own margin already leaves.
pub(super) fn lift_for_ime(full: Rect, ime: f32, lift: f32) -> f32 {
    if ime <= 0. {
        return 0.;
    }
    (ime - lift - DOCK_GAP + 12.).clamp(0., full.height() * 0.6)
}

/// The keyboard's height on its way up or down, as `phone_ui` last stepped it.
pub(super) fn ime_now(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp::<super::motion::Spring>(Id::NULL.with("ime"))).map_or(0., |s| s.x)
}

/// Soft keyboard height in points (0 on desktop or when hidden).
pub fn ime(_ctx: &Context) -> f32 {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        return crate::host::ime_px() / _ctx.pixels_per_point();
    }
    #[allow(unreachable_code)]
    0.
}

/// A short title bar text; kept here so pages and sheets share the top bar's metrics.
#[allow(dead_code)]
pub fn title(p: &egui::Painter, at: egui::Pos2, w: f32, text: &str, color: Color32) {
    trunc(p, at, w, text, font_w(30., Weight::Bold), color);
}
