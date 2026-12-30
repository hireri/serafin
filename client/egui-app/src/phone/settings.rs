//! Phone UI: settings. The rows of every page are the desktop builders of `settings.rs`
//! laid out narrow (`App::settings_body`); this file is the chrome: large title that folds into a sticky bar, the search field, the push navigation and the sheets.

use super::layout::screen;
use super::liquid::{self, MaterialKind, Tuning};
use super::nav::Nav;
use super::scroll;
use crate::app::App;
use crate::gfx::{font, font_w, held, icon, icon_scaled, press, rad, trunc, Weight};
use crate::settings::Tab;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Rect, ScrollArea, Ui};
use std::cell::RefCell;

const BAR_H: f32 = 52.;
const PAD: f32 = 16.;

fn row_rad(i: usize, len: usize, r: u8) -> egui::CornerRadius {
    if len <= 1 {
        egui::CornerRadius::same(r)
    } else if i == 0 {
        egui::CornerRadius { nw: r, ne: r, sw: 0, se: 0 }
    } else if i + 1 == len {
        egui::CornerRadius { nw: 0, ne: 0, sw: r, se: r }
    } else {
        egui::CornerRadius::ZERO
    }
}

#[derive(Default)]
struct St {
    nav: Nav<Tab>,
    q: String,
    dev: bool,
    /// A row of the list was tapped; pushed once the nav stack is back in `st`.
    go: Option<Tab>,
    /// A page closes itself (a server was added).
    up: bool,
    swipe: Option<f32>,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

/// True when a settings category page is pushed over the main settings list.
pub(crate) fn in_category() -> bool {
    ST.with(|s| s.borrow().nav.depth() > 0)
}

/// Sets the active back-swipe progress for an open settings category this frame.
pub(crate) fn set_swipe(swipe: Option<f32>) {
    ST.with(|s| s.borrow_mut().swipe = swipe);
}

/// Pushes a settings category onto the phone settings navigation stack.
pub fn push(cat: Tab) {
    ST.with(|s| s.borrow_mut().go = Some(cat));
}

/// Back to the list, for settings opened anew.
pub fn reset() {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        *s = St { dev: s.dev, ..Default::default() };
    });
}

/// Closes the open page.
pub fn pop() {
    ST.with(|s| s.borrow_mut().up = true);
}

/// Android back: pops a page. False when settings itself should close.
pub fn back(app: &mut App) -> bool {
    let _ = app;
    ST.with(|s| s.borrow_mut().nav.back())
}

/// Whether settings have the screen to themselves, the search field in the player's place. A sideways screen has room for both.
pub(super) fn bare(full: Rect) -> bool {
    crate::glass::liquid_on() && !super::layout::rail(full)
}

/// Row `i` of `len` in a rounded `card`: icon, title, a quiet value and a chevron. True when tapped.
#[allow(clippy::too_many_arguments)]
pub(super) fn nav_row(ui: &Ui, t: &crate::theme::Theme, card: Rect, i: usize, len: usize, ic: &'static str, title: &str, value: &str) -> bool {
    list_row(ui, t, card, i, len, (ic, None), title, "", value)
}

/// `nav_row` with a line under the title and the icon on a coloured circle.
#[allow(clippy::too_many_arguments)]
fn list_row(ui: &Ui, t: &crate::theme::Theme, card: Rect, i: usize, len: usize, (ic, badge): (&'static str, Option<Color32>), title: &str, sub: &str, value: &str) -> bool {
    let h = card.height() / len as f32;
    let r = Rect::from_min_size(pos2(card.min.x, card.min.y + i as f32 * h), vec2(card.width(), h));
    let hit = press(ui, ("settings-nav", i, title), r);
    let k = held(ui, &hit);
    let p = ui.painter();
    if k > 0.001 {
        p.rect_filled(r, row_rad(i, len, if crate::glass::liquid_on() { 26 } else { 16 }), t.tx.gamma_multiply(0.08 * k));
    }
    if i > 0 {
        p.hline((r.min.x + 64.)..=(r.max.x - 16.), r.min.y, egui::Stroke::new(1., t.s2));
    }
    let tile = Rect::from_center_size(pos2(r.min.x + 16. + 18., r.center().y), vec2(36., 36.));
    match badge {
        Some(c) => crate::settings::badge(ui, t, tile.center(), 34., (ic, c)),
        None => {
            p.rect_filled(tile, rad(11.), t.s3);
            icon(ui, ic, tile.center(), 20., t.tx);
        }
    }
    let (w, dy) = (r.width() - 64. - 40. - if value.is_empty() { 0. } else { 90. }, if sub.is_empty() { 0. } else { 10. });
    trunc(p, pos2(tile.max.x + 14., r.center().y - dy), w, title, font_w(16., Weight::Medium), t.tx);
    if !sub.is_empty() {
        trunc(p, pos2(tile.max.x + 14., r.center().y + 11.), w, sub, font(13.), t.tm);
    }
    if !value.is_empty() {
        p.text(pos2(r.max.x - 40., r.center().y), Align2::RIGHT_CENTER, value, font(15.), t.tm);
    }
    let c = pos2(r.max.x - 26., r.center().y);
    let s = egui::Stroke::new(2., t.tf);
    p.line_segment([c + vec2(-3., -6.), c + vec2(3., 0.)], s);
    p.line_segment([c + vec2(3., 0.), c + vec2(-3., 6.)], s);
    let tapped = hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1;
    if tapped {
        super::gesture::haptic(super::gesture::Haptic::Tick);
    }
    tapped
}

impl App {
    /// The settings route: root list and category push navigation, drawn inside the normal page layer.
    pub(crate) fn phone_settings_page(&mut self, ui: &mut Ui, page: Rect) {
        let ctx = ui.ctx().clone();
        let full = super::layout::bleed(&ctx, page.with_min_y(screen(&ctx).min.y));
        let inset = page.min.x - full.min.x;
        let mut st = ST.with(|s| std::mem::take(&mut *s.borrow_mut()));
        if !std::mem::replace(&mut st.dev, true) {
            if let Some(c) = std::env::var("SERAFIN_PHONE_SETTINGS").ok().filter(|c| !c.is_empty()) {
                if let Some(c) = Tab::ALL.into_iter().find(|k| k.title().to_lowercase().starts_with(&c.to_lowercase())) {
                    st.nav.push(c);
                }
            }
        }
        let t = self.t;
        let live = !scroll::inert(&ctx);
        let swipe = live.then(|| st.swipe.take()).flatten();
        let mut pop = false;
        let mut close = false;
        let mut nav = std::mem::take(&mut st.nav);
        nav.show(ui, &t, Id::unique("phone-settings-nav"), full, swipe, |ui, c| {
            let r = Rect::from_min_max(pos2(ui.max_rect().min.x + inset, page.min.y), ui.max_rect().max);
            match c {
                None => close |= self.settings_screen(ui, r, None, &mut st),
                Some(c) => pop |= self.settings_screen(ui, r, Some(*c), &mut St::default()),
            }
        });
        st.nav = nav;
        if let Some(c) = ST.with(|s| s.borrow_mut().go.take()).or_else(|| st.go.take()).filter(|c| st.nav.top() != Some(c)) {
            st.nav.push(c);
            ctx.request_repaint();
        }
        if pop | ST.with(|s| std::mem::take(&mut s.borrow_mut().up)) {
            st.nav.pop();
        }
        self.phone_pick(ui);
        ST.with(|s| *s.borrow_mut() = st);
        if close && live {
            self.back();
        }
    }

    /// One screen of the push navigation: the list when `cat` is unset, else that category's page. True when its back button was pressed.
    fn settings_screen(&mut self, ui: &mut Ui, rect: Rect, cat: Option<Tab>, st: &mut St) -> bool {
        let t = self.t;
        let ctx = ui.ctx().clone();
        let id = Id::unique(("phone-settings-page", cat));
        let full = rect.with_min_y(screen(&ctx).min.y);
        let col = super::layout::column(rect, super::layout::WIDE);
        let x = (col.min.x + PAD, col.max.x - PAD);
        let hid = id.with("h");
        let h = ctx.data(|d| d.get_temp::<f32>(hid)).unwrap_or(rect.height());
        let area = super::home::dev_scroll(ScrollArea::vertical().id_salt(id).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = scroll::pre(ui, id, area, false, false);
        let mut go = None;
        // With glass the search floats at the bottom, where the player was.
        let low = bare(full);
        let po = area.show(&mut super::layout::page_region(ui, rect), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (_, virt) = ui.allocate_space(vec2(rect.width(), h));
            let mut y = virt.min.y + BAR_H + 8.;
            if cat.is_none() && !low {
                y += self.search_field(ui, Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 52.)), &mut st.q) + 4.;
            }
            match cat {
                None if st.q.trim().is_empty() => {
                    for rows in Tab::ROOT {
                        y += 14.;
                        y = if rows[0] == Tab::Me {
                            let y = self.me_row(ui, x, y, &mut go) + 14.;
                            self.private_row(ui, x, y)
                        } else {
                            self.list_group(ui, x, y, rows, &mut go)
                        };
                    }
                    y += 28.;
                    ui.painter().text(pos2((x.0 + x.1) / 2., y), Align2::CENTER_CENTER, format!("Serafin {} · built in Rust", crate::update::VERSION), font(13.), t.tf);
                    y += 20.;
                }
                _ => y += self.settings_body(ui, x, y, cat, &st.q),
            }
            y += super::home::bottom(ui.ctx());
            let used = y - virt.min.y;
            if (used - h).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(hid, used.max(rect.height())));
                ui.ctx().request_repaint();
            }
        });
        scroll::post(&ctx, pend, &po);
        if go.is_some() {
            st.go = go;
        }
        // Sticky bar: the title sits beside the back button, and what scrolls under it fades out.
        let p = ((po.state.clamped_offset().y - 4.) / 40.).clamp(0., 1.);
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        let pt = &ui.painter().clone();
        let bed = super::layout::bleed(&ctx, bar);
        if crate::glass::liquid_on() {
            if p > 0.01 {
                let scrim = Rect::from_min_max(pos2(bed.min.x, full.min.y), pos2(bar.max.x, bar.max.y + 18.));
                // Solid behind the title, so what scrolls under it can't be read through it.
                let (bed, mid) = (t.s0.gamma_multiply(0.94 * p), bar.center().y + 12.);
                pt.rect_filled(scrim.with_max_y(mid), 0., bed);
                crate::gfx::fade_up(pt, scrim.with_min_y(mid), bed);
            }
            crate::glass::new_layer(&ctx);
        } else {
            pt.rect_filled(bed.with_min_y(full.min.y), 0., t.s0.gamma_multiply(p));
            pt.hline(bed.x_range(), bar.max.y, egui::Stroke::new(1., t.s2.gamma_multiply(p)));
        }
        if cat.is_none() && low {
            let lift = (super::layout::metrics(&ctx, full).bottom - 24.).max(0.);
            // Right above the keyboard, or where the dock was.
            let up = (lift + 14.).max(super::shell::ime_now(&ctx) + 12.);
            let r = Rect::from_min_size(pos2(x.0 + 4., full.max.y - up - 52.), vec2(x.1 - x.0 - 8., 52.));
            crate::gfx::fade_down(ui.painter(), Rect::from_min_max(pos2(full.min.x, r.min.y - 34.), full.max), t.s0.gamma_multiply(0.85));
            if !scroll::inert(&ctx) {
                scroll::block(&ctx, r.expand(6.), false);
            }
            ui.interact(r, id.with("search-bed"), egui::Sense::click_and_drag());
            self.search_field(ui, r, &mut st.q);
        }
        let (bx, tx) = super::layout::back_x(&ctx, bar.min.x, 42., 10.);
        let title = cat.map_or_else(|| "Settings".into(), |c| self.settings_title(&ctx, c));
        // About opens on the logo and the app's name, which have to be gone first.
        let k = if cat == Some(Tab::About) { ((po.state.clamped_offset().y - 250.) / 40.).clamp(0., 1.) } else { 1. };
        // Over the column's text, which on a wide screen starts well past the back button.
        let tx = (tx + 2.).max(x.0 + PAD);
        trunc(pt, pos2(tx, bar.center().y), x.1 - tx, &title, font_w(24., Weight::Bold), t.tx.gamma_multiply(k));
        let b = Rect::from_center_size(pos2(bx, bar.center().y), vec2(42., 42.));
        let hit = liquid::icon_button(ui, &t, ("settings-back", cat), b, icon!("back"), 24., MaterialKind::Regular, None, t.tx);
        hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1
    }

    /// The profile, at the top of the list; returns the y below it.
    fn me_row(&self, ui: &mut Ui, x: (f32, f32), y: f32, go: &mut Option<Tab>) -> f32 {
        let t = self.t;
        let r = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 80.));
        let hit = press(ui, "settings-me", r);
        ui.painter().rect_filled(r, crate::settings::round(16., 26.), t.s1.lerp_to_gamma(t.tx, 0.08 * held(ui, &hit)));
        let (pic, name) = (crate::profile::picture_uri(), self.profile_name());
        self.avatar(ui, pic.as_deref(), pos2(r.min.x + 44., r.center().y), 28., name.as_deref());
        trunc(ui.painter(), pos2(r.min.x + 86., r.center().y - 11.), r.width() - 126., name.as_deref().unwrap_or("You"), font_w(18., Weight::Semi), t.tx);
        trunc(ui.painter(), pos2(r.min.x + 86., r.center().y + 12.), r.width() - 126., Tab::Me.hint(), font(13.), t.tm);
        crate::settings::chev(ui.painter(), pos2(r.max.x - 26., r.center().y), t.tf);
        if hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1 {
            super::gesture::haptic(super::gesture::Haptic::Tick);
            *go = Some(Tab::Me);
        }
        r.max.y
    }

    /// Private session, switched right in the list; returns the y below it.
    fn private_row(&mut self, ui: &mut Ui, x: (f32, f32), y: f32) -> f32 {
        let t = self.t;
        let r = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 64.));
        let bed = ui.painter().add(egui::Shape::Noop);
        crate::settings::badge(ui, &t, pos2(r.min.x + 34., r.center().y), 34., (icon!("b-priv"), Color32::from_rgb(0xff, 0x8a, 0x65)));
        let w = r.width() - 66. - 84.;
        trunc(ui.painter(), pos2(r.min.x + 66., r.center().y - 10.), w, "Private session", font_w(16., Weight::Medium), t.tx);
        trunc(ui.painter(), pos2(r.min.x + 66., r.center().y + 11.), w, "Pauses history and sharing", font(13.), t.tm);
        let mut on = self.private.is_some();
        let (changed, hold) = super::controls::switch_in_rect(ui, &t, "settings-private", r, r.max.x - 16., r.center().y, &mut on);
        ui.painter().set(bed, egui::Shape::rect_filled(r, crate::settings::round(16., 26.), t.s1.lerp_to_gamma(t.tx, 0.08 * hold)));
        if changed {
            self.private = on.then(std::time::Instant::now);
        }
        r.max.y
    }

    /// Rounded group of navigation rows; returns the y below it.
    fn list_group(&self, ui: &mut Ui, x: (f32, f32), y: f32, rows: &[Tab], go: &mut Option<Tab>) -> f32 {
        let t = self.t;
        let card = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, rows.len() as f32 * 64.));
        ui.painter().rect_filled(card, crate::settings::round(16., 26.), t.s1);
        for (i, tab) in rows.iter().enumerate() {
            let (ic, c) = tab.badge();
            let value = if *tab == Tab::About && crate::update::available() { "Update" } else { "" };
            if list_row(ui, &t, card, i, rows.len(), (ic, Some(c)), tab.title(), tab.hint(), value) {
                *go = Some(*tab);
            }
        }
        card.max.y
    }

    /// The "Search settings" field; returns its height.
    fn search_field(&self, ui: &mut Ui, r: Rect, q: &mut String) -> f32 {
        let sid = Id::unique("phone-settings-search");
        let open = ui.memory(|m| m.has_focus(sid)) || !q.is_empty();
        // The close button parts from the bar like a drop as typing starts, and merges back.
        let dt = liquid::dt(ui.ctx());
        // Flat, the field keeps its width and clears from inside.
        let liquid = crate::glass::liquid_on();
        let split = liquid::spring(ui.ctx(), sid.with("split"), (open && liquid) as u8 as f32, Tuning::new(0.42, 0.86), dt).clamp(0., 1.);
        let (_, button) = liquid::split_bar(ui, &self.t, sid, r, split, |ui, t| {
            let end = r.max.x - split * (r.height() + 10.);
            // Over the list's icons and row titles.
            icon(ui, icon!("search"), pos2(r.min.x + 34., r.center().y), 20., t.tm);
            let edit = Rect::from_min_max(pos2(r.min.x + 66., r.min.y), pos2(end - if liquid { 16. } else { 48. }, r.max.y));
            let hint = egui::RichText::new("Search settings").font(font(16.)).color(t.tf);
            let te = ui.put(edit, egui::TextEdit::singleline(&mut *q).id(sid).frame(egui::Frame::NONE).font(font(16.)).hint_text(hint).align(Align2::LEFT_CENTER).desired_width(edit.width()));
            super::ime::bind(ui.ctx(), &te, q);
        });
        if !liquid && !q.is_empty() {
            let b = Rect::from_center_size(pos2(r.max.x - 26., r.center().y), vec2(40., 40.));
            let (hit, pe) = liquid::plain_press_button(ui, &self.t, "settings-search-clear", b, 20., Color32::TRANSPARENT, true);
            icon_scaled(ui, icon!("x"), pe.rect.center(), 18., pe.scale, self.t.tm.lerp_to_gamma(self.t.tx, pe.amount.clamp(0., 1.)));
            if hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1 {
                q.clear();
            }
        }
        if split > 0.01 {
            icon(ui, icon!("x"), button.center(), 22., self.t.tx.gamma_multiply(split));
        }
        if split > 0.5 && open {
            let hit = press(ui, "settings-search-close", button);
            if hit.clicked() || scroll::touch_hold_tap(ui, button).1 {
                q.clear();
                ui.memory_mut(|m| m.surrender_focus(sid));
            }
        }
        r.height()
    }
}
