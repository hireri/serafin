//! Phone UI: the output's name under the player controls and the "Audio output" sheet it opens (laid out like BitChord's).

use super::sheet;
use crate::app::App;
use crate::gfx::{font, font_w, icon, press, text_w, trunc, Weight};
use crate::theme::Theme;
use eframe::egui::{pos2, vec2, Context, Id, Pos2, Rect, Sense, Ui};

const OPEN: &str = "output-open";

/// Name and icon of where the sound goes. `user` names the phone itself.
fn current(user: Option<&str>) -> (String, &'static str) {
    #[cfg(target_os = "android")]
    let (kind, name) = crate::android::output();
    #[cfg(not(target_os = "android"))]
    let (kind, name) = (0, String::new());
    if kind != 0 {
        return (name, icon!("headphones"));
    }
    let name = user.and_then(|u| u.split_whitespace().next()).map_or_else(|| "This phone".into(), |u| format!("{u}’s Phone"));
    (name, icon!("phone"))
}

/// Icon and name, centred on `at`; a tap opens the sheet.
pub fn caption(ui: &mut Ui, t: &Theme, at: Pos2, max_w: f32, user: Option<&str>) {
    let (name, ic) = current(user);
    let f = font(12.);
    let w = text_w(ui.painter(), &name, f.clone()).min(max_w - 40.);
    let x = at.x - (w + 20.) / 2.;
    let hit = press(ui, "output-caption", Rect::from_center_size(at, vec2(w + 52., 32.)));
    icon(ui, ic, pos2(x + 7., at.y), 14., t.tm);
    trunc(ui.painter(), pos2(x + 20., at.y), w + 1., &name, f, t.tm);
    if hit.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(Id::NULL.with(OPEN), true));
    }
}

/// One 64 pt card: round icon, title, subtitle and an optional mark at the right end.
fn card(ui: &mut Ui, t: &Theme, key: &str, ic: &'static str, title: &str, sub: &str, mark: Option<&'static str>, on: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
    let hit = press(ui, key, r);
    let k = crate::gfx::held(ui, &hit);
    let from = crate::gfx::mark(ui);
    ui.painter().rect_filled(r, 16., t.tx.gamma_multiply(if on { 0.11 } else { 0.06 + 0.05 * k }));
    let c = pos2(r.min.x + 34., r.center().y);
    ui.painter().circle_filled(c, 20., t.tx.gamma_multiply(0.08));
    icon(ui, ic, c, 19., t.tx);
    let (x, w) = (r.min.x + 68., r.width() - 68. - 44.);
    trunc(ui.painter(), pos2(x, r.center().y - 9.), w, title, font_w(15., Weight::Semi), t.tx);
    trunc(ui.painter(), pos2(x, r.center().y + 11.), w, sub, font(12.), t.tm);
    if let Some(m) = mark {
        icon(ui, m, pos2(r.max.x - 24., r.center().y), 16., if on { t.tx } else { t.tm });
    }
    crate::gfx::squish(ui, from, r.center(), 1. - 0.02 * k);
    ui.add_space(6.);
    hit.clicked()
}

/// Call every frame.
pub fn show(ctx: &Context, t: &Theme, app: &mut App) {
    let id = Id::NULL.with(OPEN);
    let mut open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let (name, ic) = current(app.user_name().as_deref());
    let quality = app.pl.quality_label().map(|q| q.1);
    let (mut volume, mut other) = (None, false);
    sheet::sheet(ctx, t, "output", &mut open, |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        sheet::title(ui, t, "Audio output");
        card(ui, t, "out-here", ic, &name, "Playing here", Some(icon!("check")), true);
        other = card(ui, t, "out-other", icon!("headphones"), "Other devices", "Bluetooth and speakers", Some(icon!("fwd")), false);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
        ui.painter().rect_filled(r, 16., t.tx.gamma_multiply(0.06));
        icon(ui, icon!("vhi"), pos2(r.min.x + 24., r.center().y), 18., t.tm);
        let track = Rect::from_min_max(pos2(r.min.x + 48., r.center().y - 3.5), pos2(r.max.x - 18., r.center().y + 3.5));
        volume = crate::player::bar(ui, "out-vol", track, t.tx.gamma_multiply(0.22), t.tx, app.volume, false, &[]);
        ui.add_space(6.);
        if let Some(q) = &quality {
            card(ui, t, "out-quality", icon!("aqs"), "Audio quality", q, None, false);
        }
    });
    if let Some(v) = volume {
        app.volume = v;
        app.apply_volume();
    }
    if other {
        #[cfg(target_os = "android")]
        crate::android::output_switcher();
        open = false;
    }
    ctx.data_mut(|d| d.insert_temp(id, open));
}
