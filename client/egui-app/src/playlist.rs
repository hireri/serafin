//! Making, filling and editing playlists: the name prompt, the page of one just made, "Add to playlist", songs dragged onto the
//! sidebar, and editing one on its own page. Phones and the desktop share the pages and differ in their bars and sizes.

use crate::app::{App, Route};
use crate::data::{Detail, State, Track};
use crate::gfx::*;
use crate::liquid::{self, MaterialKind};
use crate::phone::{layout, motion, scroll, sheet};
use crate::sources::SERAFIN;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Id, Key, Rect, Sense, Ui};
use std::collections::HashSet;
use std::sync::Arc;

pub(crate) const PICK: &str = "pl-pick";
const NAME: &str = "name-playlist";
/// Songs offered on a new playlist's page before anything is searched for.
const RECENT: usize = 30;
/// Typing rests this long before the songs are looked for.
const REST: f64 = 0.35;

/// The height of the line saying that some songs need a service.
pub(crate) const NEEDS_H: f32 = 36.;

/// The prompt for a new playlist, to hold `tracks`: its name, its picture (set by the file picker), and what keeps it.
#[derive(Clone)]
pub struct NameAsk {
    pub tracks: Vec<Track>,
    pub text: String,
    pub source: String,
    picture: Arc<std::sync::Mutex<Option<std::path::PathBuf>>>,
    /// The keepers are shown to choose from.
    choose: bool,
    /// The name takes the keyboard when it is next drawn.
    grab: bool,
    /// What the phone's picker was open for, when this is a page of it.
    back: Option<(egui::Pos2, Vec<Track>)>,
}

/// The popup that finds songs for a playlist.
#[derive(Clone)]
pub struct Fill {
    id: String,
    /// What it hangs from on the desktop.
    from: Rect,
    /// The field takes the keyboard when it is next drawn.
    grab: bool,
    query: String,
    /// What is searched for, and when the field last changed.
    asked: String,
    typed: f64,
    recent: Option<Vec<Track>>,
    /// The songs it had when this opened, which are not suggested. Those added since stay, ticked.
    had: Option<Vec<Track>>,
    /// What was found last, which stays up while the next search runs.
    kept: Option<(&'static str, Vec<Track>)>,
}

/// A playlist being edited on its page; nothing is sent before Done.
pub struct Edit {
    id: String,
    old: Arc<Detail>,
    title: String,
    about: String,
    /// Each song with a number of its own, so that one listed twice is two rows.
    rows: Vec<(usize, Track)>,
    picked: HashSet<usize>,
    /// The row being dragged, how far below its top it was taken, and where the pointer was last.
    drag: Option<(usize, f32, f32)>,
    /// How far the page is scrolled.
    off: f32,
    answer: Option<Answer>,
    /// The songs as they were before each change here, and after each one taken back.
    past: Vec<Vec<(usize, Track)>>,
    next: Vec<Vec<(usize, Track)>>,
}

impl Edit {
    /// Call before the songs change.
    fn note(&mut self) {
        self.past.push(self.rows.clone());
        self.next.clear();
    }

    pub fn source(&self) -> &str {
        self.old.item.source.as_deref().unwrap_or("yt")
    }
}

/// How editing ends.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Answer {
    Save,
    Drop,
}

/// Songs on their way to the sidebar, and the playlist under them: (id, title, source).
pub struct Carry {
    pub tracks: Vec<Track>,
    pub over: Option<(String, String, String)>,
}

/// A button on a page's own bar: glass where that is on.
fn bar_button(ui: &Ui, t: &Theme, key: &str, r: Rect, label: &str, primary: bool) -> bool {
    let (tint, ink) = if primary { (Some(t.ax), t.on_ax) } else { (None, t.tx) };
    let hit = if crate::phone::is_phone() {
        liquid::pill_button(ui, t, key, r, label, MaterialKind::Regular, tint, ink, 15.)
    } else {
        liquid::desktop_pill_button(ui, t, key, r, label, tint, ink, 14.)
    };
    hit.clicked()
}

/// The field around the title or the description at `r`. On phones it is as wide as the band behind a song.
pub(crate) fn field_of(r: Rect, about: bool) -> Rect {
    r.expand2(vec2(if crate::phone::is_phone() { 14. } else { 12. }, if about { 7. } else { 4. }))
}

/// The button on a phone's picture, `k` of the way in; drawn on after editing too, until it has faded.
pub(crate) fn picture_button(ui: &mut Ui, t: &Theme, at: egui::Pos2, k: f32) -> bool {
    const LABEL: &str = "Change picture";
    let b = Rect::from_center_size(at, vec2(text_w(ui.painter(), LABEL, font_w(15., Weight::Semi)) + 36., 40.));
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("pl-picture").max_rect(b));
    c.set_opacity(k);
    bar_button(&c, t, "pl-picture-btn", b, LABEL, false)
}

/// The empty field left behind by one just edited, fading.
pub(crate) fn field_left(ui: &Ui, t: &Theme, r: Rect, about: bool, ek: f32) {
    if ek > 0. {
        ui.painter().rect_filled(field_of(r, about), rad(10.), t.tx.gamma_multiply(0.06 * ek));
    }
}

/// [`App::edit_k`] while the edit is out of the app's hands, being drawn.
fn edit_k(ctx: &Context, id: &str, on: bool) -> f32 {
    ctx.calm_bool_ease(Id::unique(("pl-edit-k", id)), on, if reduced_motion() { 0. } else { 0.24 }, ease_out)
}

/// What a press on a song found does: a plus puts it on the playlist, which turns into a tick there.
fn add_mark(ui: &Ui, id: Id, c: egui::Pos2, size: f32, t: &Theme, on: bool) {
    let k = ui.ctx().calm_bool_ease(id.with("there"), on, 0.16, ease_out);
    let (uri, col, s) = if k > 0.5 { (icon!("check"), t.ax, 2. * k - 1.) } else { (icon!("plus"), t.tm, 1. - 2. * k) };
    icon_scaled(ui, uri, c, size, 0.5 + 0.5 * s, col.gamma_multiply(s));
}

/// A song picked while editing: its whole cover turns into the tick.
fn pick_mark(ui: &Ui, id: Id, art: Rect, corner: f32, t: &Theme, on: bool) {
    let k = ui.ctx().calm_bool_ease(id.with("picked"), on, 0.14, ease_out);
    if k > 0.005 {
        ui.painter().rect_filled(art, rad(corner), t.ax.gamma_multiply(0.88 * k));
        icon_scaled(ui, icon!("check"), art.center(), art.width() * 0.5, 0.7 + 0.3 * k, t.on_ax.gamma_multiply(k));
    }
}

/// The grip of a table's row `row`, always in the same place: the cover lies over it and slides aside, `ek` of the way, to show it.
pub(crate) fn grip_under(ui: &mut Ui, row: Rect, ek: f32, ink: Color32) {
    if ek <= 0. {
        return;
    }
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(row));
    c.set_clip_rect(ui.clip_rect().intersect(row.with_max_x(row.min.x + 7. + crate::page::GRIP_W * ek)));
    icon(&c, icon!("grip"), pos2(row.min.x + 16., row.center().y), 17., ink);
}

/// Over a cover that can be changed: it stays clear but for a small pencil in its corner, and a veil under the pointer.
fn pencil(ui: &Ui, r: Rect, corner: f32, hot: bool) {
    let p = ui.painter();
    if hot {
        p.rect_filled(r, rad(corner), Color32::from_black_alpha(70));
    }
    let big = r.width() > 140.;
    let (rim, inset, size) = if big { (19., 30., 19.) } else { (14., 20., 15.) };
    let c = if r.width() < 60. { r.center() } else { r.max - vec2(inset, inset) };
    p.circle_filled(c, rim, Color32::from_black_alpha(if hot { 210 } else { 150 }));
    icon(ui, icon!("pencil"), c, size, Color32::WHITE);
}

pub(crate) fn songs(n: usize) -> String {
    format!("{n} song{}", if n == 1 { "" } else { "s" })
}

impl App {
    /// Whether the user can change playlist `it`; the library knows it where a service's page does not say.
    pub fn owns(&self, it: &crate::data::Item) -> bool {
        (it.editable || self.data.library_item(&it.id).is_some_and(|i| i.editable))
            && !crate::live::is_liked_list(&it.id)
            && !crate::data::is_radio(&it.id)
            && self.sources.can(it.source.as_deref().unwrap_or("yt"), "playlist_write")
    }

    /// Asks for the name of a new playlist holding `tracks` (maybe none).
    pub fn new_playlist(&mut self, tracks: Vec<Track>) {
        self.name_ask = Some(NameAsk { tracks, text: String::new(), source: SERAFIN.into(), picture: Default::default(), choose: false, grab: true, back: None });
    }

    /// A new playlist's picture: the picked one, else the first song's cover. A press picks another.
    fn picture_tile(&self, ui: &mut Ui, tile: Rect, ask: &NameAsk) {
        let (t, p) = (self.t, ui.painter().clone());
        // The picked picture, else the first song's cover, which the playlist gets by itself.
        let can = self.sources.can(&ask.source, "image");
        let own = ask.picture.lock().unwrap().clone().filter(|_| can).map(|p| format!("file://{}", p.display()));
        let shown = own.or_else(|| ask.tracks.first().and_then(|t| t.thumbnail.clone()));
        let hit = ui.interact(tile, ui.scope_id().with("pl-new-pic"), if can { Sense::click() } else { Sense::hover() });
        if can && hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let ink = if can { t.tm } else { t.tf };
        if let Some(u) = &shown {
            self.thumb(ui, Some(u), tile, 14.);
            if can {
                pencil(ui, tile, 14., hit.hovered());
                crate::tip::tip(&hit, &t, "Change picture", false);
            }
        } else {
            p.rect_filled(tile, rad(14.), t.tx.gamma_multiply(if can && hit.hovered() { 0.13 } else { 0.09 }));
            icon(ui, icon!("plus"), tile.center() - vec2(0., 11.), 22., ink);
            p.text(tile.center() + vec2(0., 15.), Align2::CENTER_CENTER, "Picture", font_w(13., Weight::Semi), ink);
        }
        if !can {
            crate::tip::tip(&hit, &t, &format!("{} doesn’t let apps set a picture", self.sources.name(&ask.source)), false);
        } else if hit.clicked() {
            let (slot, ctx) = (ask.picture.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                if let Some(path) = crate::menu::ask_image() {
                    *slot.lock().unwrap() = Some(path);
                    ctx.request_repaint();
                }
            });
        }
    }

    /// The phone's new playlist: picture, name and keeper, from `at`; returns its height and whether Enter was pressed in the name.
    fn new_form(&self, ui: &mut Ui, at: egui::Pos2, w: f32, ask: &mut NameAsk) -> (f32, bool) {
        const PIC: f32 = 104.;
        let (t, p) = (self.t, ui.painter().clone());
        let tile = Rect::from_min_size(at, vec2(PIC, PIC));
        self.picture_tile(ui, tile, ask);
        let id = Id::unique("pl-new-name");
        let r = Rect::from_min_max(pos2(tile.max.x + 18., tile.center().y - 20.), pos2(at.x + w, tile.center().y + 20.));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        let te = c.put(r, egui::TextEdit::singleline(&mut ask.text).id(id).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(font_w(24., Weight::Bold)).text_color(t.tx).align(Align2::LEFT_CENTER)
            .hint_text(egui::RichText::new("Name").font(font_w(24., Weight::Bold)).color(t.tf)).desired_width(r.width()));
        crate::phone::ime::bind(ui.ctx(), &te, &mut ask.text);
        if std::mem::take(&mut ask.grab) {
            te.request_focus();
        }
        let (sw, col) = (1., t.tx.gamma_multiply(if te.has_focus() { 0.55 } else { 0.25 }));
        p.hline(r.x_range(), r.max.y + 2., egui::Stroke::new(sw, col));
        let enter = te.lost_focus() && crate::modal::enter(ui.ctx());

        // What keeps it: one row, which opens into the choices.
        let mut y = tile.max.y + 16.;
        if self.sources.with_cap("playlist_write").is_empty() {
            return (y - at.y, enter);
        }
        let r = Rect::from_min_size(pos2(at.x, y), vec2(w, 60.));
        let hit = press(ui, "pl-kept", r);
        let pe = crate::phone::liquid::PressEffect::update(ui, &hit, 0.8);
        if hit.clicked() {
            ask.choose = true;
        }
        let r = pe.rect;
        p.rect_filled(r, rad(16.), t.tx.gamma_multiply(0.08));
        let (logo, size) = crate::live::source_logo(&ask.source, 24.);
        icon_scaled(ui, logo, pos2(r.min.x + 30., r.center().y), size, pe.scale, t.tx);
        trunc(&p, pos2(r.min.x + 60., r.center().y - 10.), w - 104., &self.sources.name(&ask.source), font_w(16., Weight::Medium), t.tx);
        trunc(&p, pos2(r.min.x + 60., r.center().y + 11.), w - 104., &self.keep_line(ask), font(13.), t.tm);
        icon(ui, icon!("fwd"), pos2(r.max.x - 22., r.center().y), 15., t.tm);
        y += 60.;
        (y - at.y, enter)
    }

    /// What the chosen keeper means for the songs waiting.
    fn keep_line(&self, ask: &NameAsk) -> String {
        match (ask.source == SERAFIN, ask.tracks.len() - self.sources.fits(&ask.source, &ask.tracks).len()) {
            (true, _) => "Songs from anywhere".into(),
            (_, 0) => "Only its own songs".into(),
            (_, n) => format!("{n} of {} can’t go on it", songs(ask.tracks.len())),
        }
    }

    /// The phone's page of what can keep a new playlist: a sheet's usual rows. Picking one goes back.
    fn keep_page(&self, ui: &mut Ui, ask: &mut NameAsk) {
        let t = self.t;
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
        if glyph_button(ui, "pl-keep-back", pos2(head.min.x + 18., head.center().y), 44., icon!("back"), 22., t.tx).clicked() {
            ask.choose = false;
        }
        ui.painter().text(pos2(head.min.x + 48., head.center().y), Align2::LEFT_CENTER, "Save to", font_w(20., Weight::Bold), t.tx);
        let mut row = |ui: &mut Ui, src: &str| {
            let out = ask.tracks.len() - self.sources.fits(src, &ask.tracks).len();
            let (name, all) = (self.sources.name(src), out > 0 && out == ask.tracks.len());
            let desc = match out {
                _ if src == SERAFIN => Some("Songs from anywhere".to_string()),
                0 => None,
                _ if all => Some(format!("Only takes songs from {name}")),
                n => Some(format!("{n} of {} can’t go on it", songs(ask.tracks.len()))),
            };
            let (logo, size) = crate::live::source_logo(src, 24.);
            let mut it = sheet::Item::new(&name).icon(logo);
            (it.desc, it.icon_size, it.dim) = (desc.as_deref(), size, all);
            if sheet::row(ui, &t, &it, ask.source == src).clicked() && !all {
                ask.source = src.to_string();
                ask.choose = false;
            }
        };
        row(ui, SERAFIN);
        sheet::divider(ui, &t);
        sheet::message(ui, &t, "Only their own songs", 13.);
        for src in self.sources.with_cap("playlist_write") {
            row(ui, &src);
        }
    }

    /// The desktop's new playlist: the picture, and beside it the name over what keeps it, which opens a menu.
    fn desk_form(&self, c: &mut crate::modal::Card, ask: &mut NameAsk) {
        const PIC: f32 = 104.;
        const MENU: &str = "pl-keep-menu";
        use crate::live::source_logo;
        use crate::menu::Item;
        let (t, x, w, y) = (self.t, c.l, c.w, c.y);
        self.picture_tile(c.ui, Rect::from_min_size(pos2(x, y), vec2(PIC, PIC)), ask);
        let services = self.sources.with_cap("playlist_write");
        (c.l, c.w) = (x + PIC + 12., w - PIC - 12.);
        c.y = if services.is_empty() { y + (PIC - 46.) / 2. } else { y };
        c.field("pl-new-name", "", &mut ask.text, "Name");
        if !services.is_empty() {
            c.y = y + PIC - 46.;
            let out = |src: &str| ask.tracks.len() - self.sources.fits(src, &ask.tracks).len();
            let line = self.keep_line(ask);
            let row = |id: usize, src: &str| {
                let off = (out(src) > 0 && out(src) == ask.tracks.len()).then(|| format!("Only takes songs from {}", self.sources.name(src)));
                Item::Source { id, label: self.sources.name(src), logo: source_logo(src, 18.), on: ask.source == src, off }
            };
            let mut items = vec![row(0, SERAFIN), Item::Divider, Item::Heading("Only their own songs")];
            items.extend(services.iter().enumerate().map(|(n, src)| row(n + 1, src)));
            let (field, hit) = c.choice(MENU, source_logo(&ask.source, 20.), &self.sources.name(&ask.source), &line);
            let mut open = ask.choose != hit;
            if let Some(n) = crate::menu::show_sized(c.ui.ctx(), &t, MENU, &mut open, pos2(field.min.x, field.max.y + 6.), field, &items, field.width()) {
                ask.source = n.checked_sub(1).map_or_else(|| SERAFIN.to_string(), |n| services[n].clone());
                open = false;
            }
            ask.choose = open;
        }
        (c.l, c.w) = (x, w);
        c.y = y + PIC + 14.;
    }

    pub(crate) fn name_modal(&mut self, ctx: &Context) {
        const ID: &str = NAME;
        let phone = crate::phone::is_phone();
        let shown = if phone { crate::modal::kept(ctx, ID, self.name_ask.clone()) } else { self.name_ask.clone() };
        let Some(mut ask) = shown else { return };
        // A page of the song's menu wears that one's colours.
        let paged = phone && sheet::deeper(ctx, ID);
        let t = &if paged { ctx.data(|d| d.get_temp::<Theme>(crate::phone::player::menu_theme_id())).unwrap_or(self.t) } else { self.t };
        let (mut answer, mut leave) = (None, false);
        let chose = ask.choose;
        // Back and Esc leave the choices first, then the prompt.
        if ask.choose && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape) || i.consume_key(egui::Modifiers::NONE, Key::BrowserBack)) {
            ask.choose = false;
        }
        let closed = if phone {
            let mut open = self.name_ask.is_some();
            if ask.choose {
                sheet::own_back(ctx, ID);
            }
            let behind = |ui: &mut Ui| if paged { crate::phone::lift::draw_behind(ui, self, t, ID) };
            sheet::sheet_over(ctx, t, ID, &mut open, 0., behind, |ui| {
                // The two pages push each other sideways, like pages of the app, while the sheet takes the new one's height.
                let (choose, slide) = (ask.choose, Id::unique("pl-keep-page"));
                if ask.grab {
                    ui.ctx().data_mut(|d| d.remove::<motion::Spring>(slide));
                }
                let mut held = None;
                if choose {
                    match sheet::back_held(ui.ctx(), ui.clip_rect()) {
                        Some(scroll::Back::Held(k)) => held = Some(1. - k),
                        Some(scroll::Back::Commit) => ask.choose = false,
                        _ => {}
                    }
                }
                let k = motion::drag(ui.ctx(), slide, held, ask.choose as u8 as f32, motion::P).clamp(0., 1.);
                ui.add_space(6.);
                let (at, w, clip) = (ui.cursor().min, ui.available_width(), ui.clip_rect());
                let page = |ui: &mut Ui, key: &str, by: f32| {
                    let r = Rect::from_min_size(at + vec2(by * (w + 2. * layout::PAD), 0.), vec2(w, 4000.));
                    let mut c = ui.new_child(egui::UiBuilder::new().id_salt(key).max_rect(r));
                    c.set_clip_rect(clip);
                    c
                };
                let mut h = 0.;
                if !choose || k < 0.999 {
                    let mut c = page(ui, "form", -k);
                    if paged {
                        leave = sheet::page_title(&mut c, t, "New playlist", "", 12.);
                    } else {
                        sheet::title(&mut c, t, "New playlist");
                    }
                    c.add_space(6.);
                    let from = c.cursor().min;
                    let (fh, enter) = self.new_form(&mut c, from, w, &mut ask);
                    c.allocate_space(vec2(w, fh));
                    let ok = !ask.text.trim().is_empty();
                    answer = crate::modal::sheet_actions(&mut c, t, "Create", crate::modal::Kind::Primary, ok).or((ok && enter).then_some(true));
                    if !choose {
                        h = c.min_rect().height();
                    }
                }
                if choose || k > 0.001 {
                    let mut c = page(ui, "keepers", 1. - k);
                    self.keep_page(&mut c, &mut ask);
                    if choose {
                        h = c.min_rect().height();
                    }
                }
                ui.allocate_space(vec2(w, h));
            });
            // Its own page of choices takes a swipe back first.
            if (sheet::went_back(ctx, ID) | leave) && !ask.choose && !chose {
                if let Some(back) = ask.back.take().filter(|_| self.name_ask.is_some()) {
                    sheet::hand_over(ctx, ID, PICK, true);
                    (self.pl_pick, self.name_ask) = (Some(back), None);
                    return;
                }
            }
            !open
        } else {
            // A press outside the menu closes only that.
            if ask.choose {
                crate::modal::hold(ctx);
            }
            crate::modal::show(ctx, t, ID, 420., |c| {
                c.title(icon!("pl"), "New playlist");
                self.desk_form(c, &mut ask);
                let ok = !ask.text.trim().is_empty();
                answer = c.actions("Create", crate::modal::Kind::Primary, ok).or((ok && crate::modal::enter(c.ui.ctx())).then_some(true));
            })
        };
        // Already answered and only sliding away.
        if self.name_ask.is_none() {
            return;
        }
        if answer == Some(true) {
            let picture = ask.picture.lock().unwrap().clone().filter(|_| self.sources.can(&ask.source, "image"));
            self.data.create_playlist(ctx, &ask.source, ask.text.trim().into(), self.sources.fits(&ask.source, &ask.tracks), picture);
        }
        self.name_ask = (answer.is_none() && !closed).then_some(ask);
    }

    /// Puts `tracks` on the playlist `id`; `quiet` where a tick already tells.
    pub(crate) fn file(&mut self, ctx: &Context, (id, title, source): (&str, &str, &str), tracks: &[Track], quiet: bool) {
        let go = self.sources.fits(source, tracks);
        if go.is_empty() {
            let (data, ctx, id, title, tracks) = (self.data.clone(), ctx.clone(), id.to_string(), title.to_string(), tracks.to_vec());
            return crate::toast::offer(format!("“{title}” only takes songs from {}", self.sources.name(source)), "Copy to Serafin", move || data.copy_playlist(&ctx, &id, &title, tracks));
        }
        self.pl_ticked.push(id.to_string());
        let out = tracks.len() - go.len();
        self.data.put_songs(ctx, id, title.to_string(), go, out, quiet);
    }

    /// "Add to playlist": the user's own playlists, last used first, ticked where the songs are already. It stays open, so
    /// that several can be ticked.
    pub fn playlist_picker(&mut self, ctx: &Context) {
        let made = self.data.open_new.lock().unwrap().take();
        if let Some(id) = made {
            self.open(Route::Album, Some(("playlists", id)));
        }
        let phone = crate::phone::is_phone();
        let live = self.pl_pick.is_some();
        if !live && !self.pl_ticked.is_empty() {
            for id in std::mem::take(&mut self.pl_ticked) {
                self.pl_used.retain(|u| *u != id);
                self.pl_used.insert(0, id);
            }
            self.pl_used.truncate(50);
        }
        let shown = if phone { crate::modal::kept(ctx, PICK, self.pl_pick.clone()) } else { self.pl_pick.clone() };
        let Some((at, tracks)) = shown else {
            self.pl_find = None;
            crate::menu::closing(ctx, &self.t, PICK);
            return;
        };
        // A playlist made since the library was last on screen has to be in the list.
        self.sync_library(ctx);
        let query = self.pl_find.clone().unwrap_or_default().to_lowercase();
        // (id, title, source, line under it, picture)
        let mut lists: Vec<(String, String, String, String, Option<String>)> = self
            .lib_items
            .iter()
            .filter(|i| i.kind == 1 && i.editable && i.off.is_none() && !crate::live::is_liked_list(&i.id) && !self.editing(&i.id) && self.pl_from.as_ref() != Some(&i.id))
            .filter_map(|i| Some((i, i.source.clone().filter(|s| self.sources.can(s, "playlist_write"))?)))
            .map(|(i, src)| {
                let sub = if self.sources.fits(&src, &tracks).is_empty() { format!("Only {} songs", self.sources.name(&src)) } else { i.sub.clone() };
                (i.id.clone(), i.title.clone(), src, sub, i.thumb.clone())
            })
            .collect();
        let many = lists.len() > 8;
        lists.retain(|l| l.1.to_lowercase().contains(&query));
        // Those that can't take any of the songs go last.
        lists.sort_by_key(|l| (self.sources.fits(&l.2, &tracks).is_empty(), self.pl_used.iter().position(|u| *u == l.0).unwrap_or(usize::MAX)));
        // Those are one line that says so.
        let fit = lists.iter().take_while(|l| !self.sources.fits(&l.2, &tracks).is_empty()).count();
        let rest = (fit < lists.len()).then(|| {
            let off = lists.split_off(fit);
            let whose = if off.iter().all(|l| l.2 == off[0].2) { format!("Only {} songs", self.sources.name(&off[0].2)) } else { "Only their own service’s songs".into() };
            let n = off.len();
            (format!("{n} playlist{} unavailable", if n == 1 { "" } else { "s" }), whose, off.into_iter().take(3).map(|l| l.4).collect::<Vec<_>>())
        });
        // Whether the songs are on it: known once its page is there, which only rows on screen ask for. Until then, what was
        // just picked is ticked, so a tap shows at once.
        let (data, picked) = (self.data.clone(), self.pl_ticked.clone());
        let has = |ctx: &Context, id: &str| data.detail(ctx, "playlists", id).ready().map_or_else(|| picked.iter().any(|p| p == id), |p| tracks.iter().all(|t| p.tracks.iter().any(|h| h.id == t.id)));
        let t = self.t;
        let (mut open, mut new, mut hit) = (live, false, None);
        if phone {
            let paged = sheet::deeper(ctx, PICK);
            // Its menu's colours, as a page of that.
            let t = if paged { ctx.data(|d| d.get_temp::<Theme>(crate::phone::player::menu_theme_id())).unwrap_or(t) } else { t };
            let mut back = false;
            let mut find_in = self.pl_find.take();
            let find = &mut find_in;
            let what = match &tracks[..] {
                [t] => t.title.clone(),
                ts => songs(ts.len()),
            };
            // The song this is a page of the menu of goes back to its row meanwhile.
            let behind = |ui: &mut Ui| if paged { crate::phone::lift::draw_behind(ui, self, &t, PICK) };
            sheet::sheet_over(ctx, &t, PICK, &mut open, 0., behind, |ui| {
                let done = text_w(ui.painter(), "Done", font_w(16., Weight::Semi)) + 24.;
                let tools = done + if many { 44. } else { 0. };
                let r = if paged {
                    let top = ui.cursor().min;
                    back = sheet::page_title(ui, &t, "Add to playlist", &what, tools + 12.);
                    Rect::from_min_size(top, vec2(ui.available_width(), 52.))
                } else {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
                    trunc(ui.painter(), pos2(r.min.x + 4., r.center().y - 11.), r.width() - tools - 12., "Add to playlist", font_w(20., Weight::Bold), t.tx);
                    trunc(ui.painter(), pos2(r.min.x + 4., r.center().y + 12.), r.width() - tools - 12., &what, font(13.), t.tm);
                    r
                };
                let b = Rect::from_min_max(pos2(r.max.x - done, r.min.y + 4.), pos2(r.max.x, r.max.y - 4.));
                let hit_done = press(ui, "pick-done", b);
                ui.painter().text(b.center(), Align2::CENTER_CENTER, "Done", font_w(16., Weight::Semi), if hit_done.is_pointer_button_down_on() { t.ax.gamma_multiply(0.6) } else { t.ax });
                if hit_done.clicked() {
                    hit = Some(usize::MAX);
                }
                let mut fresh = false;
                if many {
                    let c = pos2(b.min.x - 22., r.center().y);
                    if glyph_button(ui, "pick-find", c, 44., icon!("search"), 21., if find.is_some() { t.ax } else { t.tx }).clicked() {
                        *find = if find.is_some() { None } else { fresh = true; Some(String::new()) };
                    }
                }
                ui.add_space(6.);
                if let Some(q) = find {
                    crate::modal::sheet_field(ui, &t, q, "Find a playlist", fresh);
                    ui.add_space(8.);
                }
                new = sheet::row(ui, &t, &sheet::Item::new("New playlist").icon(icon!("plus")), false).clicked();
                for (n, (id, title, _, sub, art)) in lists.iter().enumerate() {
                    let near = ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, vec2(10., 60.)));
                    let mut it = sheet::Item::new(title).desc(sub).icon(icon!("pl"));
                    it.art = art.as_deref();
                    if sheet::row(ui, &t, &it, near && has(ui.ctx(), id)).clicked() {
                        hit = Some(n);
                    }
                }
                if let Some((many, why, arts)) = &rest {
                    sheet::stack(ui, &t, many, why, arts);
                }
            });
            self.pl_find = find_in;
            if back | sheet::went_back(ctx, PICK) {
                if let Some(menu) = self.pl_back.take().filter(|_| live) {
                    sheet::hand_over(ctx, PICK, "ctx-sheet", true);
                    (self.ctx_menu, self.pl_pick) = (Some(menu), None);
                    return;
                }
            }
        } else {
            // Typing narrows the list down.
            for e in ctx.input(|i| i.events.clone()) {
                match e {
                    egui::Event::Text(s) if many || self.pl_find.is_some() => self.pl_find.get_or_insert_default().push_str(&s),
                    egui::Event::Key { key: Key::Backspace, pressed: true, .. } => {
                        if let Some(q) = &mut self.pl_find {
                            q.pop();
                        }
                    }
                    _ => {}
                }
            }
            let head = match self.pl_find.as_deref().filter(|q| !q.is_empty()) {
                Some(q) => format!("“{q}”"),
                None if many => "Add to playlist · type to find".into(),
                None => "Add to playlist".into(),
            };
            let scrolled = ctx.data(|d| d.get_temp::<f32>(Id::unique(PICK).with("scroll"))).unwrap_or(0.);
            let first = (scrolled / 45.) as usize;
            let near = first.saturating_sub(2)..first + (ctx.content_rect().height() / 45.) as usize;
            let mut items = vec![crate::menu::Item::Heading(&head), crate::menu::Item::Action(lists.len(), "New playlist…", Some(icon!("plus")))];
            if !lists.is_empty() {
                items.push(crate::menu::Item::Divider);
            }
            items.extend(lists.iter().enumerate().map(|(n, (id, title, _, sub, art))| crate::menu::Item::Pick { id: n, label: title, sub: sub.clone(), art: art.clone(), on: near.contains(&n) && has(ctx, id), dim: false, round: false }));
            if let Some((many, why, arts)) = &rest {
                items.push(crate::menu::Item::Stack(many.clone(), why.clone(), arts.clone()));
            }
            match crate::menu::show(ctx, &t, PICK, &mut open, at, Rect::NOTHING, &items) {
                Some(n) if n == lists.len() => new = true,
                n => hit = n,
            }
        }
        if !live {
            return;
        }
        if new {
            if phone {
                sheet::hand_over(ctx, PICK, NAME, false);
            }
            self.new_playlist(tracks.clone());
            if let Some(a) = self.name_ask.as_mut().filter(|_| phone) {
                a.back = Some((at, tracks.clone()));
            }
        }
        if new || !open || hit == Some(usize::MAX) {
            self.pl_pick = None;
        }
        if let Some((id, title, src, ..)) = hit.and_then(|n| lists.get(n)) {
            if !has(ctx, id) {
                self.file(ctx, (id, title, src), &tracks, true);
            } else if let Some(p) = self.data.detail(ctx, "playlists", id).ready() {
                let gone: Vec<Track> = p.tracks.iter().filter(|h| tracks.iter().any(|t| t.id == h.id)).cloned().collect();
                // One song is a tap to put back, many are not.
                if gone.len() == 1 { self.data.take_songs(ctx, id, &gone) } else { self.data.remove_from_playlist(ctx, id, &gone) }
            }
        }
    }

    /// Songs held over the page: what they would go on, and letting them go there.
    pub(crate) fn carry(&mut self, ctx: &Context) {
        let Some(c) = &self.pl_carry else { return };
        let (at, up, esc) = ctx.input(|i| (i.pointer.latest_pos(), !i.pointer.any_down(), i.key_pressed(Key::Escape)));
        if esc || up {
            let c = self.pl_carry.take();
            if let Some(Carry { tracks, over: Some((id, title, src)) }) = c.filter(|_| !esc) {
                self.file(ctx, (&id, &title, &src), &tracks, false);
            }
            return ctx.request_repaint();
        }
        let Some(at) = at else { return };
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let t = self.t;
        let what = match &c.tracks[..] {
            [t] => t.title.clone(),
            ts => songs(ts.len()),
        };
        let (text, over) = match &c.over {
            Some((_, _, src)) if self.sources.fits(src, &c.tracks).is_empty() => (format!("Only songs from {}", self.sources.name(src)), false),
            Some((_, title, _)) => (format!("Add to “{title}”"), true),
            None => (what, false),
        };
        egui::Area::new(Id::unique("pl-carry")).order(egui::Order::Tooltip).fixed_pos(at + vec2(14., 10.)).constrain(false).interactable(false).show(ctx, |ui| {
            let w = text_w(ui.painter(), &text, font_w(13., Weight::Medium)).min(240.);
            let (r, _) = ui.allocate_exact_size(vec2(w + 52., 34.), Sense::hover());
            liquid::tooltip_bg(ui.painter(), &t, r, 17., 1.);
            icon(ui, if over { icon!("plus") } else { icon!("song") }, pos2(r.min.x + 20., r.center().y), 16., if over { t.ax } else { t.tm });
            trunc(ui.painter(), pos2(r.min.x + 36., r.center().y), w + 2., &text, font_w(13., Weight::Medium), t.tx);
        });
        ctx.request_repaint();
    }

    /// Opens playlist `id`'s page and edits it there, once its songs are there.
    pub(crate) fn edit_page(&mut self, id: &str) {
        self.open(Route::Album, Some(("playlists", id.to_string())));
        self.pl_edit_ask = Some(id.to_string());
    }

    /// Opens playlist `id`'s page with the popup that finds songs for it, hanging from `at`.
    pub(crate) fn fill_page(&mut self, id: &str, at: Rect) {
        self.open(Route::Album, Some(("playlists", id.to_string())));
        self.pl_fill = None;
        self.find_songs(id, at);
    }

    /// Called as playlist `id`'s page is drawn: starts editing it if that was asked for.
    pub(crate) fn playlist_ready(&mut self, id: &str, p: &Arc<Detail>) {
        // Not for a page sliding away.
        let here = self.route == Route::Album && self.sel.as_ref().is_some_and(|s| s.1 == id);
        if !here || !self.owns(&p.item) {
            return;
        }
        if self.pl_edit_ask.as_deref() == Some(id) {
            self.pl_edit_ask = None;
            self.pl_edit = Some(Edit { id: id.into(), old: p.clone(), title: p.item.title.clone(), about: p.description.clone().unwrap_or_default(), rows: p.tracks.iter().cloned().enumerate().collect(), picked: HashSet::new(), drag: None, off: 0., answer: None, past: vec![], next: vec![] });
        }
    }

    /// Opens the popup that finds songs for playlist `id`, hanging from `from`; pressed again it closes.
    pub(crate) fn find_songs(&mut self, id: &str, from: Rect) {
        self.pl_fill = (!self.finding(id)).then(|| Fill { id: id.into(), from, grab: true, query: String::new(), asked: String::new(), typed: 0., recent: None, had: None, kept: None });
    }

    pub(crate) fn finding(&self, id: &str) -> bool {
        self.pl_fill.as_ref().is_some_and(|f| f.id == id)
    }

    /// What the popup offers and what that is, or why there is nothing.
    fn found(&mut self, ctx: &Context, f: &mut Fill, p: &Detail) -> (&'static str, Result<Vec<Track>, String>) {
        let src = p.item.source.clone().unwrap_or_else(|| "yt".into());
        let now = ctx.input(|i| i.time);
        if f.query.trim() != f.asked {
            if f.query.trim().is_empty() || now - f.typed > REST {
                f.asked = f.query.trim().to_string();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((REST - (now - f.typed)).max(0.) + 0.01));
            }
        }
        // Only what the playlist can hold is offered.
        if !f.asked.is_empty() {
            let r = self.data.search(ctx, &f.asked);
            let r = match &*r.lock() {
                State::Ready(v) if v.is_empty() => Err("No songs found".into()),
                State::Ready(v) => Some(self.sources.fits(&src, v)).filter(|v| !v.is_empty()).ok_or_else(|| format!("No songs from {} here", self.sources.name(&src))),
                State::Failed(e) => Err(e.clone()),
                _ => Err("Searching…".into()),
            };
            return ("Songs", r);
        }
        if !p.tracks.is_empty() {
            if let Some(v) = self.data.suggestions(ctx, &f.id, &p.tracks).ready() {
                let v = self.sources.fits(&src, &crate::data::fit(&v, f.had.get_or_insert_with(|| p.tracks.clone())));
                if !v.is_empty() {
                    return ("Suggested", Ok(v.into_iter().take(RECENT).collect()));
                }
            }
        }
        if f.recent.is_none() {
            self.data.ensure_history(ctx);
            let mut seen = HashSet::new();
            let mut fresh = |t: &Track| !t.unavailable && !t.id.is_empty() && seen.insert(crate::data::song_key(t));
            match &*self.data.history.lock() {
                State::Ready(l) => f.recent = Some(l.0.iter().rev().map(|p| &p.track).filter(|t| fresh(t)).take(RECENT).cloned().collect()),
                State::Failed(_) => f.recent = Some(self.pl.played_tracks().into_iter().filter(|t| fresh(t)).take(RECENT).collect()),
                _ => {}
            }
        }
        let recent = f.recent.as_ref().map(|v| self.sources.fits(&src, v)).filter(|v| !v.is_empty());
        ("Recently played", recent.ok_or_else(|| "Search for a song to add".into()))
    }

    /// The phone's songs, each a button that puts it on the playlist or takes it off again.
    fn found_rows(&mut self, ui: &mut Ui, list: &[Track], p: &Detail) {
        let (t, w) = (self.t, ui.available_width());
        let rh = self.row_metrics().0;
        let mut hit = None;
        for (n, tk) in list.iter().enumerate() {
            let (_, r) = ui.allocate_space(vec2(w, rh));
            if !ui.is_rect_visible(r) {
                continue;
            }
            let there = p.tracks.iter().find(|h| h.id == tk.id);
            let resp = press(ui, ("pl-song", n), r);
            self.pl_song(ui, r, tk, 52.);
            let c = pos2(r.max.x - 16., r.center().y);
            add_mark(ui, resp.id, c, 21., &t, there.is_some());
            if resp.clicked() {
                crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
                hit = Some((tk.clone(), there.cloned()));
            }
        }
        self.found_hit(ui.ctx(), p, hit);
    }

    /// Puts the song pressed on the playlist `p`, or takes the one already there off.
    fn found_hit(&mut self, ctx: &Context, p: &Detail, hit: Option<(Track, Option<Track>)>) {
        let src = p.item.source.clone().unwrap_or_else(|| "yt".into());
        match hit {
            Some((_, Some(there))) => self.data.take_songs(ctx, &p.item.id, &[there]),
            Some((tk, None)) => self.file(ctx, (&p.item.id, &p.item.title, &src), &[tk], true),
            None => {}
        }
    }

    /// The popup that finds songs for a playlist. It stays open, so that several can be added.
    pub(crate) fn add_songs(&mut self, ctx: &Context) {
        const ID: &str = "add-songs";
        let phone = crate::phone::is_phone();
        let shown = if phone { crate::modal::kept(ctx, ID, self.pl_fill.clone()) } else { self.pl_fill.clone() };
        let Some(mut f) = shown else {
            if !phone {
                crate::menu::closing(ctx, &self.t, ID);
            }
            return;
        };
        let Some(p) = self.data.detail(ctx, "playlists", &f.id).ready() else { return };
        let (t, now) = (self.t, ctx.input(|i| i.time));
        let before = f.query.clone();
        let (mut what, mut list) = self.found(ctx, &mut f, &p);
        let fresh = list.is_ok();
        match &list {
            Ok(v) => f.kept = Some((what, v.clone())),
            Err(e) if e == "Searching…" => if let Some((w, v)) = &f.kept {
                (what, list) = (w, Ok(v.clone()));
            },
            Err(_) => f.kept = None,
        }
        let label = |ui: &mut Ui| {
            let (_, r) = ui.allocate_space(vec2(ui.available_width(), 30.));
            trunc(ui.painter(), pos2(r.min.x, r.center().y - 1.), r.width(), what, font_w(13., Weight::Semi), t.tm);
        };
        let closed = if phone {
            let mut open = self.pl_fill.is_some();
            sheet::sheet(ctx, &t, ID, &mut open, |ui| {
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                let top = ui.cursor().min.y;
                sheet::title(ui, &t, "Add songs");
                crate::modal::sheet_field(ui, &t, &mut f.query, "Search", false);
                ui.add_space(10.);
                match &list {
                    Ok(v) => {
                        label(ui);
                        self.found_rows(ui, v, &p);
                    }
                    Err(e) => sheet::message(ui, &t, e, 14.),
                }
                // The sheet keeps its height whatever is found.
                let used = ui.cursor().min.y - top;
                ui.add_space((layout::screen(ctx).height() * 0.6 - used).max(0.));
            });
            !open
        } else {
            // Measured as `menu::show` has them: this is that menu, with a line to type in for its first row.
            const W: f32 = 288.;
            const ROW: f32 = 45.;
            const TOP: f32 = 6. + 35. + 9.;
            let body = match &list {
                Ok(v) => 26. + v.len() as f32 * ROW,
                Err(_) => 35.,
            };
            let size = vec2(W, TOP + body.min(26. + 7.5 * ROW) + 6.);
            crate::menu::popover(ctx, &t, ID, f.from, size, |ui, r, ready| {
                let (hot, line) = crate::menu::tones(&t);
                let (x0, x1) = (r.min.x + 6., r.max.x - 6.);
                let field = Rect::from_min_max(pos2(x0, r.min.y + 6.), pos2(x1, r.min.y + 40.));
                icon(ui, icon!("search"), pos2(x0 + 19., field.center().y), 16., t.tm);
                let inner = field.with_min_x(x0 + 36.);
                let te = ui.put(inner, egui::TextEdit::singleline(&mut f.query).id(Id::unique("pl-find")).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(font(13.)).text_color(t.tx).align(Align2::LEFT_CENTER)
                    .hint_text(egui::RichText::new("Add songs").color(t.tm)).desired_width(inner.width()));
                // Enter adds a song, and then there may be another to look for.
                if std::mem::take(&mut f.grab) || te.lost_focus() && crate::modal::enter(ui.ctx()) {
                    te.request_focus();
                }
                let y = field.max.y + 5.;
                ui.painter().rect_filled(Rect::from_min_max(pos2(x0 + 4., y), pos2(x1 - 4., y + 1.)), 0., line);
                let area = Rect::from_min_max(pos2(x0, r.min.y + TOP), pos2(x1, r.max.y));
                let v = match &list {
                    Ok(v) => v,
                    Err(e) => {
                        trunc(ui.painter(), pos2(x0 + 10., area.min.y + 17.), W - 32., e, font(13.), t.tm);
                        return;
                    }
                };
                let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(area));
                lui.set_clip_rect(area.intersect(ui.clip_rect()));
                let mut hit = None;
                egui::ScrollArea::vertical().id_salt((ID, what, &f.asked)).auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(&mut lui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0., 0.);
                    let (_, h) = ui.allocate_space(vec2(x1 - x0, 26.));
                    ui.painter().text(pos2(x0 + 10., h.min.y + 15.), Align2::LEFT_CENTER, what.to_uppercase(), font_w(10.5, Weight::Semi), t.tf);
                    for (n, tk) in v.iter().enumerate() {
                        let (_, r) = ui.allocate_space(vec2(x1 - x0, ROW));
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let r = r.with_max_y(r.max.y - 1.);
                        // Not under a press still meant for the button it grows out of.
                        let resp = ui.interact(r, ui.scope_id().with(n), if ready { Sense::click() } else { Sense::hover() });
                        if ready && resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let k = ui.ctx().calm_bool_ease(resp.id.with("hot"), ready && resp.hovered(), 0.09, ease_out);
                        if k > 0.005 {
                            ui.painter().rect_filled(r, rad(if crate::glass::liquid_on() { 12. } else { 8. }), hot.gamma_multiply(k));
                        }
                        let there = p.tracks.iter().find(|h| h.id == tk.id);
                        paint_slot(ui, tk.thumbnail.as_deref(), Rect::from_center_size(pos2(r.min.x + 22., r.center().y), vec2(32., 32.)), rad(6.), false);
                        let (x, w) = (r.min.x + 46., r.width() - 52. - 24.);
                        trunc(ui.painter(), pos2(x, r.center().y - 7.5), w, &tk.title, font(13.), t.tx);
                        trunc(ui.painter(), pos2(x, r.center().y + 9.), w, &tk.artists.join(", "), font(11.), t.tm);
                        add_mark(ui, resp.id, pos2(r.max.x - 18., r.center().y), 16., &t, there.is_some());
                        if resp.clicked() {
                            hit = Some((tk.clone(), there.cloned()));
                        }
                    }
                    ui.add_space(5.);
                });
                self.found_hit(ctx, &p, hit);
            })
        };
        if f.query != before {
            f.typed = now;
            ctx.request_repaint();
        }
        // Enter adds the first match that is not on it yet.
        if let (false, Ok(v)) = (!fresh || f.asked.is_empty() || f.query.trim() != f.asked || !crate::modal::enter(ctx), &list) {
            if let Some(tk) = v.iter().find(|t| !p.tracks.iter().any(|h| h.id == t.id)) {
                let src = p.item.source.clone().unwrap_or_else(|| "yt".into());
                self.file(ctx, (&p.item.id, &p.item.title, &src), std::slice::from_ref(tk), true);
            }
        }
        if self.pl_fill.is_some() {
            self.pl_fill = (!closed).then_some(f);
        }
    }

    /// In place of the picture an own playlist does not have yet: the button that gives it one.
    pub(crate) fn no_cover(&mut self, ui: &mut Ui, r: Rect, corner: f32, id: &str) {
        let t = self.t;
        let hit = press(ui, "pl-no-cover", r);
        ui.painter().rect_filled(r, rad(corner), t.tx.gamma_multiply(if hit.hovered() { 0.13 } else { 0.08 }));
        icon(ui, icon!("plus"), r.center() - vec2(0., 13.), 28., t.tm);
        ui.painter().text(r.center() + vec2(0., 19.), Align2::CENTER_CENTER, "Picture", font_w(14., Weight::Semi), t.tm);
        if hit.clicked() {
            self.pick_cover(ui.ctx(), "playlist", id);
        }
    }

    /// A song's cover, title and artist from the left of `row`, `keep` points free on its right.
    fn pl_song(&self, ui: &Ui, row: Rect, tk: &Track, keep: f32) {
        let t = self.t;
        let side = row.height() - if crate::phone::is_phone() { 12. } else { 14. };
        let art = Rect::from_min_size(pos2(row.min.x, row.center().y - side / 2.), vec2(side, side));
        self.thumb(ui, tk.thumbnail.as_deref(), art, if crate::phone::is_phone() { 10. } else { 7. });
        let (x, w) = (art.max.x + 12., (row.max.x - keep - art.max.x - 12.).max(0.));
        let cy = row.center().y;
        let (up, title) = if crate::phone::is_phone() { (10., font_w(15., Weight::Semi)) } else { (9., font_w(14.5, Weight::Medium)) };
        title_trunc(ui, ui.painter(), pos2(x, cy - up), w, &tk.title, title, if self.pl.is_current(tk) { t.ax } else { t.tx }, tk.explicit.then_some((14., t.tm)));
        trunc(ui.painter(), pos2(x, cy + up + 1.), w, &tk.artists.join(", "), font(13.), t.tm);
    }

    /// How far playlist `id`'s page is into its edit mode, 0..1: it moves there and back instead of switching.
    pub(crate) fn edit_k(&self, ctx: &Context, id: &str) -> f32 {
        edit_k(ctx, id, self.editing(id))
    }

    /// Whether the open page is playlist `id`'s, being edited.
    pub(crate) fn editing(&self, id: &str) -> bool {
        self.route == Route::Album && self.pl_edit.as_ref().is_some_and(|e| e.id == id)
    }

    /// The draft of the open page's title or description, for laying the page out around it.
    pub(crate) fn draft(&self, about: bool) -> &str {
        self.pl_edit.as_ref().map_or("", |e| if about { &e.about } else { &e.title })
    }

    /// The title or the description typed into where it stands on the page, a thin line under it.
    pub(crate) fn edit_text(&mut self, ui: &mut Ui, about: bool, r: Rect, f: egui::FontId, ink: Color32) {
        let t = self.t;
        let Some(e) = &mut self.pl_edit else { return };
        let id = Id::unique(("pl-edit", about, &e.id));
        let text = if about { &mut e.about } else { &mut e.title };
        let ek = edit_k(ui.ctx(), &e.id, true);
        let bed = ui.painter().add(egui::Shape::Noop);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        let te = c.put(r, egui::TextEdit::multiline(text).id(id).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(f.clone()).text_color(ink).desired_width(r.width()).desired_rows(1).return_key(None)
            .hint_text(egui::RichText::new(if about { "Add a description" } else { "Name" }).font(f).color(t.tf.gamma_multiply((2. * ek - 1.).max(0.)))));
        crate::phone::ime::bind(ui.ctx(), &te, text);
        text.retain(|c| c != '\n');
        // A field around the words, which stay where the page has them.
        let field = field_of(r, about);
        let k = if te.has_focus() { 0.12 } else if te.hovered() { 0.09 } else { 0.06 };
        ui.painter().set(bed, egui::Shape::rect_filled(field, rad(10.), t.tx.gamma_multiply(k * ek)));
    }

    /// Over the cover `r` of the page being edited: the button that changes it, where the service allows that.
    pub(crate) fn edit_cover(&mut self, ui: &mut Ui, r: Rect, corner: f32) {
        let Some((id, old)) = self.pl_edit.as_ref().map(|e| (e.id.clone(), e.old.clone())) else { return };
        if !self.can_image(&old.item) || !r.is_positive() {
            return;
        }
        let hit = press(ui, "pl-cover", r);
        crate::tip::tip(&hit, &self.t, "Change picture", false);
        pencil(ui, r, corner, hit.hovered());
        if hit.clicked() {
            self.pick_cover(ui.ctx(), "playlist", &id);
        }
    }

    /// In place of the desktop page's Play row, from `x`.
    pub(crate) fn edit_actions(&mut self, ui: &mut Ui, mut x: f32, y: f32, h: f32) {
        let t = self.t;
        let ek = self.pl_edit.as_ref().map_or(1., |e| self.edit_k(ui.ctx(), &e.id));
        ui.set_opacity(ek);
        for (label, a) in [("Done", Answer::Save), ("Cancel", Answer::Drop)] {
            let r = Rect::from_min_size(pos2(x, y), vec2(text_w(ui.painter(), label, font_w(14., Weight::Semi)) + 44., h));
            if bar_button(ui, &t, label, r, label, a == Answer::Save) {
                self.edit_answer(a);
            }
            x = r.max.x + 8.;
        }
    }

    /// On a phone: the button on the picture that changes it, at `at`. A press anywhere on the picture `r` does too.
    pub(crate) fn edit_picture(&mut self, ui: &mut Ui, r: Rect, at: egui::Pos2, k: f32) {
        let Some((id, old)) = self.pl_edit.as_ref().map(|e| (e.id.clone(), e.old.clone())) else { return };
        if !self.can_image(&old.item) || !r.is_positive() {
            return;
        }
        let pick = press(ui, "pl-picture", r).clicked();
        if picture_button(ui, &self.t, at, k) || pick {
            self.pick_cover(ui.ctx(), "playlist", &id);
        }
    }

    /// Cancel and Done, at the two ends of a phone's top bar or of the desktop's pinned one.
    pub(crate) fn edit_bar(&mut self, ui: &mut Ui, l: f32, r: f32, cy: f32) {
        let t = self.t;
        if bar_button(ui, &t, "pl-cancel", Rect::from_min_size(pos2(l, cy - 20.), vec2(84., 40.)), "Cancel", false) {
            self.edit_answer(Answer::Drop);
        }
        if bar_button(ui, &t, "pl-save", Rect::from_min_size(pos2(r - 76., cy - 20.), vec2(76., 40.)), "Done", true) {
            self.edit_answer(Answer::Save);
        }
    }

    /// Undo and redo among the changes to the songs being edited.
    pub(crate) fn edit_step(&mut self, again: bool) {
        let Some(e) = self.pl_edit.as_mut().filter(|e| e.drag.is_none()) else { return };
        let (from, to) = if again { (&mut e.next, &mut e.past) } else { (&mut e.past, &mut e.next) };
        if let Some(rows) = from.pop() {
            to.push(std::mem::replace(&mut e.rows, rows));
            e.picked.clear();
        }
    }

    pub(crate) fn edit_answer(&mut self, a: Answer) {
        if let Some(e) = &mut self.pl_edit {
            e.answer = Some(a);
        }
    }

    /// Where the list of songs should be scrolled to while a row held near the top or bottom of `list` moves it.
    pub(crate) fn edit_scroll(&mut self, ctx: &Context, list: Rect) -> Option<f32> {
        const EDGE: f32 = 70.;
        let e = self.pl_edit.as_mut()?;
        let d = e.drag.as_mut()?;
        if let Some(p) = ctx.input(|i| i.pointer.latest_pos()) {
            d.2 = p.y;
        }
        let (a, b) = (list.min.y + EDGE, list.max.y - EDGE);
        let by = (((d.2 - b) / EDGE).clamp(0., 1.5) - ((a - d.2) / EDGE).clamp(0., 1.5)) * 600. * ctx.input(|i| i.stable_dt).min(0.05);
        if by == 0. {
            return None;
        }
        ctx.request_repaint();
        Some((e.off + by).max(0.))
    }

    pub(crate) fn edit_scrolled(&mut self, off: f32) {
        if let Some(e) = &mut self.pl_edit {
            e.off = off;
        }
    }

    pub(crate) fn edit_dragging(&self) -> bool {
        self.pl_edit.as_ref().is_some_and(|e| e.drag.is_some())
    }

    /// The songs of the page being edited, where its rows are: a tick and a grip stand in for the star and the menu.
    pub(crate) fn edit_rows(&mut self, ui: &mut Ui, (x0, x1): (f32, f32), rh: f32) {
        let Some(mut e) = self.pl_edit.take() else { return };
        let (t, phone, ctx) = (self.t, crate::phone::is_phone(), ui.ctx().clone());
        let (pointer, down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_down()));
        let n = e.rows.len();
        let (_, body) = ui.allocate_space(vec2(x1 - x0, n as f32 * rh));
        let from = e.drag.and_then(|d| e.rows.iter().position(|r| r.0 == d.0));
        let held = e.drag.map(|(_, grab, y)| ((y - grab - body.min.y) / rh).clamp(0., n.saturating_sub(1) as f32));
        let to = held.map(|h| h.round() as usize);
        let clip = ui.clip_rect();
        let first = (((clip.min.y - body.min.y) / rh).floor().max(0.) as usize).saturating_sub(1).min(n);
        let last = (((clip.max.y - body.min.y) / rh).ceil().max(0.) as usize + 1).min(n);
        let ek = edit_k(&ctx, &e.id, true);
        let ids = ui.scope_id();
        let rise = |ctx: &Context, key: usize, up: bool| ctx.calm_bool_ease(ids.with(("pl-rise", key)), up, 0.14, ease_out);
        // The held row last, over the others, and before it one still settling.
        let mut order: Vec<usize> = (first..last).filter(|i| Some(*i) != from).collect();
        order.sort_by_key(|i| rise(&ctx, e.rows[*i].0, false) > 0.);
        let order = order.into_iter().chain(from);
        let touch = phone || ui.input(|i| i.any_touches());
        let (mut tap, mut take, mut off) = (None, None, None);
        for i in order {
            let (key, tk) = &e.rows[i];
            let lifted = Some(i) == from;
            let slot = match (from, to, held) {
                (_, _, Some(h)) if lifted => h,
                (Some(f), Some(to), _) => shifted(i, f, to) as f32,
                _ => i as f32,
            };
            let slot = slide(ui.ctx(), ui.scope_id().with(("pl-slot", key)), slot, lifted);
            let row = Rect::from_min_size(pos2(x0, body.min.y + slot * rh), vec2(x1 - x0, rh));
            let wide = if phone { row.expand2(vec2(10., 0.)) } else { row.with_max_x(row.max.x + crate::page::BAND_OUT) };
            let on = e.picked.contains(key);
            // While one is held the others only make way.
            let hot = !touch && e.drag.is_none() && take.is_none() && ui.rect_contains_pointer(row);
            let lk = rise(&ctx, *key, lifted);
            if lk > 0.005 {
                ui.painter().add(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha((80. * lk) as u8) }.as_shape(wide, rad(12.)));
                ui.painter().rect_filled(wide, rad(12.), t.s2.lerp_to_gamma(t.tx, 0.05).gamma_multiply(lk));
            }
            if lifted {
            } else if on {
                ui.painter().rect_filled(wide.shrink2(vec2(0., 1.5)), rad(10.), t.ax.gamma_multiply(0.18));
            } else if hot {
                hover_fill(ui, wide, 10., &t, t.tx.gamma_multiply(0.07));
            }
            // With a mouse the whole row drags; under a thumb only its grip, so the list still scrolls.
            let hit = ui.interact(row, ui.scope_id().with(("pl-row", key)), if touch { Sense::click() } else { Sense::click_and_drag() });
            let drag = if touch {
                let grip = Rect::from_min_max(pos2(row.max.x - 34., row.min.y), row.max);
                scroll::keep_vertical(ui.ctx(), grip.intersect(clip));
                ui.interact(grip, ui.scope_id().with(("pl-grip", key)), Sense::drag())
            } else {
                hit.clone()
            };
            if drag.drag_started() {
                take = Some((*key, row.min.y));
            } else if hit.clicked() {
                tap = Some(*key);
            }
            if drag.dragged() {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            if !phone {
                // The grip leads, the songs make room for it, and what takes one off stands where its menu was.
                let look = crate::page::Look { cover_w: self.cover_px(), open: false, album: true };
                let c = crate::page::cells(row, look);
                grip_under(ui, row, ek, if lifted || hot { t.tx } else { t.tf });
                let art = row.with_min_x(row.min.x + 10. + crate::page::GRIP_W * ek);
                self.pl_song(ui, art, tk, row.max.x - c.title.0 - c.title.1);
                let side = row.height() - 14.;
                pick_mark(ui, ids.with(("pl-pick", key)), Rect::from_min_size(pos2(art.min.x, row.center().y - side / 2.), vec2(side, side)), 7., &t, on);
                if let Some((x, w)) = c.album {
                    trunc(ui.painter(), pos2(x, row.center().y), w - 24., tk.album.as_deref().unwrap_or(""), font(13.5), t.tm);
                }
                ui.painter().text(pos2(c.dur, row.center().y), Align2::RIGHT_CENTER, tk.dur(), font(13.5), t.tm);
                let (at, ink) = (pos2(c.more, row.center().y), if hot { t.tx } else { t.tf }.gamma_multiply(ek));
                if e.drag.is_some() {
                    icon(ui, icon!("x"), at, 16., ink);
                } else {
                    let x = glyph_button(ui, ("pl-off", key), at, 34., icon!("x"), 16., ink);
                    crate::tip::tip(&x, &t, "Remove", false);
                    if x.clicked() {
                        off = Some(tk.id.clone());
                    }
                }
                continue;
            }
            self.pl_song(ui, row, tk, 40.);
            let side = row.height() - 12.;
            pick_mark(ui, ids.with(("pl-pick", key)), Rect::from_min_size(pos2(row.min.x, row.center().y - side / 2.), vec2(side, side)), 10., &t, on);
            // What the row has when it is not being edited, on its way out.
            if ek < 1. {
                let gone = 1. - ek;
                ui.painter().text(pos2(row.max.x - 28., row.center().y), Align2::RIGHT_CENTER, tk.dur(), font(13.), t.tm.gamma_multiply(gone));
                for dy in [-6.5, 0., 6.5] {
                    ui.painter().circle_filled(pos2(row.max.x - 12., row.center().y + dy), 1.9, t.tm.gamma_multiply(gone));
                }
            }
            icon(ui, icon!("grip"), pos2(row.max.x - 12., row.center().y), 17., if lifted { t.tx } else { t.tm }.gamma_multiply(ek));
        }
        if let Some(id) = off {
            // The services take every copy of a song off.
            e.note();
            e.rows.retain(|r| r.1.id != id);
            let left: HashSet<usize> = e.rows.iter().map(|r| r.0).collect();
            e.picked.retain(|k| left.contains(k));
        }
        if let Some(k) = tap {
            if !e.picked.remove(&k) {
                e.picked.insert(k);
            }
        }
        if let Some((k, y)) = take {
            let start = ui.input(|i| i.pointer.press_origin()).map_or(y + rh / 2., |p| p.y);
            e.drag = Some((k, start - y, pointer.map_or(start, |p| p.y)));
            crate::phone::gesture::haptic(crate::phone::gesture::Haptic::Tick);
        } else if !down {
            if let (Some(f), Some(to), Some(_)) = (from, to, e.drag.take()) {
                if f != to {
                    e.note();
                }
                let r = e.rows.remove(f);
                e.rows.insert(to, r);
            }
        }
        if n == 0 {
            let (_, r) = ui.allocate_space(vec2(x1 - x0, 56.));
            trunc(ui.painter(), pos2(x0 + if phone { 0. } else { 10. }, r.center().y), x1 - x0, "No songs", font(14.), t.tm);
        }
        ui.add_space(80. * ek);
        self.pl_edit = Some(e);
    }

    /// After the page being edited is drawn: the bar for the ticked songs, and leaving.
    pub(crate) fn edit_end(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(mut e) = self.pl_edit.take() else { return };
        let (t, phone, ctx) = (self.t, crate::phone::is_phone(), ui.ctx().clone());
        if !e.picked.is_empty() {
            let count = format!("{} selected", e.picked.len());
            let f = font_w(14., Weight::Semi);
            let (wc, wa, wr) = (text_w(ui.painter(), &count, font(14.)), text_w(ui.painter(), "Copy to…", f.clone()) + 28., text_w(ui.painter(), "Remove", f.clone()) + 28.);
            let w = wc + wa + wr + 32.;
            let y = if phone { layout::screen(&ctx).max.y - crate::phone::home::bottom(&ctx) - 20. } else { rect.max.y - MINI_GUTTER.min(100.) - 14. };
            let bar = Rect::from_center_size(pos2(rect.center().x, y), vec2(w, 48.));
            crate::glass::new_layer(&ctx);
            if crate::glass::liquid_on() {
                liquid::surface(ui.painter(), &t, bar, crate::glass::capsule((bar.width(), bar.height())), 24., MaterialKind::Thick, 1., None, None);
            } else {
                shadow(ui.painter(), bar, 24., 8, 24, 80);
                ui.painter().rect_filled(bar, rad(24.), t.s3);
            }
            ui.interact(bar, ui.scope_id().with("pl-bar"), Sense::click_and_drag());
            ui.painter().text(pos2(bar.min.x + 22., y), Align2::LEFT_CENTER, &count, font(14.), t.tm);
            let act = |label: &str, x: f32, w: f32| {
                let b = Rect::from_min_max(pos2(x, bar.min.y + 5.), pos2(x + w, bar.max.y - 5.));
                let (hit, gel) = liquid::plain_press_button(ui, &t, ("pl-bar", label), b, 19., Color32::TRANSPARENT, crate::glass::liquid_on());
                ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, label, f.clone(), t.tx);
                hit.clicked()
            };
            let copy = act("Copy to…", bar.max.x - wr - wa - 5., wa);
            let remove = act("Remove", bar.max.x - wr - 5., wr);
            if copy {
                let chosen = e.rows.iter().filter(|r| e.picked.contains(&r.0)).map(|r| r.1.clone()).collect();
                self.pl_from = None;
                self.pl_pick = Some((pos2(bar.max.x - wr - wa, bar.min.y - 8.), chosen));
            }
            if remove {
                // The services take every copy of a song off.
                let gone: HashSet<String> = e.rows.iter().filter(|r| e.picked.contains(&r.0)).map(|r| r.1.id.clone()).collect();
                e.note();
                e.rows.retain(|r| !gone.contains(&r.1.id));
                e.picked.clear();
            }
        }
        if e.answer.is_none() && self.pl_pick.is_none() && self.name_ask.is_none() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            e.answer = Some(Answer::Drop);
        }
        let Some(a) = e.answer else {
            self.pl_edit = Some(e);
            return;
        };
        ctx.request_repaint();
        if a == Answer::Drop {
            return;
        }
        let about_ok = self.sources.can(e.source(), "playlist_describe");
        let tracks = e.rows.into_iter().map(|r| r.1).collect();
        self.data.save_edit(&ctx, &e.id, e.old, e.title.trim().to_string(), about_ok.then(|| e.about.trim().to_string()), tracks);
    }

    /// Above the songs of a playlist: which services some of them need that are off here, each with the way to have it.
    pub(crate) fn needs(&mut self, ui: &mut Ui, (x0, x1): (f32, f32), list: &[(String, usize)]) {
        let t = self.t;
        for (src, n) in list {
            let (_, r) = ui.allocate_space(vec2(x1 - x0, NEEDS_H));
            let known = self.sources.names().iter().any(|s| s.0 == *src);
            let what = if known { self.sources.name(src) } else { "a server that was removed".into() };
            let need = if *n == 1 { "needs" } else { "need" };
            let act = match (known, src.as_str()) { (false, _) => "", (_, "spotify") => "Sign in", _ => "Turn on" };
            let f = font_w(14., Weight::Semi);
            let w = text_w(ui.painter(), act, f.clone());
            let line = trunc(ui.painter(), pos2(x0, r.center().y), x1 - x0 - w - 16., &format!("{} {need} {what}", songs(*n)), font(14.), t.tm);
            if act.is_empty() {
                continue;
            }
            let b = Rect::from_min_size(pos2(line.max.x + 4., r.min.y), vec2(w + 24., NEEDS_H));
            let hit = press(ui, ("pl-need", src), b);
            ui.painter().text(b.center(), Align2::CENTER_CENTER, act, f, if hit.hovered() { t.ax } else { t.tx });
            if hit.clicked() && act == "Sign in" {
                self.open_settings(ui.ctx(), crate::settings::Tab::Accounts);
            } else if hit.clicked() {
                self.sources.patch(ui.ctx(), src, serde_json::json!({ "enabled": true }), true, |s| s.enabled = true);
            }
        }
    }
}
