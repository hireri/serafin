//! The top of "About & updates" (both layouts) and the phone's links.

use super::settings::nav_row;
use crate::app::App;
use crate::data::State;
use crate::gfx::{font, font_w, held, mark, press, rad, squish, wrapped, Weight};
use crate::update;
use eframe::egui::{pos2, vec2, Align2, Rect, Ui};

const REPO: &str = "https://github.com/hireri/serafin";

impl App {
    /// The banner, the name and version and the one button that checks, downloads and installs; returns the y below it.
    pub(crate) fn about_hero(&mut self, ui: &mut Ui, x: (f32, f32), y: f32) -> f32 {
        let (t, ctx) = (self.t, ui.ctx().clone());
        let banner = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, 250.));
        self.about_banner(ui, banner, crate::settings::round(16., 26.));
        // The baseline of the name; the version sits on it too.
        let mut y = banner.max.y + 50.;
        let name = ui.painter().text(pos2(x.0 + 16., y), Align2::LEFT_BOTTOM, "Serafin", font_w(30., Weight::Bold), t.tx);

        let state = update::latest().lock();
        let release = match &*state { State::Ready(r) => Some(r.clone()), _ => None };
        let (loading, failed) = (matches!(*state, State::Loading), matches!(*state, State::Failed(_)));
        drop(state);
        let new = release.as_ref().filter(|r| update::newer(&r.tag_name));
        let version = if update::dev() { "Development build" } else { update::VERSION };
        let line = if failed {
            format!("{version} · couldn't check for updates")
        } else if release.is_some() && new.is_none() {
            format!("{version} · up to date")
        } else {
            version.to_string()
        };
        ui.painter().text(pos2(name.max.x + 12., y - 4.), Align2::LEFT_BOTTOM, line, font(13.), t.tm);
        y += 16.;

        let w = if super::is_phone() { x.1 - x.0 } else { 280. };
        let r = Rect::from_min_size(pos2(x.0, y), vec2(w, 54.));
        let round = rad(if crate::glass::liquid_on() { 27. } else { 12. });
        let downloading = update::progress();
        let label = match (downloading, new) {
            (Some(p), _) => format!("Downloading {:.0}%", p * 100.),
            (None, Some(n)) => {
                let size = n.file().map_or(String::new(), |a| format!(" · {} MB", a.size.div_ceil(1_000_000)));
                format!("{} {}{size}", if update::dev() { "Install" } else { "Update to" }, n.tag_name)
            }
            _ if loading => "Checking…".into(),
            _ if failed => "Try again".into(),
            _ => "Check for updates".into(),
        };
        // A development build is ahead of the release it is offered, so that one isn't pushed.
        let main = new.is_some() && !update::dev();
        let hit = press(ui, "about-update", r);
        let live = downloading.is_none() && !loading;
        let k = if live { held(ui, &hit) } else { 0. };
        let mk = mark(ui);
        let (fill, ink) = if main && downloading.is_none() { (t.ax, t.on_ax) } else { (t.s2, if live { t.tx } else { t.tm }) };
        ui.painter().rect_filled(r, round, fill.lerp_to_gamma(ink, 0.1 * k));
        ui.painter().text(r.center(), Align2::CENTER_CENTER, &label, font_w(16., Weight::Semi), ink);
        if let Some(p) = downloading {
            // The same pill in the accent, seen only as far as the download is.
            let done = ui.painter().with_clip_rect(r.with_max_x(r.min.x + r.width() * p).intersect(ui.clip_rect()));
            done.rect_filled(r, round, t.ax);
            done.text(r.center(), Align2::CENTER_CENTER, &label, font_w(16., Weight::Semi), t.on_ax);
        }
        squish(ui, mk, r.center(), 1. - 0.02 * k);
        if live && (hit.clicked() || super::scroll::touch_hold_tap(ui, hit.rect).1) {
            super::gesture::haptic(super::gesture::Haptic::Tick);
            match new {
                Some(n) => match n.file() {
                    Some(a) => update::install(&ctx, a.clone()),
                    None => ctx.open_url(eframe::egui::OpenUrl::new_tab(&n.html_url)),
                },
                None => update::check(&ctx, true),
            }
        }
        y = r.max.y + 32.;

        if let Some((tag, notes)) = release.as_ref().map(|r| (&r.tag_name, r.notes())).filter(|(_, n)| !n.is_empty()) {
            let g = wrapped(ui.painter(), &notes, font(14.), t.tm, x.1 - x.0 - 32., 16);
            let card = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, g.size().y + 60.));
            ui.painter().rect_filled(card, crate::settings::round(16., 26.), if super::is_phone() { t.s1 } else { t.s2 });
            ui.painter().text(pos2(x.0 + 16., y + 25.), Align2::LEFT_CENTER, format!("What's new in {tag}"), font_w(16., Weight::Semi), t.tx);
            ui.painter().galley(pos2(x.0 + 16., y + 44.), g, t.tm);
            y = card.max.y + 22.;
        }
        y
    }

    /// Where to read more, and running setup again; returns the y below the group.
    pub(crate) fn about_links(&mut self, ui: &mut Ui, x: (f32, f32), y: f32) -> f32 {
        let rows = [
            (icon!("star"), "All releases"),
            (icon!("mlink"), "Source code"),
            (icon!("qmark"), "Report a problem"),
            (icon!("lock"), "Terms & privacy"),
            (icon!("revert"), "Run setup again"),
        ];
        let card = Rect::from_min_size(pos2(x.0, y), vec2(x.1 - x.0, rows.len() as f32 * 60.));
        ui.painter().rect_filled(card, crate::settings::round(16., 26.), if super::is_phone() { self.t.s1 } else { self.t.s2 });
        let open = |ui: &Ui, path: &str| ui.ctx().open_url(eframe::egui::OpenUrl::new_tab(format!("{REPO}{path}")));
        for (i, (ic, title)) in rows.iter().enumerate() {
            if nav_row(ui, &self.t, card, i, rows.len(), ic, title, "") {
                match i {
                    0 => open(ui, "/releases"),
                    1 => open(ui, ""),
                    2 => open(ui, "/issues/new"),
                    3 => self.link = Some(crate::link::Link::Terms),
                    _ => self.setup_again(ui.ctx()),
                }
            }
        }
        card.max.y
    }
}
