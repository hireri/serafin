//! Phone UI: the expanded player and the track ⋯ sheet.
//! Mockup: `build`, `layout`, `GEO`, `S.p` / `S.m`, `queueView`, `lyricsView`, `setView`, `.ptop`, `.ctl`, `.about`, `#room`.
//!
//! The mini pill and this are one element: `PlayerAnim::p` morphs the pill into the full screen, `m` slides the controls down
//! for the lyrics / queue views. The shell calls [`App::phone_player`] every frame after `phone_mini`; it draws the cover,
//! title and artist for every `p > 0` (the mini stops drawing them then) and everything else fades in with `p`.
//! The lyrics and the queue are the desktop's own (`lyrics_view`, `queue_view`) laid out in a phone-width rect.

use super::layout::metrics;
use super::mini::{mini_rect, player_drag};
use super::sheet;
use crate::app::{App, PlayerView};
use crate::gfx::*;
use crate::menu::{Item, Target};
use crate::player::{ease_in_out, ART_FADE};
use eframe::egui::{self, pos2, vec2, Color32, Context, CornerRadius, Id, Rect};

/// Height of the controls block from the seek bar to the segmented pill, without the room strip (mockup `#ctrl`).
const CTRL_H: f32 = 224.;
/// Where the title row starts in the cover view (just under the 411 square's last 52 px), and the controls below it.
const CTRL_TOP: f32 = 415.;
/// The lyrics / queue body starts here, under the compact header.
const BODY_TOP: f32 = 144.;
/// Left and right edges of the leading and trailing icons, from the screen edge.
const AXIS: f32 = 44.;

/// Whether the lyrics / queue list sits at its top, so a pull down there closes the player instead of scrolling it.
pub(crate) fn list_top_id() -> Id {
    Id::NULL.with("phone-list-top")
}

/// Where the lyrics / queue body ends this frame (it grows when the controls hide).
pub(crate) fn body_bottom_id() -> Id {
    Id::NULL.with("phone-body-bottom")
}

/// The seek and volume bars' rows this frame, where a sideways drag moves the bar and not the track.
pub(crate) fn bars_id() -> Id {
    Id::NULL.with("phone-bars")
}

/// A list is coasting after the finger lifted, so it keeps taking scroll without the pointer over it.
pub(crate) fn fling_id() -> Id {
    Id::NULL.with("phone-list-fling")
}

pub(crate) fn flinging(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(fling_id())).unwrap_or(false)
}

fn sm(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// A track's ⋯ from the player carries the player-only rows (Listen together, Sleep timer).
pub(crate) fn from_player_id() -> Id {
    Id::NULL.with("pl-sheet-player")
}

impl App {
    /// The expanded player for `p = anim.e() > 0`. `full` is the phone frame (from `phone::frame`).
    pub(crate) fn phone_player(&mut self, ui: &mut egui::Ui, full: Rect) {
        if self.pl.song().is_none() {
            self.phone.anim.cancel_drag();
            return;
        }
        let want = (self.view != PlayerView::Art) as u8 as f32;
        let a = &mut self.phone.anim;
        a.m.to = want;
        if a.e() < 0.01 {
            (a.m.x, a.m.v) = (want, 0.);
        }
        if let Some(v) = std::env::var("SERAFIN_DEV_P").ok().and_then(|v| v.parse::<f32>().ok()) {
            (a.p.x, a.p.to) = (v, v);
        }
        let e = a.e();
        // A pull that took the card all the way down is still a drag: `player_drag` must see its release, or the drag never ends.
        if e < 0.001 && !a.dragging() {
            return;
        }
        // The card is always dark: it sits on the cover's blur, so the app's light/dark mode must not leak into it.
        let app = self.t;
        if !app.dark {
            self.t = self.theme_for(true);
        }
        let force = self.opts.sync_player_theme.then_some(!app.dark);
        self.player_screen(ui, full, force);
        self.t = app;
    }

    /// The desktop sidebar card at phone size: it fills the morphing rect, so the pill grows into it and a pull slides it back down.
    fn player_screen(&mut self, ui: &mut egui::Ui, full: Rect, force: Option<bool>) {
        let ctx = ui.ctx().clone();
        let mt = metrics(&ctx, full);
        let e = self.phone.anim.e();
        let (rect, rd) = (self.phone.anim.rect(full), self.phone.anim.radius());
        let base = mini_rect(full, self.phone.anim.lift);
        // The controls fade in over the last quarter, so a pull down fades them out with the finger.
        let (fo, full_a) = (sm((e - 0.1) / 0.5), sm((e - 0.75) / 0.2));

        // A pull down closes and a sideways swipe changes track from anywhere that is not itself a list or a slider.
        let sc = self.pl.card_scroll;
        let art = self.view == PlayerView::Art;
        let end = ctx.data(|d| d.get_temp::<f32>(body_bottom_id())).unwrap_or(full.max.y - 360.);
        let body = Rect::from_min_max(pos2(full.min.x, full.min.y + mt.top + 108.), pos2(full.max.x, end));
        let list_top = ctx.data(|d| d.get_temp::<bool>(list_top_id())).unwrap_or(false);
        let skip = if art || list_top { Rect::NOTHING } else { body };
        let zone = if sc < 2. { full } else { Rect::NOTHING };
        let [seek, volume] = ctx.data(|d| d.get_temp::<[Rect; 2]>(bars_id())).unwrap_or([Rect::NOTHING; 2]);
        let list = if matches!(self.view, PlayerView::Lyrics | PlayerView::Queue) { body } else { Rect::NOTHING };
        player_drag(&ctx, &mut self.phone.anim, zone, skip, &[list, seek, volume], e > 0.9, base.min.y - full.min.y);
        if e < 0.001 {
            return;
        }
        let ui = &mut App::region(ui, rect);
        let shift = rect.min.y - full.min.y;
        let slot = full.translate(vec2(0., shift));
        let from = self.mini_thumb(&ctx, base);
        let ph = crate::player::PhoneCard { top: mt.top, bottom: mt.bottom, radius: rd, leaving: self.phone.anim.leaving, from, e, shift, fade: fo };
        self.player_card(ui, slot, full_a, self.t.s0, force, Some(ph));
    }
}

/// Moves a list by dragging it: the desktop views scroll by wheel only, so a drag over `area` is fed to them as wheel delta.
impl App {
    /// The playing music video over its cover in `cr` (the player's cover, or the mini's thumbnail, so it keeps playing minimized).
    /// Square covers and "Crop videos" / "Cropped" crop it to `cr`; otherwise `whole` letterboxes it at its own aspect.
    pub(crate) fn phone_video(&mut self, ui: &egui::Ui, cr: Rect, corners: CornerRadius, whole: bool, tint: Color32) {
        #[cfg(feature = "video")]
        {
            let ctx = ui.ctx().clone();
            let song = self.pl.song().map(|s| (s.vid().to_string(), s.thumbnail.clone()));
            let wide = song.as_ref().and_then(|(_, u)| u.as_deref()).and_then(|u| wide_aspect(&ctx, u, cr.size())).is_some_and(|a| a > 1.2);
            let on = wide && self.video_on && self.sources.can("yt", "video");
            let want = song.map(|s| s.0).filter(|v| on && !v.is_empty());
            let frame = self.video_frame(&ctx, want.as_deref(), self.video_h, false);
            let vf = ctx.calm_bool_ease(Id::NULL.with("phone-vid"), frame.is_some(), ART_FADE, ease_in_out);
            if let Some((tex, a)) = frame.filter(|_| vf > 0.) {
                if whole {
                    let vr = Rect::from_center_size(cr.center(), vec2(cr.width(), cr.width() / a));
                    ui.painter().rect_filled(cr, corners, Color32::BLACK.gamma_multiply(vf));
                    egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(vr.size()).tint(tint.gamma_multiply(vf)).paint_at(ui, vr);
                } else {
                    egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(cr.size()).uv(crop_uv(a, cr.width() / cr.height())).corner_radius(corners).tint(tint.gamma_multiply(vf)).paint_at(ui, cr);
                }
            }
            if want.is_some() && self.video.as_ref().is_some_and(|v| v.waiting(self.pl.heard(), self.pl.dur())) {
                ui.painter().rect_filled(cr, corners, Color32::BLACK.gamma_multiply(0.35));
                crate::page::spinner(ui.painter(), cr.center(), (cr.height() * 0.1).clamp(8., 16.), ctx.input(|i| i.time) as f32, Color32::WHITE);
            }
        }
        #[cfg(not(feature = "video"))]
        let _ = (ui, cr, corners, whole, tint);
    }
}

const EXTRA: usize = 900_000;

/// A dismissed track menu, kept so its sheet can slide out after `App::ctx_menu` is already clear: a tap on a ⋯ during the exit
/// then simply opens the next menu instead of being swallowed until the old one is gone.
#[derive(Clone)]
struct Leaving {
    heading: String,
    rows: Vec<(String, Option<&'static str>)>,
}

thread_local! {
    static LEAVING: std::cell::RefCell<Option<Leaving>> = const { std::cell::RefCell::new(None) };
}

/// The track / item menu as a bottom sheet (`context_menu` on a phone). Returns the picked row of `items`.
pub(crate) fn track_sheet(app: &mut App, ctx: &Context, target: &Target, items: &[Item<'static>]) -> Option<usize> {
    LEAVING.with(|l| l.borrow_mut().take());
    let heading = match target {
        Target::Track(t) | Target::PlTrack(t, _) => t.title.clone(),
        Target::Item(i) => i.title.clone(),
        Target::Queue(i) => app.pl.track_at(*i).map_or(String::new(), |t| t.title),
        Target::Tracks(ts, _) => format!("{} songs", ts.len()),
        Target::VizStyle => "Visualizer".into(),
    };
    // (menu row id, sheet row); headings are rows that do nothing.
    let mut rows: Vec<(Option<usize>, sheet::Item)> = vec![];
    for it in items {
        match it {
            Item::Heading(s) => rows.push((None, sheet::Item::new(s))),
            Item::Action(i, label, ic) => {
                let r = sheet::Item::new(label);
                rows.push((Some(*i), ic.map_or(r, |ic| sheet::Item::new(label).icon(ic))));
            }
            Item::Check(i, label, _) => rows.push((Some(*i), sheet::Item::new(label))),
            Item::Divider | Item::Seg(_) => {}
        }
    }
    if ctx.data(|d| d.get_temp::<bool>(from_player_id())).unwrap_or(false) {
        rows.push((Some(EXTRA), sheet::Item::new("Listen together").icon(icon!("party"))));
        rows.push((Some(EXTRA + 1), sheet::Item::new("Sleep timer").icon(icon!("moon"))));
    }
    let (ids, list): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let mut open = true;
    let t = app.t;
    let hit = sheet::list_sheet(ctx, &t, "ctx-sheet", &mut open, &heading, &list, None);
    let picked = hit.and_then(|n| ids[n]);
    if !open {
        let rows = list.iter().map(|r| (r.label.to_string(), r.icon)).collect();
        LEAVING.with(|l| *l.borrow_mut() = Some(Leaving { heading, rows }));
        ctx.data_mut(|d| d.remove::<bool>(from_player_id()));
        app.ctx_menu = None;
    }
    match picked {
        Some(EXTRA) => {
            super::party_ui::open_room_sheet(app);
            None
        }
        Some(x) if x == EXTRA + 1 => {
            super::sleep_ui::open(ctx);
            None
        }
        p => p,
    }
}

/// Draws the dismissed track menu sliding out, until it has gone.
pub(crate) fn track_sheet_leaving(app: &App, ctx: &Context) {
    let Some(l) = LEAVING.with(|l| l.borrow().clone()) else { return };
    let rows: Vec<sheet::Item> = l.rows.iter().map(|(label, ic)| ic.map_or(sheet::Item::new(label), |ic| sheet::Item::new(label).icon(ic))).collect();
    sheet::list_sheet(ctx, &app.t, "ctx-sheet", &mut false, &l.heading, &rows, None);
    if !sheet::visible(ctx, "ctx-sheet") {
        LEAVING.with(|l| l.borrow_mut().take());
    }
}

/// Dev: `SERAFIN_PHONE_PLAYER=art|lyrics|queue` opens the player on that view once a song is loaded (for `phone-shot.sh`).
pub fn dev_open(app: &mut App) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Ok(v) = std::env::var("SERAFIN_PHONE_PLAYER") else { return };
    if app.pl.song().is_none() || DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    app.view = match v.as_str() {
        "lyrics" => PlayerView::Lyrics,
        "queue" => PlayerView::Queue,
        _ => PlayerView::Art,
    };
    let a = &mut app.phone.anim;
    (a.p.x, a.p.to) = (1., 1.);
    a.m.x = (app.view != PlayerView::Art) as u8 as f32;
}
