//! Phone UI: settings. Mockup: `MAIN` (the list), `PG` (pages), `setPage` / `ovPush` / `ovBack`. The rows of every page are the desktop builders of `settings.rs`
//! laid out narrow (`App::phone_body`); this file is the chrome: large title that folds into a sticky bar, the search field, the push navigation and the sheets.

use super::layout::screen;
use super::liquid::{self, MaterialKind};
use super::nav::Nav;
use super::scroll;
use super::sheet;
use crate::app::App;
use crate::gfx::{font, font_w, held, icon, icon_scaled, mark, press, rad, squish, trunc, Weight};
use crate::settings::Cat;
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
    nav: Nav<Cat>,
    q: String,
    reset: bool,
    dev: bool,
    /// A row of the list was tapped; pushed once the nav stack is back in `st`.
    go: Option<Cat>,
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
pub fn push(cat: Cat) {
    ST.with(|s| s.borrow_mut().go = Some(cat));
}

/// Android back: closes the reset sheet, then pops a page. False when settings itself should close.
pub fn back(app: &mut App) -> bool {
    let _ = app;
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if std::mem::take(&mut s.reset) {
            return true;
        }
        s.nav.back()
    })
}

/// (icon, title, destination) of the list, by group.
const MAIN: [(&str, &[(&str, &str, Cat)]); 3] = [
    ("Personalise", &[(icon!("star"), "Appearance", Cat::Appearance), (icon!("play"), "Playback", Cat::Playback), (icon!("lyr"), "Lyrics", Cat::Lyrics)]),
    ("Your music", &[(icon!("sliders"), "Content & region", Cat::Content), (icon!("lib"), "Sources", Cat::Sources), (icon!("macct"), "Accounts", Cat::Accounts), (icon!("dir"), "Library & storage", Cat::Storage)]),
    ("General", &[(icon!("bell"), "Notifications", Cat::Notifications), (icon!("lock"), "Privacy & history", Cat::Privacy), (icon!("qmark"), "About & updates", Cat::About)]),
];

/// Row `i` of `len` in a rounded `card`: icon, title, a quiet value and a chevron. True when tapped.
#[allow(clippy::too_many_arguments)]
pub(super) fn nav_row(ui: &Ui, t: &crate::theme::Theme, card: Rect, i: usize, len: usize, ic: &'static str, title: &str, value: &str) -> bool {
    let r = Rect::from_min_size(pos2(card.min.x, card.min.y + i as f32 * 60.), vec2(card.width(), 60.));
    let hit = press(ui, ("settings-nav", i, title), r);
    let k = held(ui, &hit);
    let p = ui.painter();
    if k > 0.001 {
        p.rect_filled(r, row_rad(i, len, 20), t.tx.gamma_multiply(0.08 * k));
    }
    if i > 0 {
        p.hline((r.min.x + 64.)..=r.max.x, r.min.y, egui::Stroke::new(1., t.s2));
    }
    let tile = Rect::from_center_size(pos2(r.min.x + 16. + 18., r.center().y), vec2(36., 36.));
    p.rect_filled(tile, rad(11.), t.s3);
    icon(ui, ic, tile.center(), 20., t.tx);
    trunc(p, pos2(tile.max.x + 14., r.center().y), r.width() - 64. - 40. - 90., title, font_w(16., Weight::Medium), t.tx);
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
                if let Some(c) = Cat::ALL.into_iter().find(|k| k.title().to_lowercase().starts_with(&c.to_lowercase())) {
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
        if let Some(c) = ST.with(|s| s.borrow_mut().go.take()).or_else(|| st.go.take()) {
            st.nav.push(c);
            ctx.request_repaint();
        }
        if pop {
            st.nav.pop();
        }
        if let Some(true) = sheet::confirm_sheet(&ctx, &t, "settings-reset", &mut st.reset, "Reset preferences?", "Every setting returns to its default. Your accounts stay signed in.", "Reset") {
            self.reset_opts(&ctx);
            crate::toast::info("Preferences reset");
        }
        self.phone_pick(ui);
        ST.with(|s| *s.borrow_mut() = st);
        if close && live {
            self.back();
        }
    }

    /// One screen of the push navigation: the list when `cat` is unset, else that category's page. True when its back button was pressed.
    fn settings_screen(&mut self, ui: &mut Ui, rect: Rect, cat: Option<Cat>, st: &mut St) -> bool {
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
        let mut reset = false;
        let mut go = None;
        let po = area.show(&mut super::layout::page_region(ui, rect), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (_, virt) = ui.allocate_space(vec2(rect.width(), h));
            let mut y = virt.min.y + BAR_H;
            let title = cat.map_or("Settings", |c| c.title());
            // About opens on the logo and the app's name instead.
            if cat != Some(Cat::About) {
                trunc(ui.painter(), pos2(x.0 + 4., y + 22.), x.1 - x.0, title, font_w(34., Weight::Bold), t.tx);
                y += 56.;
            }
            if cat.is_none() {
                y += self.search_field(ui, Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 52.)), &mut st.q) + 4.;
            }
            match cat {
                None if st.q.trim().is_empty() => {
                    for (label, rows) in MAIN {
                        y += 24.;
                        ui.painter().text(pos2(x.0 + 8., y + 5.), Align2::LEFT_CENTER, label.to_uppercase(), font_w(12., Weight::Semi), t.tf);
                        y += 18. + 8. - 8.;
                        y = self.list_group(ui, x, y, rows, &mut go);
                    }
                    y += 24.;
                    let r = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 60.));
                    let hit = press(ui, "settings-reset", r);
                    let k = held(ui, &hit);
                    let mk = mark(ui);
                    ui.painter().rect_filled(r, rad(20.), t.s1);
                    if k > 0.001 {
                        ui.painter().rect_filled(r, rad(20.), t.tx.gamma_multiply(0.08 * k));
                    }
                    ui.painter().text(pos2(r.min.x + 16., r.min.y + 21.), Align2::LEFT_CENTER, "Reset preferences", font_w(16., Weight::Medium), Color32::from_rgb(0xff, 0x9f, 0xb4));
                    ui.painter().text(pos2(r.min.x + 16., r.min.y + 41.), Align2::LEFT_CENTER, "Keeps your sign-ins", font(13.), t.tm);
                    squish(ui, mk, r.center(), 1. - 0.015 * k);
                    reset = hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1;
                    if reset {
                        super::gesture::haptic(super::gesture::Haptic::Tick);
                    }
                    y = r.max.y + 28.;
                    ui.painter().text(pos2((x.0 + x.1) / 2., y), Align2::CENTER_CENTER, format!("Serafin {} · built in Rust", crate::update::VERSION), font(13.), t.tf);
                    y += 20.;
                }
                _ => y += self.phone_body(ui, x, y, cat, &st.q),
            }
            y += super::home::BOTTOM;
            let used = y - virt.min.y;
            if (used - h).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(hid, used.max(rect.height())));
                ui.ctx().request_repaint();
            }
        });
        scroll::post(&ctx, pend, &po);
        if reset {
            st.reset = true;
        }
        if go.is_some() {
            st.go = go;
        }
        // Sticky bar: soft scroll-edge feather and title fade in as the large title scrolls away.
        let p = ((po.state.clamped_offset().y - 4.) / 40.).clamp(0., 1.);
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        let pt = ui.painter();
        let bed = super::layout::bleed(&ctx, bar);
        if crate::glass::liquid_on() {
            if p > 0.01 {
                let scrim = Rect::from_min_max(pos2(bed.min.x, full.min.y), pos2(bar.max.x, bar.max.y + 18.));
                crate::gfx::fade_up(pt, scrim, t.s0.gamma_multiply(0.90 * p));
            }
            crate::glass::new_layer(&ctx);
        } else {
            pt.rect_filled(bed.with_min_y(full.min.y), 0., t.s0.gamma_multiply(p));
            pt.hline(bed.x_range(), bar.max.y, egui::Stroke::new(1., t.s2.gamma_multiply(p)));
        }
        let (bx, tx) = super::layout::back_x(&ctx, bar.min.x, 42., 10.);
        if let Some(c) = cat {
            // About's own heading, the app's name, sits lower: it has to be gone first.
            let p = if c == Cat::About { ((po.state.clamped_offset().y - 210.) / 30.).clamp(0., 1.) } else { p };
            pt.text(pos2(tx, bar.center().y), Align2::LEFT_CENTER, c.title(), font_w(18., Weight::Bold), t.tx.gamma_multiply(p));
        } else {
            pt.text(pos2(tx, bar.center().y), Align2::LEFT_CENTER, "Settings", font_w(18., Weight::Bold), t.tx.gamma_multiply(p));
        }
        let b = Rect::from_center_size(pos2(bx, bar.center().y), vec2(42., 42.));
        let hit = liquid::icon_button(ui, &t, ("settings-back", cat), b, icon!("back"), 24., MaterialKind::Regular, None, t.tx);
        hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1
    }

    /// Rounded group of navigation rows; returns the y below it.
    fn list_group(&self, ui: &mut Ui, x: (f32, f32), y: f32, rows: &[(&'static str, &str, Cat)], go: &mut Option<Cat>) -> f32 {
        let t = self.t;
        let card = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, rows.len() as f32 * 60.));
        ui.painter().rect_filled(card, rad(20.), t.s1);
        for (i, (ic, title, to)) in rows.iter().enumerate() {
            let value = match to {
                Cat::Appearance => ["System", "Light", "Dark"][(self.opts.mode as usize).min(2)],
                Cat::Privacy if self.private.is_some() => "Private",
                Cat::About if crate::update::available() => "Update",
                _ => "",
            };
            if nav_row(ui, &t, card, i, rows.len(), ic, title, value) {
                *go = Some(*to);
            }
        }
        card.max.y
    }

    /// The "Search settings" field; returns its height.
    fn search_field(&self, ui: &mut Ui, r: Rect, q: &mut String) -> f32 {
        let t = self.t;
        let sid = Id::unique("phone-settings-search");
        let focus = ui.memory(|m| m.has_focus(sid));
        let radius = r.width().min(r.height()) * 0.5;
        ui.painter().rect_filled(r, rad(radius), t.s2);
        if focus {
            ui.painter().rect_stroke(r, rad(radius), egui::Stroke::new(1.75, t.ax), egui::StrokeKind::Inside);
        }
        icon(ui, icon!("search"), pos2(r.min.x + 28., r.center().y), 20., t.tm);
        let edit = Rect::from_min_max(pos2(r.min.x + 50., r.min.y), pos2(r.max.x - 48., r.max.y));
        let hint = egui::RichText::new("Search settings").font(font(16.)).color(t.tf);
        let te = ui.put(edit, egui::TextEdit::singleline(&mut *q).id(sid).frame(egui::Frame::NONE).font(font(16.)).hint_text(hint).align(Align2::LEFT_CENTER).desired_width(edit.width()));
        super::ime::bind(ui.ctx(), &te, q);
        if !q.is_empty() {
            let b = Rect::from_center_size(pos2(r.max.x - 26., r.center().y), vec2(40., 40.));
            let (hit, pe) = liquid::plain_press_button(ui, &t, "settings-search-clear", b, 20., Color32::TRANSPARENT, true);
            icon_scaled(ui, icon!("x"), pe.rect.center(), 18., pe.scale, t.tm.lerp_to_gamma(t.tx, pe.amount.clamp(0., 1.)));
            if hit.clicked() || scroll::touch_hold_tap(ui, hit.rect).1 {
                q.clear();
            }
        }
        r.height()
    }
}
