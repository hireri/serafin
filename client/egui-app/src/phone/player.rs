//! Phone UI: the expanded player and the track ⋯ sheet.
//! Mockup: `build`, `layout`, `GEO`, `S.p` / `S.m`, `queueView`, `lyricsView`, `setView`, `.ptop`, `.ctl`, `.about`, `#room`.
//!
//! The mini pill and this are one element: `PlayerAnim::p` morphs the pill into the full screen, `m` slides the controls down
//! for the lyrics / queue views. The shell calls [`App::phone_player`] every frame after `phone_mini`; it draws the cover,
//! title and artist for every `p > 0` (the mini stops drawing them then) and everything else fades in with `p`.
//! The lyrics and the queue are the desktop's own (`lyrics_view`, `queue_view`) laid out in a phone-width rect.

use crate::theme::Theme;
use super::layout::metrics;
use super::mini::player_drag;
use super::sheet;
use crate::app::{App, PlayerView};
use crate::gfx::*;
use crate::menu::{Item, Target};
use eframe::egui::{self, pos2, vec2, Color32, Context, CornerRadius, Id, Rect};

/// Whether the lyrics / queue list sits at its top, so a pull down there closes the player instead of scrolling it.
pub(crate) fn list_top_id() -> Id {
    Id::NULL.with("phone-list-top")
}

/// Where the lyrics / queue body ends this frame (it grows when the controls hide).
pub(crate) fn body_bottom_id() -> Id {
    Id::NULL.with("phone-body-bottom")
}

/// The seek and volume bars' rows this frame, then the room strip's: presses there move the bar (or tap the strip) and never
/// swipe to another track.
pub(crate) fn bars_id() -> Id {
    Id::NULL.with("phone-bars")
}

/// A list is coasting after the finger lifted, so it keeps taking scroll without the pointer over it.
pub(crate) fn fling_id() -> Id {
    Id::NULL.with("phone-list-fling")
}

/// Where the card's room strip goes this frame (nothing while it stays hidden), set by `player_card`.
pub(crate) fn room_id() -> Id {
    Id::NULL.with("phone-room")
}

/// The touch on a list caught it coasting, so its tap only stops it.
pub(crate) fn caught_id() -> Id {
    Id::NULL.with("phone-list-caught")
}

pub(crate) fn caught(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(caught_id())).unwrap_or(false)
}

pub(crate) fn flinging(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(fling_id())).unwrap_or(false)
}

fn sm(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// A track's ⋯ from the player carries the player-only rows (Listen together, Sleep timer, Visualizer).
pub(crate) fn from_player_id() -> Id {
    Id::NULL.with("pl-sheet-player")
}

fn backdrop_id() -> Id {
    Id::NULL.with("phone-player-backdrop")
}

/// The expanded player's blurred cover backdrop (or active MilkDrop visualizer) this frame, so modals opened
/// over it can paint the same blurred background aligned 1:1 in screen space without bleeding player UI controls through.
#[derive(Clone)]
pub(crate) struct Backdrop {
    /// The blurred covers, newest last, each with how far it has come in.
    pub art: Vec<(Option<egui::TextureId>, f32)>,
    pub anchor: Rect,
    pub milk: f32,
    pub card: Rect,
}

pub(crate) fn set_backdrop(ctx: &Context, b: Option<Backdrop>) {
    ctx.data_mut(|d| match b {
        Some(b) => {
            d.insert_temp(backdrop_id(), b);
        }
        None => d.remove::<Backdrop>(backdrop_id()),
    });
}

/// True on a phone when the expanded player's blurred backdrop is active behind modals.
pub(crate) fn has_backdrop(ctx: &Context) -> bool {
    super::is_phone() && ctx.data(|d| d.get_temp::<Backdrop>(backdrop_id())).is_some_and(|b| b.art.iter().any(|l| l.0.is_some()) || b.milk > 0.01)
}

/// Paints a modal/sheet surface using the expanded player's blurred backdrop (or blurred MilkDrop frame)
/// when open on a phone, otherwise falls back to a solid `t.s2` fill.
pub(crate) fn paint_modal_bg(ui: &egui::Ui, rect: Rect, corners: CornerRadius, t: &crate::theme::Theme) {
    if crate::glass::liquid_on() {
        super::liquid::sheet_bg(ui.painter(), t, rect, corners.nw.max(corners.ne) as f32, ui.opacity());
        return;
    }
    let b = super::is_phone()
        .then(|| ui.ctx().data(|d| d.get_temp::<Backdrop>(backdrop_id())))
        .flatten()
        .filter(|b| b.art.iter().any(|l| l.0.is_some()) || b.milk > 0.01);
    let Some(b) = b else {
        ui.painter().rect_filled(rect, corners, t.s2);
        ui.painter().rect_stroke(rect, corners, egui::Stroke::new(1., t.edge()), egui::StrokeKind::Inside);
        return;
    };
    let cover_a = (1. - b.milk).clamp(0., 1.);
    if cover_a > 0.01 {
        let uv = backdrop_uv(b.anchor, rect);
        if b.art.first().is_none_or(|l| l.0.is_none() || l.1 < 1.) || b.art.last().is_some_and(|l| l.0.is_none()) {
            ui.painter().rect_filled(rect, corners, t.s2);
        }
        for (tex, a) in b.art.iter().filter_map(|&(tex, a)| Some((tex?, a))) {
            egui::Image::new(sized(tex, 1.)).fit_to_exact_size(rect.size()).uv(uv).corner_radius(corners).tint(Color32::WHITE.gamma_multiply(a * cover_a)).paint_at(ui, rect);
        }
    }
    if b.milk > 0.01 {
        let op = ui.opacity();
        if !crate::viz_pm::paint_blur(ui.painter(), rect, b.card, corners, b.milk * op) && cover_a <= 0.01 {
            ui.painter().rect_filled(rect, corners, t.s2);
        }
    }
    let tint_a = if t.dark { 0.54 } else { 0.72 };
    ui.painter().rect_filled(rect, corners, t.s2.gamma_multiply(tint_a));
    let rim = Color32::from_white_alpha(if t.dark { 24 } else { 80 });
    ui.painter().rect_stroke(rect, corners, egui::Stroke::new(1., rim), egui::StrokeKind::Inside);
}

impl App {
    /// The expanded player for `p = anim.e() > 0`. `full` is the phone frame (from `phone::frame`).
    pub(crate) fn phone_player(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        if self.pl.song().is_none() {
            self.phone.anim.cancel_drag();
            if self.im.on {
                self.set_immersive(&ctx, false);
            }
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
            if self.im.on {
                self.set_immersive(&ctx, false);
            }
            return;
        }
        // Landscape or a tablet: the fullscreen layout, inside the same swipable card.
        let wide = super::layout::rail(full);
        let want_im = wide && e >= 0.001;
        if want_im != self.im.on {
            set_backdrop(&ctx, None);
            self.set_immersive(&ctx, want_im);
            (self.im.lyrics, self.im.queue) = (self.view == PlayerView::Lyrics, self.view == PlayerView::Queue);
        }
        // A tablet sideways is one set down to be watched: keep its screen on.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        crate::host::set_awake(wide && super::layout::tablet(full) && self.pl.playing);
        if wide {
            self.wide_card(ui, full);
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
        let base = self.phone.anim.mini_rect(full);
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
        let [seek, volume, room] = ctx.data(|d| d.get_temp::<[Rect; 3]>(bars_id())).unwrap_or([Rect::NOTHING; 3]);
        let list = if matches!(self.view, PlayerView::Lyrics | PlayerView::Queue) { body } else { Rect::NOTHING };
        if let Some(dir) = player_drag(&ctx, &mut self.phone.anim, zone, skip, &[list, seek, volume, room], e > 0.9, base.min.y - full.min.y) {
            if let Some(i) = self.pl.neighbour(dir) {
                self.pl.swipe_to(&ctx, i);
            }
        }
        if e < 0.001 {
            return;
        }
        let ui = &mut App::region(ui, rect);
        let shift = rect.min.y - full.min.y;
        let slot = full.translate(vec2(0., shift));
        let from = self.mini_thumb(&ctx, base);
        let ph = crate::player::PhoneCard { top: mt.top, bottom: mt.bottom, radius: rd, leaving: self.phone.anim.leaving, from, e, shift, fade: fo };
        self.player_card(ui, slot, full_a, (self.t.s0, self.t.dark), force, Some(ph));
        // Keep the focused tablet card's controls above the flying cover while fading out, matching Z-order at e == 0.
        let c = self.phone.anim.c.x.clamp(0., 1.);
        let card_a = (2. * c - 1.).max(0.) * (1. - 4. * e).max(0.);
        if card_a > 0. {
            self.phone_card(ui, rect, card_a);
        }
        // Over the card's controls, in the lane it left for it: the party's room strip, or the "Listen together" nudge.
        if let Some(r) = ctx.data(|d| d.get_temp::<Rect>(room_id())).filter(|r| r.is_positive()) {
            ui.set_opacity(full_a);
            self.room_strip(ui, r);
        }
    }
}

impl App {
    /// The expanded player on a wide screen: the fullscreen layout laid out in the phone's card, so it still grows out
    /// of the mini pill, a pull closes it, a sideways swipe changes track and the card's edges round off as it opens.
    fn wide_card(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let e = self.phone.anim.e();
        let (rect, rd) = (self.phone.anim.rect(full), self.phone.anim.radius_f32());
        let base = self.phone.anim.mini_rect(full);
        // The controls fade in over the last quarter, as on the card.
        let full_a = sm((e - 0.75) / 0.2);
        // With a panel open it scrolls instead of closing the card or changing track: the left half of a short screen, the
        // right half of a tall one (the top strip by the handle still pulls it down).
        let half = if full.height() < 600. { full.with_max_x(full.center().x) } else { full.with_min_x(full.center().x) };
        let skip = if self.im.lyrics || self.im.queue { half.with_min_y(full.min.y + 80.) } else { Rect::NOTHING };
        let [seek, volume, _] = ctx.data(|d| d.get_temp::<[Rect; 3]>(bars_id())).unwrap_or([Rect::NOTHING; 3]);
        if let Some(dir) = player_drag(&ctx, &mut self.phone.anim, full, skip, &[seek, volume], e > 0.9, base.min.y - full.min.y) {
            if let Some(i) = self.pl.neighbour(dir) {
                self.pl.swipe_to(&ctx, i);
            }
        }
        if e < 0.001 {
            return;
        }
        // Modals over the wide card fall back to a flat surface; the card's own backdrop is the fullscreen one.
        ctx.data_mut(|d| d.insert_temp(room_id(), Rect::NOTHING));
        // Laid out as on the full screen and carried by the card, so nothing reflows while it grows.
        let slot = full.translate(vec2(0., rect.min.y - full.min.y));
        let from = self.mini_thumb(&ctx, base);
        let from_card = self.phone.anim.c.x > 0.5;
        let fade = if from_card { sm(e / 0.25) } else { sm((e - 0.1) / 0.5) };
        self.im.card = Some(crate::player::immersive::WideCard { rect, screen: full, from, e, fade, leaving: self.phone.anim.leaving });
        let mut region = App::region(ui, rect);
        self.immersive_at(&mut region, slot, full_a, rd);
        // Keep the focused tablet card's controls above the flying cover while fading out, matching Z-order at e == 0.
        let c = self.phone.anim.c.x.clamp(0., 1.);
        let card_a = (2. * c - 1.).max(0.) * (1. - 4. * e).max(0.);
        if card_a > 0. {
            self.phone_card(&mut region, rect, card_a);
        }
    }
}

/// Moves a list by dragging it: the desktop views scroll by wheel only, so a drag over `area` is fed to them as wheel delta.
impl App {
    /// The playing music video over its cover in `cr` (the player's cover, or the mini's thumbnail, so it keeps playing minimized).
    /// Square covers and "Crop videos" / "Cropped" crop it to `cr`; otherwise `whole` letterboxes it at its own aspect.
    /// Returns true when the video completely covers `cr` (so the caller can skip drawing the thumbnail or duplicate glint).
    pub(crate) fn phone_video(&mut self, ui: &egui::Ui, cr: Rect, corners: CornerRadius, whole: bool, tint: Color32) -> bool {
        #[cfg(feature = "video")]
        {
            let ctx = ui.ctx().clone();
            let want = self.song_has_video(&ctx);
            if let Some((tex, a, vf)) = self.active_video(ui.painter(), want, false) {
                if whole {
                    let vr = Rect::from_center_size(cr.center(), vec2(cr.width(), cr.width() / a));
                    ui.painter().rect_filled(cr, corners, Color32::BLACK.gamma_multiply(vf));
                    egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(vr.size()).tint(tint.gamma_multiply(vf)).paint_at(ui, vr);
                } else {
                    egui::Image::new(sized(tex.id(), 1.)).fit_to_exact_size(cr.size()).uv(crop_uv(a, cr.width() / cr.height())).corner_radius(corners).tint(tint.gamma_multiply(vf)).paint_at(ui, cr);
                    crate::gfx::glint(ui, cr, corners, tint.gamma_multiply(vf));
                }
                return vf >= 0.999;
            }
            if want && self.video.as_ref().is_some_and(|v| v.waiting(self.pl.heard(), self.pl.dur())) {
                ui.painter().rect_filled(cr, corners, Color32::BLACK.gamma_multiply(0.35));
                crate::page::spinner(ui.painter(), cr.center(), (cr.height() * 0.1).clamp(8., 16.), ctx.input(|i| i.time) as f32, Color32::WHITE);
            }
            false
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (ui, cr, corners, whole, tint);
            false
        }
    }
}

const EXTRA: usize = 900_000;

/// What a menu sheet is about, shown at its top.
#[derive(Clone)]
struct Head {
    title: String,
    sub: String,
    art: Option<String>,
    round: bool,
    /// Id and kind, when it comes up from its row or card.
    lift: Option<(String, String)>,
    /// The colours of the page it was opened from, kept while it leaves.
    theme: Theme,
}

/// Where a page with its own colours leaves them for the menu opened on it.
pub(crate) fn menu_theme_id() -> egui::Id {
    egui::Id::NULL.with("menu-theme")
}

/// A dismissed track menu, kept so its sheet can slide out after `App::ctx_menu` is already clear: a tap on a ⋯ during the exit
/// then simply opens the next menu instead of being swallowed until the old one is gone.
type Leaving = (Head, Vec<Item<'static>>);

thread_local! {
    static LEAVING: std::cell::RefCell<Option<Leaving>> = const { std::cell::RefCell::new(None) };
}

fn menu_sheet(app: &App, ctx: &Context, open: &mut bool, head: &Head, items: &[Item<'static>]) -> Option<usize> {
    let t = &head.theme;
    let mut hit = None;
    let up = head.lift.as_ref().is_some_and(|(id, kind)| super::lift::is_up(ctx, id, kind));
    // On glass the item stands above the sheet, which then has no heading of its own.
    let blob = head.lift.is_some() && crate::glass::liquid_on();
    sheet::sheet_under(ctx, t, "ctx-sheet", open, if blob { super::lift::ROOM } else { 0. }, |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let top = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 60.));
        if !blob {
            let (title, sub, art) = if up { ("", "", None) } else { (head.title.as_str(), head.sub.as_str(), head.art.as_deref()) };
            sheet::head(ui, t, title, sub, art, head.round, !matches!(items.first(), Some(Item::Quick(_))));
        }
        for it in items {
            match it {
                Item::Divider => sheet::divider(ui, t),
                Item::Strip(_) => {}
                Item::Heading(s) => sheet::message(ui, t, s, 13.),
                Item::Quick(q) => hit = sheet::quick(ui, t, q).or(hit),
                Item::Action(i, label, ic) => {
                    let r = sheet::Item::new(label);
                    if sheet::row(ui, t, &ic.map_or(r, |ic| sheet::Item::new(label).icon(ic)), false).clicked() {
                        hit = Some(*i);
                    }
                }
                Item::Rich(i, label, sub, ic, art) => {
                    let mut r = sheet::Item::new(label).desc(sub).icon(ic);
                    r.art = art.as_deref();
                    r.round = *ic == icon!("martist");
                    if sheet::row(ui, t, &r, false).clicked() {
                        hit = Some(*i);
                    }
                }
                Item::Check(i, label, on) => {
                    if sheet::row(ui, t, &sheet::Item::new(label), *on).clicked() {
                        hit = Some(*i);
                    }
                }
                Item::Seg(_) => {}
            }
        }
        if up {
            super::lift::draw(ui, app, t, "ctx-sheet", (!blob).then_some(top));
        }
    });
    if hit.is_some() {
        *open = false;
    }
    hit
}

/// The track / item menu as a bottom sheet (`context_menu` on a phone). Returns the picked row of `items`.
pub(crate) fn track_sheet(app: &mut App, ctx: &Context, target: &Target, items: &[Item<'static>]) -> Option<usize> {
    LEAVING.with(|l| l.borrow_mut().take());
    let theme = ctx.data(|d| d.get_temp::<Theme>(menu_theme_id())).unwrap_or(app.t);
    let lifted = |id: &str, kind: &str| super::lift::is_up(ctx, id, kind).then(|| (id.to_string(), kind.to_string()));
    let song = |t: &crate::data::Track| Head { title: t.title.clone(), sub: t.artists.join(", "), art: t.thumbnail.clone(), round: false, lift: lifted(&t.id, "song"), theme };
    let plain = |title: String| Head { title, sub: String::new(), art: None, round: false, lift: None, theme };
    let head = match target {
        Target::Track(t) | Target::PlTrack(t, _) => song(t),
        Target::Item(i) => Head { title: i.title.clone(), sub: i.sub().to_string(), art: i.thumbnail.clone(), round: i.r#type == "artist", lift: lifted(&i.id, &i.r#type), theme },
        Target::Queue(i) => app.pl.track_at(*i).map_or_else(|| plain(String::new()), |t| song(&t)),
        Target::Tracks(ts, _) => plain(format!("{} songs", ts.len())),
        Target::VizStyle => plain("Visualizer".into()),
        Target::Sort(_) => plain("Sort songs".into()),
    };
    let mut items = items.to_vec();
    if ctx.data(|d| d.get_temp::<bool>(from_player_id())).unwrap_or(false) {
        items.extend([
            Item::Divider,
            Item::Action(EXTRA, "Listen together", Some(icon!("party"))),
            Item::Action(EXTRA + 4, "Audio output", Some(icon!("speaker"))),
            Item::Action(EXTRA + 1, "Sleep timer", Some(icon!("moon"))),
            Item::Action(EXTRA + 2, "Equalizer", Some(icon!("eq"))),
        ]);
        if app.opts.viz_style > 0 {
            let on = if app.im.on { app.im.viz } else { app.view == PlayerView::Viz };
            let label = if on { "Hide visualizer" } else { "Show visualizer" };
            items.push(Item::Action(EXTRA + 3, label, Some(icon!("viz"))));
        }
    }
    let mut open = true;
    let picked = menu_sheet(app, ctx, &mut open, &head, &items);
    if !open {
        LEAVING.with(|l| *l.borrow_mut() = Some((head, items)));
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
        Some(x) if x == EXTRA + 2 => {
            super::eq_ui::open(ctx);
            None
        }
        Some(x) if x == EXTRA + 4 => {
            super::output_ui::open(ctx);
            None
        }
        Some(x) if x == EXTRA + 3 => {
            if app.im.on {
                app.im.viz = !app.im.viz;
            } else {
                app.view = if app.view == PlayerView::Viz { PlayerView::Art } else { PlayerView::Viz };
                (app.pl.scroll, app.pl.qscroll) = (0., 0.);
            }
            None
        }
        p => p,
    }
}

/// Draws the dismissed track menu sliding out, until it has gone.
pub(crate) fn track_sheet_leaving(app: &App, ctx: &Context) {
    let Some((head, items)) = LEAVING.with(|l| l.borrow().clone()) else { return };
    menu_sheet(app, ctx, &mut false, &head, &items);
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
