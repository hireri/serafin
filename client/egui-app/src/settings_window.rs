//! Settings on a computer: a window over the app, the list of pages with its search on the left and the open page on the right.

use crate::app::App;
use crate::gfx::*;
use crate::settings::Tab;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Modifiers, Rect, ScrollArea, Sense, Ui};

const SIDE: f32 = 232.;
const HEAD: f32 = 60.;

impl App {
    pub(crate) fn settings_window(&mut self, ctx: &Context) {
        let Some(t0) = self.settings_at else { return };
        let t = self.t;
        let liquid = crate::glass::liquid_on();
        let k = if reduced_motion() || !liquid { 1. } else { ease_out((((ctx.input(|i| i.time) - t0) / 0.16) as f32).min(1.)) };
        if k < 1. {
            ctx.request_repaint();
        }
        let scr = ctx.content_rect();
        let size = vec2(840f32.min(scr.width() - 32.), 690f32.min(scr.height() - 32.)).round();
        let rect = Rect::from_min_size((scr.center() - size / 2. + vec2(0., 8. * (1. - k))).round(), size);
        let (route, float_id) = (self.route, Id::unique("settings-floats"));

        egui::Area::new(Id::unique("settings-window")).order(egui::Order::Middle).fixed_pos(scr.min).show(ctx, |ui| {
            // Below the order of menus and dialogs, so a press here cannot raise the window over one still closing.
            // The scrim shares the window's layer: a press on one of its own would bring it to the front for good.
            ui.allocate_rect(scr, Sense::click_and_drag());
            ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((110. * k) as u8));
            ui.set_opacity(k);
            ui.allocate_rect(rect, Sense::click_and_drag());
            let side = rect.with_max_x(rect.min.x + SIDE);
            let corner = if liquid { 20. } else { 16. };
            let window = mark(ui);
            shadow(&ui.painter().clone().with_clip_rect(scr), rect, corner, 24, 60, 130);
            let c = corner as u8;
            ui.painter().rect_filled(if liquid { rect.with_min_x(side.max.x) } else { rect }, egui::CornerRadius { nw: if liquid { 0 } else { c }, sw: if liquid { 0 } else { c }, ne: c, se: c }, t.s1);
            if !liquid {
                ui.painter().rect_filled(side, egui::CornerRadius { nw: 16, sw: 16, ne: 0, se: 0 }, t.s0);
                ui.painter().vline(side.max.x, rect.y_range(), egui::Stroke::new(1., t.edge()));
            }
            ui.painter().rect_stroke(rect, rad(corner), egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
            self.settings_pane(ui, rect.with_min_x(side.max.x + 1.));
            // Glass is for what navigates; the settings themselves stay on solid ground.
            if liquid {
                // From edge to edge, as in macOS 27: the glass goes on under the page, so it has no rim there.
                // Tinted first, so covers behind it stay a hint of colour under the list.
                ui.painter().rect_filled(side, egui::CornerRadius { nw: corner as u8, sw: corner as u8, ne: 0, se: 0 }, t.s1.gamma_multiply(0.6));
                let glass = ui.painter().with_clip_rect(side.with_min_x(side.min.x - 1.).expand2(vec2(0., 1.)));
                crate::liquid::popover_bg(&glass, &t, side.with_max_x(side.max.x + 60.), corner, k);
                ui.painter().vline(side.max.x, rect.y_range(), egui::Stroke::new(1., t.edge()));
                let d = t.dark as u8 as f32;
                let soft = crate::liquid::SurfaceColors::glass_fill(d);
                (self.t.s1, self.t.s2, self.t.s3) = (soft, soft, crate::liquid::SurfaceColors::glass_strong_fill(d));
                crate::liquid::with_on_glass(true, || self.settings_side(ui, side));
                self.t = t;
            } else {
                self.settings_side(ui, side);
            }
            crate::arrive::popup(ui, window, rect.center(), 0.97);
        });

        // Esc and a press outside go to whatever is open on top first.
        let floats = crate::modal::popups(ctx) + self.link.is_some() as usize;
        let was = ctx.data(|d| d.get_temp::<(usize, bool)>(float_id)).unwrap_or_default();
        let typing = ctx.memory(|m| m.focused()).is_some();
        ctx.data_mut(|d| d.insert_temp(float_id, (floats, typing)));
        crate::modal::popup(ctx, rect);
        let mut close = self.route != route;
        if floats == 0 && was.0 == 0 && k >= 1. {
            if !was.1 && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) && self.settings_pick.take().is_none() {
                close = true;
            }
            close |= ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)));
        }
        if close {
            self.settings_at = None;
            ctx.data_mut(|d| d.remove_temp::<(usize, bool)>(float_id));
        }
    }

    /// The search field and the list of pages.
    fn settings_side(&mut self, ui: &mut Ui, side: Rect) {
        let t = self.t;
        let field = Rect::from_min_size(side.min + vec2(12., 12.), vec2(side.width() - 24., 36.));
        let sid = Id::unique("settings-window-search");
        ui.painter().rect_filled(field, rad(if crate::glass::liquid_on() { 18. } else { 12. }), t.s2);
        icon(ui, icon!("search"), pos2(field.min.x + 19., field.center().y), 15., t.tm);
        let edit = Rect::from_min_max(pos2(field.min.x + 36., field.min.y), pos2(field.max.x - 30., field.max.y));
        let hint = egui::RichText::new("Search settings").font(font(13.)).color(t.tm);
        ui.put(edit, egui::TextEdit::singleline(&mut self.settings_q).id(sid).frame(egui::Frame::NONE).font(font(13.)).hint_text(hint).align(Align2::LEFT_CENTER).desired_width(edit.width()));
        if !self.settings_q.is_empty() {
            let b = Rect::from_center_size(pos2(field.max.x - 18., field.center().y), vec2(24., 24.));
            let hit = press(ui, "settings-window-clear", b);
            icon(ui, icon!("x"), b.center(), 13., if hit.hovered() { t.tx } else { t.tm });
            if hit.clicked() {
                self.settings_q.clear();
            }
        }

        let area = Rect::from_min_max(pos2(side.min.x, field.max.y + 8.), side.max - vec2(0., 8.));
        let root = self.settings_tab.page();
        let searching = !self.settings_q.trim().is_empty();
        let mut lui = App::region(ui, area);
        ScrollArea::vertical().id_salt("settings-list").auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let liquid = crate::glass::liquid_on();
            // One highlight slides to the open page, as in rust-glass's `nav_list`.
            let (slot, top) = (ui.painter().add(egui::Shape::Noop), ui.cursor().min.y);
            for (g, group) in Tab::SIDE.iter().enumerate() {
                if g > 0 {
                    let (r, _) = ui.allocate_exact_size(vec2(area.width(), 13.), Sense::hover());
                    ui.painter().hline((r.min.x + 14.)..=(r.max.x - 14.), r.center().y.round(), egui::Stroke::new(1., t.edge()));
                }
                for &tab in *group {
                    let me = tab == Tab::Me;
                    let (r, resp) = ui.allocate_exact_size(vec2(area.width(), if me { 52. } else { 38. }), Sense::click());
                    let r = r.shrink2(vec2(8., 1.));
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let on = ui.ctx().calm_bool_ease(Id::unique(("settings-side", tab)), tab == root && !searching, 0.16, ease_out);
                    let hot = ui.ctx().calm_bool_ease(Id::unique(("settings-side-hot", tab)), resp.hovered(), 0.12, ease_out);
                    if tab == root {
                        let feel = if liquid { crate::liquid::Tuning::new(0.34, 0.78) } else { crate::liquid::Tuning::new(0.28, 1.) };
                        let [y, h] = [("y", r.min.y - top), ("h", r.height())].map(|(k, v)| crate::liquid::spring(ui.ctx(), Id::unique(("settings-side-at", k)), v, feel, crate::liquid::dt(ui.ctx())));
                        let at = Rect::from_min_size(pos2(r.min.x, top + y), vec2(r.width(), h));
                        ui.painter().set(slot, egui::Shape::rect_filled(at, crate::settings::round(10., 18.), t.s3.gamma_multiply(on)));
                    }
                    let fill = hot * 0.5 * (1. - on);
                    ui.painter().rect_filled(r, crate::settings::round(10., 18.), t.s3.gamma_multiply(fill));
                    let x = if me {
                        let (pic, name) = (crate::profile::picture_uri(), self.profile_name());
                        self.avatar(ui, pic.as_deref(), pos2(r.min.x + 25., r.center().y), 17., name.as_deref());
                        r.min.x + 52.
                    } else {
                        crate::settings::badge(ui, &t, pos2(r.min.x + 21., r.center().y), 26., tab.badge());
                        r.min.x + 44.
                    };
                    let name = if me { self.profile_name().unwrap_or_else(|| "You".into()) } else { tab.title().into() };
                    trunc(ui.painter(), pos2(x, r.center().y), r.max.x - x - 10., &name, font_w(13.5, if me { Weight::Semi } else { Weight::Medium }), t.tx);
                    if tab == Tab::About && crate::update::available() {
                        ui.painter().circle_filled(pos2(r.max.x - 14., r.center().y), 4., t.ax);
                    }
                    if resp.clicked() {
                        (self.settings_tab, self.settings_pick) = (tab, None);
                        self.settings_q.clear();
                    }
                }
            }
        });
    }

    /// The open page under its title.
    fn settings_pane(&mut self, ui: &mut Ui, pane: Rect) {
        let t = self.t;
        let (tab, q) = (self.settings_tab.page(), self.settings_q.trim().to_string());
        let close = Rect::from_center_size(pos2(pane.max.x - 32., pane.min.y + 30.), vec2(36., 36.));
        let hit = crate::settings::bar_button(ui, &t, "settings-window-close", close, icon!("x"), 15., t.s2);
        if hit.clicked() {
            self.settings_at = None;
        }
        if let (Some(which), true) = (self.settings_pick, q.is_empty()) {
            return self.picker(ui, pane, which);
        }

        let x = pane.min.x + 26.;
        let title = if !q.is_empty() { "Search".into() } else if tab == Tab::Me { "Overview".into() } else { self.settings_title(ui.ctx(), tab) };
        trunc(ui.painter(), pos2(x, pane.min.y + 30.), close.min.x - x - 12., &title, font_w(20., Weight::Bold), t.tx);

        let key = if q.is_empty() { Some(tab) } else { None };
        let area = Rect::from_min_max(pos2(pane.min.x, pane.min.y + HEAD), pane.max - vec2(0., 1.));
        let mut lui = App::region(ui, area);
        let id = Id::unique(("settings-window-page", key));
        let seen = Id::unique("settings-window-seen");
        let t1 = ui.input(|i| i.time);
        let (was, since) = ui.data(|d| d.get_temp::<(Option<Tab>, f64)>(seen)).unwrap_or((key, 0.));
        let since = if was == key { since } else { t1 };
        // The page comes from the side of the list it is on: from below for one further down.
        let place = |k: Option<Tab>| Tab::SIDE.iter().copied().flatten().position(|&t| Some(t) == k);
        let from = if was == key { ui.data(|d| d.get_temp::<f32>(seen.with("from"))).unwrap_or(0.) } else { place(was).zip(place(key)).map_or(0., |(a, b)| if b > a { 14. } else { -14. }) };
        ui.data_mut(|d| {
            d.insert_temp(seen, (key, since));
            d.insert_temp(seen.with("from"), from);
        });
        let k = if reduced_motion() { 1. } else { ease_out_soft((((t1 - since) / 0.28) as f32).clamp(0., 1.)) };
        if k < 1. {
            ui.ctx().request_repaint();
        }
        ScrollArea::vertical().id_salt(id).auto_shrink(false).show(&mut lui, |ui| {
            ui.multiply_opacity(0.2 + 0.8 * k);
            let start = mark(ui);
            let top = ui.cursor().min.y;
            let used = self.settings_body(ui, (area.min.x + 24., area.max.x - 24.), top + 2., key, &q);
            shift(ui, start, vec2(0., from * (1. - k)), area);
            // Not `allocate_space`: text fields have moved the cursor down the page by now.
            ui.expand_to_include_rect(Rect::from_min_size(pos2(area.min.x, top), vec2(area.width(), used + 28.)));
        });
    }
}
