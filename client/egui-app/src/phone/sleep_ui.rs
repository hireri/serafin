//! Phone UI: sleep timer sheet and the player chip. `show` goes once per frame in the phone shell; `open` and `sleep_chip` start it.

use super::sheet::{self, Item};
use crate::app::App;
use crate::gfx::{font, font_w, icon_scaled, press, Weight};
use crate::sleep::Sleep;
use crate::theme::Theme;
use eframe::egui::{pos2, vec2, Align2, Color32, Context, Id, Pos2, Rect, Sense, Ui};
use std::time::{Duration, Instant};

const OPEN: &str = "sleep-open";
const STEP: u32 = 5;

enum Do {
    Set(Sleep),
    Add,
    Custom,
    Bedtime(bool, u16),
}

pub fn open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(OPEN), true));
}

/// Pill with a moon and the countdown, its top left at `at`. Draws nothing when no timer runs; a tap opens the sheet.
pub fn sleep_chip(ui: &mut Ui, sleep: &Sleep, at: Pos2, ink: Color32) {
    let Some(text) = sleep.chip() else { return };
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let rect = Rect::from_min_size(at, vec2(39. + crate::gfx::text_w(ui.painter(), &text, font(12.)), 26.));
    let hit = press(ui, "sleep-chip", rect);
    let gel = super::liquid::PressEffect::update(ui, &hit, 1.0);
    let body = gel.rect;
    let dark = (0.299 * ink.r() as f32 + 0.587 * ink.g() as f32 + 0.114 * ink.b() as f32) > 128.0;
    let t = Theme::new(265., 0.13, 0.012, dark);
    let corner = crate::glass::capsule((body.width(), body.height()));
    let radius = body.width().min(body.height()) * 0.5;
    super::liquid::surface(ui.painter(), &t, body, corner, radius, super::liquid::MaterialKind::Clear, 1.0, Some(&gel), None);
    let ix = body.center().x + (rect.min.x + 17. - rect.center().x) * gel.scale;
    let tx = body.center().x + (rect.min.x + 29. - rect.center().x) * gel.scale;
    icon_scaled(ui, icon!("moon"), pos2(ix, body.center().y), 14., gel.scale, ink);
    ui.painter().text(pos2(tx, body.center().y), Align2::LEFT_CENTER, text, font(12. * gel.scale), ink);
    if hit.clicked() {
        open(ui.ctx());
    }
}

/// Draws the sheet when opened, and toasts once when the fade-out starts. Call every frame.
pub fn show(ctx: &Context, t: &Theme, app: &mut App) {
    #[cfg(target_os = "android")]
    {
        let timed = matches!(app.sleep, Sleep::At(..));
        crate::android::set_shake_listen(timed);
        if crate::android::take_shake() && timed {
            app.sleep.extend_by(600);
            crate::toast::info("Added 10 minutes");
        }
    }
    let warned = Id::NULL.with("sleep-fade-toast");
    match app.sleep {
        Sleep::At(at, _) => {
            let left = at.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(Duration::from_millis(500));
            if left <= Duration::from_secs(30) && !ctx.data(|d| d.get_temp::<bool>(warned)).unwrap_or(false) {
                ctx.data_mut(|d| d.insert_temp(warned, true));
                crate::toast::info("Fading out... open the sleep timer to add 10 min");
            }
            if left > Duration::from_secs(30) {
                ctx.data_mut(|d| d.insert_temp(warned, false));
            }
        }
        _ => ctx.data_mut(|d| {
            d.insert_temp(warned, false);
        }),
    }
    let (oid, cid) = (Id::NULL.with(OPEN), Id::NULL.with("sleep-custom"));
    let mut open = ctx.data(|d| d.get_temp::<bool>(oid)).unwrap_or(false);
    let custom = ctx.data(|d| d.get_temp::<u32>(cid));
    let mut act = None;
    let mut new_custom = custom;
    sheet::sheet(ctx, t, "sleep", &mut open, |ui| match custom {
        None => main(ui, t, app, &mut act),
        Some(m) => {
            sheet::title(ui, t, "Custom timer");
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56. + 40.), Sense::hover());
            let c = pos2(r.center().x, r.min.y + 38.);
            for (n, (lab, d)) in [("\u{2212}", -1i32), ("+", 1)].into_iter().enumerate() {
                let b = Rect::from_center_size(pos2(c.x + if n == 0 { -98. } else { 98. }, c.y), vec2(56., 56.));
                if sheet::button(ui, lab, t.s3, t.tx, b) {
                    new_custom = Some((m as i32 + d * STEP as i32).clamp(STEP as i32, 480) as u32);
                }
            }
            ui.painter().text(c, Align2::CENTER_CENTER, format!("{m} min"), font_w(38., Weight::Bold), t.tx);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
            if sheet::button(ui, "Start", t.axc, t.tx, r) {
                act = Some(Do::Set(Sleep::minutes(m as u64)));
            }
        }
    });
    match act {
        Some(Do::Custom) => new_custom = Some(30),
        Some(Do::Add) => {
            if matches!(app.sleep, Sleep::At(..)) {
                app.sleep.extend_by(600);
                crate::toast::info("Added 10 minutes");
            }
        }
        Some(Do::Bedtime(wk, to)) => crate::sleep::accept(&mut app.opts, wk, to),
        Some(Do::Set(s)) => {
            app.sleep = s;
            open = false;
        }
        None => {}
    }
    if !open {
        new_custom = None;
    }
    ctx.data_mut(|d| {
        d.insert_temp(oid, open);
        match new_custom {
            Some(m) => {
                d.insert_temp(cid, m);
            }
            None => {
                d.remove::<u32>(cid);
            }
        }
    });
}

fn main(ui: &mut Ui, t: &Theme, app: &App, act: &mut Option<Do>) {
    sheet::title(ui, t, "Sleep timer");
    if let Some(text) = app.sleep.chip() {
        let timed = matches!(app.sleep, Sleep::At(..));
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
        ui.painter().rect_filled(r, 18., t.s1);
        ui.painter().text(pos2(r.min.x + 18., r.min.y + 18.), Align2::LEFT_CENTER, if timed { "Pauses in" } else { "Pauses" }, font(12.), t.tm);
        let big = if timed { text } else { "after this song".into() };
        ui.painter().text(pos2(r.min.x + 18., r.min.y + 44.), Align2::LEFT_CENTER, big, font_w(24., Weight::Bold), t.tx);
        let off = Rect::from_min_size(pos2(r.max.x - 12. - 88., r.center().y - 20.), vec2(88., 40.));
        if sheet::button(ui, "Turn off", Color32::from_rgb(0xf4, 0xf1, 0xf0), Color32::from_rgb(0x1a, 0x12, 0x14), off) {
            *act = Some(Do::Set(Sleep::Off));
        }
        if timed && sheet::button(ui, "+10 min", t.s3, t.tx, Rect::from_min_size(pos2(off.min.x - 8. - 92., off.min.y), vec2(92., 40.))) {
            *act = Some(Do::Add);
        }
        ui.add_space(8.);
    }
    let song = app.pl.song().map(|s| (s.title.clone(), s.artist.clone()));
    let end = song.as_ref().map(|(a, _)| a.as_str());
    let mut items = vec![Item::new("Off")];
    items.extend(["15 minutes", "30 minutes", "45 minutes", "60 minutes"].map(Item::new));
    let mut e = Item::new("End of this song");
    if let Some(s) = end {
        e = e.desc(s);
    }
    items.push(e);
    items.push(Item::new("Custom..."));
    let cur = match &app.sleep {
        Sleep::Off => Some(0),
        Sleep::EndOfSong(..) => Some(5),
        Sleep::At(..) => None,
    };
    for (n, it) in items.iter().enumerate() {
        if sheet::row(ui, t, it, cur == Some(n)).clicked() {
            *act = Some(match n {
                0 => Do::Set(Sleep::Off),
                1..=4 => Do::Set(Sleep::minutes([15, 30, 45, 60][n - 1])),
                5 => match song.clone() {
                    Some((a, b)) => Do::Set(Sleep::EndOfSong(a, b)),
                    None => continue,
                },
                _ => Do::Custom,
            });
        }
    }
    if let Some((wk, to)) = crate::sleep::offer(&app.opts) {
        if sheet::row(ui, t, &Item::new(&format!("Move bedtime to {}", crate::sleep::hhmm(to))), false).clicked() {
            *act = Some(Do::Bedtime(wk, to));
        }
    }
    ui.add_space(6.);
    sheet::message(ui, t, "Volume fades over the last 30 seconds.", 13.);
}
