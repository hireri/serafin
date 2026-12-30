//! The search overlay (Ctrl K, "/" or the titlebar pill) and the command palette (Ctrl Shift P or the button beside the pill): one overlay in two modes.
//! `App::palette` draws it and runs the pick.

use crate::app::{App, PlayerView, Route};
use crate::data::{Item, Log, Range, State as Load, Suggest};
use crate::gfx::*;
use crate::tip::Tip;
use eframe::egui::{
    self, emath::TSTransform, pos2, scroll_area::ScrollBarVisibility, text::LayoutJob, vec2, Align2, Area, Color32, Context, FontId, Id, Key, LayerId, Modifiers, Order, Painter, Rect,
    ScrollArea, Sense, Stroke, StrokeKind, TextFormat,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Act {
    Go(Route),
    Settings,
    Player,
    Library,
    PlayPause,
    Next,
    Prev,
    Shuffle,
    ShuffleLibrary,
    Repeat,
    Like,
    View(PlayerView),
    /// The current song's artist page; only listed while the song has one.
    Artist,
    SleepIn(u64),
    SleepEnd,
    SleepOff,
    /// Light/dark setting: 0 system, 1 light, 2 dark (`Opts::mode`).
    Theme(u8),
    LyricsFull,
    Float,
}

struct Entry {
    section: &'static str,
    label: &'static str,
    hint: &'static str,
    icon: &'static str,
    act: Act,
}

const fn e(section: &'static str, label: &'static str, hint: &'static str, icon: &'static str, act: Act) -> Entry {
    Entry { section, label, hint, icon, act }
}

const GO: &str = "Go to";
const CMD: &str = "Commands";
const ENTRIES: &[Entry] = &[
    e(GO, "Home", "", icon!("homef"), Act::Go(Route::Home)),
    e(GO, "Offline listening", "", icon!("impf"), Act::Go(Route::Downloads)),
    e(GO, "Local Music", "", icon!("dirf"), Act::Go(Route::Local)),
    e(GO, "History & stats", "", icon!("histf"), Act::Go(Route::History)),
    e(GO, "Settings", "", icon!("gear"), Act::Settings),
    e(CMD, "Show or hide the player", "Ctrl P", icon!("colr"), Act::Player),
    e(CMD, "Collapse or expand the library", "Ctrl B", icon!("col"), Act::Library),
    e(CMD, "Play or pause", "Space", icon!("play"), Act::PlayPause),
    e(CMD, "Next song", "Ctrl →", icon!("ff"), Act::Next),
    e(CMD, "Previous song", "Ctrl ←", icon!("rw"), Act::Prev),
    e(CMD, "Shuffle", "Ctrl S", icon!("shuf"), Act::Shuffle),
    e(CMD, "Shuffle your library", "", icon!("shuf"), Act::ShuffleLibrary),
    e(CMD, "Repeat", "Ctrl R", icon!("rep"), Act::Repeat),
    e(CMD, "Like current song", "Ctrl L", icon!("star"), Act::Like),
    e(CMD, "Show lyrics", "Ctrl 2", icon!("lyrf"), Act::View(PlayerView::Lyrics)),
    e(CMD, "Show queue", "Ctrl 3", icon!("quef"), Act::View(PlayerView::Queue)),
    e(CMD, "Show visualizer", "Ctrl 4", icon!("viz"), Act::View(PlayerView::Viz)),
    e(CMD, "Open lyrics fullscreen", "", icon!("lyrf"), Act::LyricsFull),
    e(CMD, "Go to artist of current song", "", icon!("star"), Act::Artist),
    e(CMD, "Open mini player", "", icon!("colr"), Act::Float),
    e(CMD, "Sleep in 15 min", "", icon!("play"), Act::SleepIn(15)),
    e(CMD, "Sleep in 30 min", "", icon!("play"), Act::SleepIn(30)),
    e(CMD, "Sleep in 60 min", "", icon!("play"), Act::SleepIn(60)),
    e(CMD, "Sleep at end of song", "", icon!("play"), Act::SleepEnd),
    e(CMD, "Cancel sleep timer", "", icon!("play"), Act::SleepOff),
    e(CMD, "Switch theme: system", "", icon!("gear"), Act::Theme(0)),
    e(CMD, "Switch theme: light", "", icon!("gear"), Act::Theme(1)),
    e(CMD, "Switch theme: dark", "", icon!("gear"), Act::Theme(2)),
];

/// Open palette: the text typed, the highlighted row and what is animating.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Search,
    Command,
}

pub struct State {
    mode: Mode,
    /// Most played songs shown while the search box is empty; filled once the play log has loaded.
    grid: Option<Vec<Item>>,
    /// What the input shows; differs from `base` while an arrow-key highlight previews a recent search or completion.
    query: String,
    /// What the user typed: the list is built and fetched from this.
    base: String,
    sel: usize,
    /// Arrow keys were used since the last edit; until then the highlight follows the "Search for" row.
    moved: bool,
    /// Set when it was dismissed: it fades out over `CLOSE` seconds and is then dropped.
    closing: Option<f64>,
    /// Last edit: suggestions are fetched once typing pauses.
    typed: f64,
    /// Newest suggestions that arrived, shown while those for the current text load.
    last: Option<Arc<Suggest>>,
}

impl State {
    fn new(now: f64, query: String, mode: Mode) -> Self {
        State { mode, grid: None, base: query.clone(), query, sel: 0, moved: false, closing: None, typed: now, last: None }
    }
}

/// What a row does when picked.
#[derive(Clone)]
enum Kind {
    /// A past search, shown while the box is empty.
    Recent(String),
    /// Search the enabled sources for exactly this text.
    Search(String),
    /// A completion YouTube Music suggested for the typed text.
    Complete(String),
    Entity(Item),
    /// The best match for the typed text, as a larger card.
    Top(Item),
    /// One of the most played songs; four to a row.
    Tile(Item, usize),
    Entry(&'static Entry),
}

enum Line {
    Head(&'static str),
    Row(Kind),
}

/// Entries whose label contains every query word (any order), those starting with the first word ahead of the rest.
fn filter(q: &str, artist: bool) -> Vec<&'static Entry> {
    let q = q.to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut v: Vec<_> = ENTRIES.iter().filter(|e| (artist || !matches!(e.act, Act::Artist)) && { let l = e.label.to_lowercase(); words.iter().all(|w| l.contains(w)) }).collect();
    if let Some(w) = words.first() {
        v.sort_by_key(|e| !e.label.to_lowercase().starts_with(w)); // stable: keeps the original order within each group
    }
    v
}

fn push_entries(lines: &mut Vec<Line>, entries: Vec<&'static Entry>) {
    for (k, it) in entries.iter().enumerate() {
        if k.checked_sub(1).is_none_or(|j| entries[j].section != it.section) {
            lines.push(Line::Head(it.section));
        }
        lines.push(Line::Row(Kind::Entry(it)));
    }
}

/// `artist`: the current song has an artist page to go to.
fn build(mode: Mode, query: &str, recents: &[String], sugg: Option<&Suggest>, artist: bool, grid: &[Item]) -> Vec<Line> {
    let q = query.trim();
    let mut lines = vec![];
    if mode == Mode::Command {
        push_entries(&mut lines, filter(q, artist));
        return lines;
    }
    if q.is_empty() {
        if !recents.is_empty() {
            lines.push(Line::Head("Recent searches"));
            lines.extend(recents.iter().take(RECENTS).map(|s| Line::Row(Kind::Recent(s.clone()))));
        }
        if !grid.is_empty() {
            lines.push(Line::Head("Most played"));
            lines.extend(grid.iter().enumerate().map(|(i, it)| Line::Row(Kind::Tile(it.clone(), i))));
        }
        return lines;
    }
    let items = sugg.map(|s| s.items.iter().take(5).collect::<Vec<_>>()).unwrap_or_default();
    if let Some(top) = items.first() {
        lines.push(Line::Row(Kind::Top((*top).clone())));
    }
    lines.push(Line::Head("Search"));
    lines.push(Line::Row(Kind::Search(q.to_string())));
    if let Some(s) = sugg {
        let ql = q.to_lowercase();
        lines.extend(s.queries.iter().filter(|c| c.to_lowercase() != ql).take(3).map(|c| Line::Row(Kind::Complete(c.clone()))));
    }
    if items.len() > 1 {
        lines.push(Line::Head("Songs, albums and artists"));
        lines.extend(items.into_iter().skip(1).map(|i| Line::Row(Kind::Entity(i.clone()))));
    }
    lines
}

/// This month's most played songs, topped up from all time to eight.
pub(crate) fn top_played(log: &Log) -> Vec<Item> {
    let mut v: Vec<Item> = log.stats(Range::Month, None).top_songs.into_iter().map(|(i, _)| i).collect();
    for (i, _) in log.stats(Range::All, None).top_songs {
        if v.len() < 8 && !v.iter().any(|x| x.id == i.id) {
            v.push(i);
        }
    }
    v.truncate(8);
    v
}

const W: f32 = 560.;
const TOP: f32 = 72.;
const INPUT_H: f32 = 48.;
const FOOT_H: f32 = 36.;
const MAX_H: f32 = 620.;
const ROW: f32 = 36.;
const ENT: f32 = 44.;
const TOPC: f32 = 92.;
/// Most played covers: square, four to a row.
const TILE: f32 = 112.;
const TILE_ROW: f32 = TILE + GAP;
const GAP: f32 = 8.;
/// Search is exactly as wide as the cover grid plus the list's 8px padding on each side.
const SEARCH_W: f32 = 4. * TILE + 3. * GAP + 16.;
const HEAD: f32 = 28.;
const CLOSE: f64 = 0.12;
/// Open timings in seconds: scrim fade, box scale and rise.
const OPEN_VEIL: f32 = 0.1;
const OPEN_BOX: f32 = 0.2;
/// How many past searches are kept and shown, on every layout.
pub(crate) const RECENTS: usize = 6;

fn height(l: &Line) -> f32 {
    match l {
        Line::Head(_) => HEAD,
        Line::Row(Kind::Entity(_)) => ENT,
        Line::Row(Kind::Top(_)) => TOPC,
        Line::Row(Kind::Tile(_, i)) => if i % 4 == 0 { TILE_ROW } else { 0. },
        Line::Row(_) => ROW,
    }
}

/// Single-line text made of differently styled runs, ellipsised at `max_w`. Returns the text's rect.
fn rich(p: &Painter, pos: egui::Pos2, max_w: f32, parts: &[(&str, FontId, Color32)]) -> Rect {
    if max_w < 8. {
        return Rect::from_min_size(pos, vec2(0., 0.));
    }
    let mut job = LayoutJob::default();
    for (s, f, c) in parts.iter().filter(|p| !p.0.is_empty()) {
        job.append(s, 0., TextFormat { font_id: f.clone(), color: *c, ..Default::default() });
    }
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = p.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(pos, g.size());
    p.galley(rect.min, g, Color32::WHITE);
    rect
}

/// `s` split around the first case-insensitive occurrence of `q`: (before, match, after). All of it is "before" when absent.
fn split<'a>(s: &'a str, q: &str) -> (&'a str, &'a str, &'a str) {
    let (ls, lq) = (s.to_lowercase(), q.to_lowercase());
    match ls.find(&lq).filter(|_| ls.len() == s.len() && !lq.is_empty()) {
        Some(i) => (&s[..i], &s[i..i + lq.len()], &s[i + lq.len()..]),
        None => (s, "", ""),
    }
}

fn type_label(t: &str) -> &'static str {
    match t {
        "song" => "Song",
        "album" => "Album",
        "artist" => "Artist",
        "playlist" => "Playlist",
        _ => "",
    }
}

impl App {
    /// Opens the overlay over everything else; any open menu or popover closes first.
    pub fn open_palette(&mut self, ctx: &Context, mode: Mode) {
        if self.palette.as_ref().is_some_and(|s| s.closing.is_none()) {
            return;
        }
        // Search lives on the Search page: from elsewhere this only goes there, where the bar reads as a focused field;
        // the overlay waits for a click or typing.
        let elsewhere = mode == Mode::Search && !crate::phone::is_phone() && self.route != Route::Search;
        if elsewhere {
            self.go(Route::Search);
        }
        self.me_menu = None;
        self.ctx_menu = None;
        self.lib_menu = false;
        self.vol_open = false;
        if elsewhere {
            return;
        }
        // The field reopens on what the bar was showing, selected so typing replaces it; the page under it starts empty.
        let query = if mode == Mode::Search && self.route == Route::Search { self.search_draft.clone() } else { String::new() };
        let id = Id::unique("palette-input");
        let mut edit = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        edit.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&query)));
        edit.store(ctx, id);
        // Reopened while still closing, it turns round from where it is instead.
        if self.palette.is_none() {
            tween_set(ctx, Id::unique("palette-veil"), 0.);
            tween_set(ctx, Id::unique("palette-rise"), 0.);
        }
        self.palette = Some(State::new(ctx.input(|i| i.time), query, mode));
    }

    /// Ctrl/Cmd+K opens or closes search, Ctrl/Cmd+Shift+P the commands. Runs before `keys`, so it also works while a text field has focus.
    pub fn palette_toggle(&mut self, ctx: &Context) {
        for (m, k, mode) in [(Modifiers::COMMAND | Modifiers::SHIFT, Key::P, Mode::Command), (Modifiers::COMMAND, Key::K, Mode::Search)] {
            if ctx.input_mut(|i| i.consume_key(m, k)) {
                match &mut self.palette {
                    Some(st) if st.closing.is_none() && st.mode == mode => st.closing = Some(ctx.input(|i| i.time)),
                    _ => {
                        self.palette.take_if(|st| st.closing.is_none());
                        self.open_palette(ctx, mode);
                    }
                }
            }
        }
    }

    fn remember_search(&mut self, q: &str) {
        if !self.opts.keep_search || self.private.is_some() {
            return;
        }
        self.recents.retain(|s| s != q);
        self.recents.insert(0, q.to_string());
        self.recents.truncate(RECENTS);
    }

    /// Open and not on its way out: the only time it takes the input from what is under it.
    pub(crate) fn palette_live(&self) -> bool {
        self.palette.as_ref().is_some_and(|s| s.closing.is_none())
    }

    pub(crate) fn run_search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        if crate::openlink::is_music_link(q) {
            // The bar holds the address until it has been turned into a search.
            self.search_draft = q.to_string();
            return crate::openlink::set_pending(q, false);
        }
        self.remember_search(q);
        self.set_query(q);
    }

    /// On the Search page the field is not forced: it takes focus only when the user clicks it or starts typing.
    pub(crate) fn search_page_typing(&mut self, ctx: &Context) {
        if crate::phone::is_phone() || self.route != Route::Search || self.palette.is_some() {
            return;
        }
        let busy = self.me_menu.is_some()
            || self.ctx_menu.is_some()
            || self.lib_menu
            || self.vol_open
            || self.eq_open.is_some()
            || self.party_open.is_some()
            || self.name_ask.is_some()
            || self.delete_ask.is_some()
            || self.pl_pick.is_some()
            || self.link.is_some();
        if busy {
            return;
        }
        // Typing, pasting and Backspace continue what the bar already showed.
        let mut q = self.search_draft.clone();
        let edited = ctx.input_mut(|i| {
            let command = i.modifiers.command;
            let mut edited = false;
            i.events.retain(|e| match e {
                egui::Event::Text(s) if !command => {
                    q.push_str(s);
                    edited = true;
                    false
                }
                // Arrives with Ctrl held, unlike the others.
                egui::Event::Paste(s) => {
                    q.extend(s.chars().map(|c| if c.is_control() { ' ' } else { c }));
                    edited = true;
                    false
                }
                egui::Event::Key { key: Key::Backspace, pressed: true, .. } if !command => {
                    edited |= q.pop().is_some();
                    false
                }
                _ => true,
            });
            edited
        });
        if !edited {
            return;
        }
        self.open_palette(ctx, Mode::Search);
        let now = ctx.input(|i| i.time);
        let id = Id::unique("palette-input");
        if let Some(st) = self.palette.as_mut() {
            st.base = q.clone();
            st.query = q.clone();
            st.typed = now;
        }
        let len = q.chars().count();
        self.search_draft = q;
        let mut edit = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        edit.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(len))));
        edit.store(ctx, id);
    }

    pub fn palette(&mut self, ctx: &Context) {
        let Some(mut st) = self.palette.take() else { return };
        let (t, now, calm) = (self.t, ctx.input(|i| i.time), reduced_motion());
        if st.closing.is_some_and(|c| now - c >= CLOSE) {
            return;
        }
        let live = st.closing.is_none();
        let [esc, enter, down, up] = if live { ctx.input_mut(|i| [Key::Escape, Key::Enter, Key::ArrowDown, Key::ArrowUp].map(|k| i.consume_key(Modifiers::NONE, k))) } else { [false; 4] };

        // Suggestions are asked for once typing pauses; until they arrive the previous ones stay up.
        let q = st.base.trim().to_string();
        if q.is_empty() || st.mode == Mode::Command {
            st.last = None;
        } else if now - st.typed >= 0.15 {
            if let Some(s) = self.data.suggest(ctx, &q).ready() {
                st.last = Some(s);
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(160));
        }

        let artist = self.pl.song().is_some_and(|s| s.artist_id.is_some());
        if st.mode == Mode::Search && st.grid.is_none() {
            self.data.ensure_history(ctx);
            if let Load::Ready(l) = &*self.data.history.lock() {
                st.grid = Some(top_played(l));
            }
        }
        let lines = build(st.mode, &st.base, &self.recents, st.last.as_deref(), artist, st.grid.as_deref().unwrap_or_default());
        let n = lines.iter().filter(|l| matches!(l, Line::Row(_))).count();
        // The covers are a grid at the end of the list: up and down move by row, left and right by cell.
        let first = lines.iter().filter_map(|l| if let Line::Row(k) = l { Some(k) } else { None }).position(|k| matches!(k, Kind::Tile(..)));
        let tiles = first.map_or(0, |f| n - f);
        let tj = first.filter(|f| st.sel >= *f).map(|f| st.sel - f);
        let [left, right] = if live && tj.is_some() { ctx.input_mut(|i| [Key::ArrowLeft, Key::ArrowRight].map(|k| i.consume_key(Modifiers::NONE, k))) } else { [false; 2] };
        if live && n > 0 && (down || up || left || right) {
            st.sel = match (tj, first) {
                (Some(j), Some(_)) if down => if j + 4 < tiles { st.sel + 4 } else { 0 },
                (Some(j), Some(f)) if up => if j >= 4 { st.sel - 4 } else if f > 0 { f - 1 } else { n - 1 },
                (Some(j), _) if left => st.sel - (j > 0) as usize,
                (Some(j), _) if right => st.sel + (j + 1 < tiles) as usize,
                _ => (st.sel + if down { 1 } else { n - 1 }) % n,
            };
            st.moved = true;
        }
        if !st.moved {
            let mut rows = lines.iter().filter_map(|l| if let Line::Row(k) = l { Some(k) } else { None });
            st.sel = rows.position(|k| matches!(k, Kind::Search(_))).unwrap_or(0);
        }
        st.sel = st.sel.min(n.saturating_sub(1));

        // Open: see OPEN_*. Close: both 120ms, the same way back.
        let secs = |opening: f32| if calm { 0. } else if live { opening } else { CLOSE as f32 };
        let veil = tween(ctx, Id::unique("palette-veil"), live as u8 as f32, secs(OPEN_VEIL), ease_out);
        let rise = tween(ctx, Id::unique("palette-rise"), live as u8 as f32, secs(OPEN_BOX), |t| bezier(0.16, 1., 0.3, 1., t));
        // The clock that drops a closed one needs frames even once both are at rest.
        if !live {
            ctx.request_repaint();
        }

        let scr = ctx.content_rect();
        let liquid = crate::glass::liquid_on();
        let search = st.mode == Mode::Search;
        let w = (if search { SEARCH_W } else { W }).min(scr.width() - 48.);
        let x0 = scr.center().x - w / 2.;
        // Search grows out of the titlebar pill; commands open as a popup below it.
        let top = if search { self.search_bar.min.y } else { scr.min.y + TOP };
        // Search keeps the pill's own height for the input, with a little room under it; its row centre is the pill's.
        let (inp_h, ic) = if search { (40., top + if liquid { 17. } else { 16. }) } else { (INPUT_H, top + INPUT_H / 2.) };
        let hot0 = self.search_hot;
        let content_h: f32 = lines.iter().map(height).sum();
        let max_h = MAX_H.min(scr.height() - (top - scr.min.y) - 16.).max(inp_h + FOOT_H + 80.);
        let res_h = (content_h + 8.).min(max_h - inp_h - FOOT_H);
        let boxr = Rect::from_min_size(pos2(x0, top), vec2(w, inp_h + res_h + FOOT_H));
        // Search reveals its box from the bar it grew out of; the contents stay at their final place and are clipped to it.
        let shown = if search { Rect::from_min_max(self.search_bar.min.lerp(boxr.min, rise), self.search_bar.max.lerp(boxr.max, rise)) } else { boxr };
        let list_inset = if liquid { 6. } else { 8. };
        let list_r = Rect::from_min_size(pos2(x0 + list_inset, top + inp_h), vec2(w - 2. * list_inset, res_h - 8.));
        let foot_r = Rect::from_min_size(pos2(x0, boxr.max.y - FOOT_H), vec2(w, FOOT_H));

        let input_id = Id::unique("palette-input");
        // Like Google: highlighting a recent search or completion with the arrows copies it into the input to edit; any other row restores what was typed.
        if live && (down || up) {
            let shown = match lines.iter().filter_map(|l| if let Line::Row(k) = l { Some(k) } else { None }).nth(st.sel) {
                Some(Kind::Recent(s) | Kind::Complete(s)) => s.clone(),
                _ => st.base.clone(),
            };
            if shown != st.query {
                let mut edit = egui::text_edit::TextEditState::load(ctx, input_id).unwrap_or_default();
                edit.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(shown.chars().count()))));
                edit.store(ctx, input_id);
                st.query = shown;
            }
        }
        let (mut run, mut close, mut clear, mut rm) = (None::<Kind>, esc && live, false, None::<String>);
        let mut menu = None::<(egui::Response, Item)>;
        Area::new(Id::unique("palette-scrim")).order(Order::Foreground).fixed_pos(scr.min).interactable(live).show(ctx, |ui| {
            let r = ui.allocate_rect(scr, if live { Sense::click_and_drag() } else { Sense::hover() });
            close |= r.clicked() && live;
            ui.painter().rect_filled(scr, 0., Color32::from_black_alpha((107. * veil) as u8));
        });
        let box_layer = LayerId::new(Order::Tooltip, Id::unique("palette-box"));
        Area::new(box_layer.id).order(Order::Tooltip).fixed_pos(boxr.min).interactable(live).show(ctx, |ui| {
            ui.set_opacity(if search { 1. } else { veil });
            ui.allocate_rect(shown, if live { Sense::click_and_drag() } else { Sense::hover() }); // clicks on the box must not count as outside
            let p = ui.painter().clone().with_clip_rect(scr.expand(80.));
            let cr = if liquid {
                if search { 17. + rise } else { 18. }
            } else if search {
                16. - 4. * rise
            } else {
                12.
            };
            if liquid {
                let panel = if !search && rise < 1. {
                    let s = 0.97 + 0.03 * rise;
                    let dy = -8. * (1. - rise);
                    Rect::from_min_size(pos2(boxr.center().x - boxr.width() * 0.5 * s, boxr.min.y + dy), boxr.size() * s)
                } else {
                    shown
                };
                crate::liquid::popover_bg(&p, &t, panel, cr, if search { 1. } else { veil });
            } else {
                shadow(&p, shown, cr, 24, 64, 115);
                p.rect_filled(shown, rad(cr), if search { t.s2.lerp_to_gamma(t.s3, hot0 * (1. - rise)) } else { t.s2 });
                p.rect_stroke(shown, rad(cr), Stroke::new(1., t.edge()), StrokeKind::Outside);
            }
            ui.set_clip_rect(shown);

            let mut draw_contents = |ui: &mut egui::Ui| {
                let on_glass = crate::liquid::is_on_glass();
                let row_hot = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s3 };
                let top_bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32).gamma_multiply(0.65) } else { t.s1 };
                let x_bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
                let ph = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s3 };
                let div = if on_glass { crate::liquid::SurfaceColors::glass_separator(t.dark as u8 as f32) } else { t.edge() };

                // Input row.
                if liquid && live {
                    let ring_r = if search {
                        let h = (shown.height() - 4.).clamp(24., 30.);
                        Rect::from_center_size(pos2(shown.center().x, ic), vec2((shown.width() - 6.).max(0.), h))
                    } else {
                        Rect::from_min_max(pos2(boxr.min.x + 6., boxr.min.y + 6.), pos2(boxr.max.x - 6., boxr.min.y + INPUT_H - 6.))
                    };
                    let ring_rad = if search { (ring_r.height() * 0.5).min((cr - 3.).max(6.)) } else { (cr - 6.).max(6.) };
                    ui.painter().rect_stroke(ring_r, rad(ring_rad), Stroke::new(1.75, t.ax.gamma_multiply(0.85)), StrokeKind::Inside);
                }
                let (lx, ex) = if search { (shown.min.x + 20., shown.min.x + 36.) } else { (x0 + 24., x0 + 42.) };
                icon(ui, icon!("search"), pos2(lx, ic), 16., t.tm);
                let edit = Rect::from_min_max(pos2(ex, ic - 16.), pos2((if search { shown.max.x } else { boxr.max.x }) - 16., ic + 16.));
                // Guarded: request_focus interrupts the IME, which on Android hides and re-shows the keyboard every frame.
                if live && !ui.memory(|m| m.has_focus(input_id)) {
                    ui.memory_mut(|m| m.request_focus(input_id)); // modal: typing always goes to the palette
                }
                {
                    let vis = ui.visuals_mut();
                    vis.selection.bg_fill = t.ax.gamma_multiply(0.35);
                    vis.selection.stroke = Stroke::new(1.5, t.ax);
                    vis.text_cursor.stroke = Stroke::new(2.0, t.ax);
                }
                let te = ui.put(edit, egui::TextEdit::singleline(&mut st.query).id(input_id).frame(egui::Frame::NONE).font(font(if search { 13. } else { 15. })).align(Align2::LEFT_CENTER)
                    .hint_text(egui::RichText::new(if search { "Search" } else { "Type a command" }).color(t.tm)).desired_width(edit.width()));
                if te.changed() | crate::phone::ime::bind(&ctx, &te, &mut st.query) {
                    (st.sel, st.typed, st.moved, st.base) = (0, now, false, st.query.clone());
                    ctx.request_repaint(); // the list below was built from the previous text
                }

                // Rows.
                let moved = down || up || left || right;
                let mut lui = App::region(ui, list_r);
                lui.spacing_mut().item_spacing = vec2(0., 0.);
                let out = ScrollArea::vertical().id_salt("palette-list").auto_shrink(false).scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden).show(&mut lui, |ui| {
                    let mut k = 0;
                    let mut tile_row = Rect::NOTHING;
                    for (i, line) in lines.iter().enumerate() {
                        let p = ui.painter().clone();
                        match line {
                            Line::Head(s) => {
                                let (r, _) = ui.allocate_exact_size(vec2(list_r.width(), HEAD), Sense::hover());
                                let mut job = LayoutJob::single_section(s.to_uppercase(), TextFormat { font_id: font_w(10.5, Weight::Semi), color: t.tf, extra_letter_spacing: 0.735, ..Default::default() });
                                job.wrap.max_width = r.width() - 20.;
                                let g = p.layout_job(job);
                                p.galley(pos2(r.min.x + 10., r.max.y - 4. - g.size().y), g, t.tf);
                                if *s == "Recent searches" && live {
                                    let cr = Rect::from_min_max(pos2(r.max.x - 56., r.min.y + 4.), pos2(r.max.x - 6., r.max.y));
                                    let ch = ui.interact(cr, ui.scope_id().with("palette-clear"), Sense::click());
                                    if ch.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    p.text(pos2(cr.max.x - 4., cr.center().y), Align2::RIGHT_CENTER, "Clear", font(12.), if ch.hovered() { t.tx } else { t.tm });
                                    clear |= ch.clicked();
                                }
                            }
                            Line::Row(kind) => {
                                let this = k;
                                k += 1;
                                let h = height(line);
                                let (r, resp) = if let Kind::Tile(_, j) = kind {
                                    if j % 4 == 0 {
                                        tile_row = ui.allocate_exact_size(vec2(list_r.width(), h), Sense::hover()).0;
                                    }
                                    let tx0 = tile_row.min.x + (tile_row.width() - (4. * TILE + 3. * GAP)).max(0.) * 0.5;
                                    let cell = Rect::from_min_size(pos2(tx0 + (j % 4) as f32 * (TILE + GAP), tile_row.min.y), vec2(TILE, TILE));
                                    (cell, ui.interact(cell, ui.scope_id().with(("palette-tile", j)), Sense::click()))
                                } else {
                                    ui.allocate_exact_size(vec2(list_r.width(), h), Sense::click())
                                };
                                let p = p.with_clip_rect(r.intersect(p.clip_rect()));
                                let vr = match kind {
                                    Kind::Tile(..) => r,
                                    Kind::Top(_) => r.shrink2(vec2(0., 4.)),
                                    _ => Rect::from_min_size(r.min, vec2(r.width(), height(line))),
                                };
                                let on = this == st.sel;
                                if live && resp.hovered() && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                                    (st.sel, st.moved) = (this, true); // moved keeps the default-selection reset above from undoing it next frame
                                }
                                if resp.hovered() && live {
                                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if on {
                                    if moved {
                                        ui.scroll_to_rect(r, None);
                                    }
                                    if !matches!(kind, Kind::Tile(..)) {
                                        p.rect_filled(vr, rad(if on_glass || matches!(kind, Kind::Top(_)) { 12. } else { 8. }), row_hot);
                                    }
                                } else if matches!(kind, Kind::Top(_)) {
                                    p.rect_filled(vr, rad(12.), top_bg);
                                }
                                let cy = vr.center().y;
                                let (icx, tx) = (vr.min.x + 10. + 9., vr.min.x + 10. + 18. + 12.);
                                let reg = font(13.);
                                match kind {
                                    Kind::Recent(s) => {
                                        icon(ui, icon!("histf"), pos2(icx, cy), 18., t.tm);
                                        // The x shows on hover or selection and takes its own clicks.
                                        let xr = Rect::from_center_size(pos2(vr.max.x - 10. - 12., cy), vec2(24., 24.));
                                        let xh = ui.interact(xr, ui.scope_id().with(("palette-rm", i)), Sense::click());
                                        if live && (on || resp.hovered() || xh.hovered()) {
                                            if xh.hovered() {
                                                p.circle_filled(xr.center(), 12., x_bg);
                                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                            }
                                            icon(ui, icon!("x"), xr.center(), 14., if xh.hovered() { t.tx } else { t.tf });
                                        }
                                        trunc(&p, pos2(tx, cy), vr.max.x - 10. - 24. - 8. - tx, s, reg, t.tx);
                                        if xh.clicked() && live {
                                            rm = Some(s.clone());
                                        } else if resp.clicked() && !xh.hovered() {
                                            run = Some(kind.clone());
                                        }
                                        continue;
                                    }
                                    Kind::Search(q) => {
                                        icon(ui, icon!("search"), pos2(icx, cy), 18., t.tm);
                                        rich(&p, pos2(tx, cy), vr.max.x - 10. - tx, &[("Search for “", reg.clone(), t.tx), (q, font_w(13., Weight::Semi), t.tx), ("”", reg, t.tx)]);
                                    }
                                    Kind::Complete(c) => {
                                        icon(ui, icon!("search"), pos2(icx, cy), 18., t.tm);
                                        // What was typed stays regular and muted, what YouTube Music adds is bold.
                                        let (pre, m, post) = split(c, st.base.trim());
                                        let semi = font_w(13., Weight::Semi);
                                        rich(&p, pos2(tx, cy), vr.max.x - 10. - tx, &[(pre, semi.clone(), t.tx), (m, reg, t.tm), (post, semi, t.tx)]);
                                    }
                                    Kind::Entity(it) => {
                                        let cover = Rect::from_min_size(pos2(vr.min.x + 10., cy - 15.), vec2(30., 30.));
                                        let cr = if it.r#type == "artist" { 15. } else { 6. };
                                        p.rect_filled(cover, rad(cr), ph);
                                        if let Some(u) = &it.thumbnail {
                                            paint_cover(ui, &sized_url(u, 96), cover, rad(cr), Color32::WHITE);
                                        }
                                        let tx = cover.max.x + 12.;
                                        let (pre, m, post) = split(&it.title, st.base.trim());
                                        let exp = (it.explicit && it.r#type == "song").then_some((14., t.tm));
                                        let max_w = vr.max.x - 10. - tx - exp.map_or(0., |(s, _)| s + 5.);
                                        let r = rich(&p, pos2(tx, cy - 8.), max_w, &[(pre, reg.clone(), t.tx), (m, reg.clone(), t.ax), (post, reg, t.tx)]);
                                        if let Some((size, tint)) = exp {
                                            if max_w >= 8. {
                                                icon(ui, icon!("explicit"), pos2(r.max.x + 5. + size / 2., cy - 8.), size, tint);
                                            }
                                        }
                                        let sub = [Some(type_label(&it.r#type)).filter(|s| !s.is_empty()), Some(it.sub()).filter(|s| !s.is_empty())].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                                        trunc(&p, pos2(tx, cy + 8.), vr.max.x - 10. - tx, &sub, font(12.), t.tm);
                                    }
                                    Kind::Tile(it, _) => {
                                        p.rect_filled(vr, rad(10.), ph);
                                        if let Some(u) = &it.thumbnail {
                                            paint_cover(ui, &sized_url(u, 256), vr, rad(10.), Color32::WHITE);
                                        }
                                        if on {
                                            p.rect_stroke(vr, rad(10.), Stroke::new(2.5, t.ax), StrokeKind::Inside);
                                        }
                                        resp.clone().tip(&t, &it.title);
                                    }
                                    Kind::Top(it) => {
                                        let cover = Rect::from_min_size(pos2(vr.min.x + 14., cy - 32.), vec2(64., 64.));
                                        let cr = if it.r#type == "artist" { 32. } else { 8. };
                                        p.rect_filled(cover, rad(cr), ph);
                                        if let Some(u) = &it.thumbnail {
                                            paint_cover(ui, &sized_url(u, 192), cover, rad(cr), Color32::WHITE);
                                        }
                                        let tx = cover.max.x + 16.;
                                        let w = vr.max.x - 12. - tx;
                                        let sub = [Some(type_label(&it.r#type)).filter(|s| !s.is_empty()), Some(it.sub()).filter(|s| !s.is_empty())].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                                        p.text(pos2(tx, cy - 22.), Align2::LEFT_CENTER, "TOP RESULT", font_w(10.5, Weight::Semi), t.tf);
                                        title_trunc(ui, &p, pos2(tx, cy - 2.), w, &it.title, font_w(17., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((15., t.tm)));
                                        trunc(&p, pos2(tx, cy + 18.), w, &sub, font(12.), t.tm);
                                    }
                                    Kind::Entry(en) => {
                                        icon(ui, en.icon, pos2(icx, cy), 18., t.tm);
                                        let hint_w = if en.hint.is_empty() { 0. } else { text_w(&p, en.hint, FontId::monospace(10.5)) + 12. };
                                        trunc(&p, pos2(tx, cy), vr.max.x - 10. - hint_w - tx, en.label, reg, t.tx);
                                        p.text(pos2(vr.max.x - 10., cy), Align2::RIGHT_CENTER, en.hint, FontId::monospace(10.5), t.tf);
                                    }
                                }
                                if resp.clicked() && live {
                                    run = Some(kind.clone());
                                }
                                if let Kind::Entity(it) | Kind::Top(it) | Kind::Tile(it, _) = kind {
                                    if live && resp.menu_click() {
                                        menu = Some((resp, it.clone()));
                                    }
                                }
                            }
                        }
                    }
                });
                if !on_glass {
                    scroll_fades(&lui, &out, t.s2);
                }

                // Footer.
                let fp = if on_glass { ui.painter() } else { &p };
                fp.hline(foot_r.x_range(), foot_r.min.y, Stroke::new(1., div));
                let mut x = foot_r.min.x + 16.;
                for (key, what) in [("↑↓", "Navigate"), ("Enter", "Open"), ("Esc", "Close")] {
                    let mono = FontId::monospace(10.5);
                    fp.text(pos2(x, foot_r.center().y), Align2::LEFT_CENTER, key, mono.clone(), t.tm);
                    x += text_w(fp, key, mono) + 6.;
                    fp.text(pos2(x, foot_r.center().y), Align2::LEFT_CENTER, what, font(12.), t.tf);
                    x += text_w(fp, what, font(12.)) + 16.;
                }
            };
            if liquid {
                crate::liquid::with_on_glass(true, || draw_contents(ui));
            } else {
                draw_contents(ui);
            }
        });
        // Scale 0.97 → 1 about the box's top centre while it rises 8px; shapes only, so input keeps its coordinates.
        if rise < 1. && !search {
            let s = 0.97 + 0.03 * rise;
            let pivot = vec2(boxr.center().x, boxr.min.y);
            let tf = TSTransform::new(pivot * (1. - s) + vec2(0., -8. * (1. - rise)), s);
            ctx.transform_layer_shapes_after_rounding(box_layer, tf);
            crate::glass::transform_want(ctx, box_layer, 0..usize::MAX, tf);
        }

        if enter && live && run.is_none() {
            let mut rows = lines.iter().filter_map(|l| if let Line::Row(k) = l { Some(k) } else { None });
            run = rows.nth(st.sel).cloned();
        }
        // A pasted link needs no Enter.
        if live && run.is_none() && st.mode == Mode::Search && crate::openlink::is_music_link(&st.base) {
            if now - st.typed >= 0.35 {
                run = Some(Kind::Search(st.base.clone()));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(360));
            }
        }
        // The menu's layer is under the box, so the box leaves for it.
        if run.is_some() || menu.is_some() {
            close = true;
        }
        if close && st.closing.is_none() {
            st.closing = Some(now);
        }
        if clear {
            self.recents.clear();
        }
        if let Some(s) = rm {
            self.recents.retain(|r| *r != s);
        }
        if search {
            self.search_draft = st.query.clone();
        }
        self.palette = Some(st);
        if let Some((r, it)) = menu {
            self.card_menu(&r, r.rect, &it);
        }
        if let Some(kind) = run {
            match kind {
                Kind::Recent(s) | Kind::Search(s) | Kind::Complete(s) => self.run_search(&s),
                Kind::Entity(it) | Kind::Top(it) => {
                    self.remember_search(&it.title);
                    self.open_item(ctx, &it);
                }
                Kind::Tile(it, _) => self.open_item(ctx, &it),
                Kind::Entry(en) => self.run_act(ctx, en.act),
            }
        }
    }

    fn run_act(&mut self, ctx: &Context, a: Act) {
        match a {
            Act::Go(r) => self.go(r),
            Act::Settings => self.open_settings(ctx, crate::settings::Tab::Me),
            Act::Player => self.set_player((!self.player_open).then_some(self.view)),
            Act::Library => self.lib_open = !self.lib_open,
            Act::PlayPause => self.pl.toggle(ctx),
            Act::Next => self.pl.next(ctx),
            Act::Prev => self.pl.prev(ctx),
            Act::Shuffle => self.pl.toggle_shuffle(),
            Act::ShuffleLibrary => self.shuffle_library(ctx),
            Act::Repeat => self.pl.toggle_repeat(),
            Act::Like => self.pl.set_like(ctx),
            Act::View(v) => self.set_player(Some(v)),
            Act::Artist => {
                if let Some(id) = self.pl.song().and_then(|s| s.artist_id.clone()) {
                    self.open_artist(&id);
                }
            }
            Act::SleepIn(m) => {
                self.sleep = crate::sleep::Sleep::minutes(m);
                crate::toast::info(format!("Pausing in {m} min"));
            }
            Act::SleepEnd => match self.pl.song() {
                Some(s) => {
                    self.sleep = crate::sleep::Sleep::EndOfSong(s.title.clone(), s.artist.clone());
                    crate::toast::info("Pausing when this song ends");
                }
                None => crate::toast::info("Nothing is playing"),
            },
            Act::SleepOff => {
                self.sleep = Default::default();
                crate::toast::info("Sleep timer off");
            }
            Act::Theme(m) => self.opts.mode = m,
            Act::LyricsFull => {
                self.set_player(Some(PlayerView::Lyrics));
                self.set_immersive(ctx, true);
            }
            Act::Float => {
                self.float = true;
                crate::tray::destroy(ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{build, filter, split, Act, Kind, Line, Mode, ENTRIES};
    use crate::data::{Item, Suggest};

    fn labels(q: &str) -> Vec<&'static str> {
        filter(q, true).iter().map(|e| e.label).collect()
    }

    #[test]
    fn filter_matches_words_in_any_order_and_ranks_prefix_first() {
        assert_eq!(labels("").len(), ENTRIES.len());
        assert!(!filter("artist", false).iter().any(|e| matches!(e.act, Act::Artist)));
        assert_eq!(labels("NEXT"), ["Next song"]);
        assert_eq!(labels("song next"), ["Next song"]);
        assert!(labels("zzz").is_empty());
        // "s" prefixes Settings/Shuffle/Show…, which come before the later mid-word hits ("Downloads").
        let v = labels("s");
        let first_non_prefix = v.iter().position(|l| !l.to_lowercase().starts_with('s')).unwrap();
        assert!(v[..first_non_prefix].starts_with(&["Settings"]));
        assert!(v[first_non_prefix..].iter().all(|l| !l.to_lowercase().starts_with('s')));
    }

    #[test]
    fn split_finds_the_typed_part_case_insensitively() {
        assert_eq!(split("Night Bus Home", "bus"), ("Night ", "Bus", " Home"));
        assert_eq!(split("Night", "zzz"), ("Night", "", ""));
    }

    #[test]
    fn rows_follow_the_mode_and_typing_state() {
        let rows = |lines: &[Line]| lines.iter().filter_map(|l| if let Line::Row(k) = l { Some(k.clone()) } else { None }).collect::<Vec<_>>();
        let song = |t: String| Item { r#type: "song".into(), title: t, ..Default::default() };
        let recents: Vec<String> = ["a", "b", "c", "d", "e", "f", "g"].map(String::from).into();
        let grid: Vec<Item> = (0..8).map(|i| song(format!("Top {i}"))).collect();
        // Empty search box: the six latest recents, then the eight most played; no commands.
        let empty = rows(&build(Mode::Search, "", &recents, None, false, &grid));
        assert!(matches!(&empty[..7], [Kind::Recent(_), Kind::Recent(_), Kind::Recent(_), Kind::Recent(_), Kind::Recent(_), Kind::Recent(_), Kind::Tile(_, 0)]));
        assert_eq!(empty.len(), 14);
        // Commands: only entries, never search rows.
        let cmds = rows(&build(Mode::Command, "next", &recents, None, false, &grid));
        assert!(matches!(&cmds[..], [Kind::Entry(_)]));
        // Typing: the best match as a card, then "Search for", completions without the typed text, the other entities.
        let sugg = Suggest {
            queries: ["night", "night bus", "night shift", "night drive", "night owl"].map(String::from).into(),
            items: (0..5).map(|i| song(format!("Night {i}"))).collect(),
        };
        let typed = rows(&build(Mode::Search, " night ", &recents, Some(&sugg), false, &grid));
        assert!(matches!(&typed[..3], [Kind::Top(_), Kind::Search(q), Kind::Complete(_)] if q == "night"));
        assert_eq!(typed.iter().filter(|k| matches!(k, Kind::Complete(_))).count(), 3);
        assert!(!typed.iter().any(|k| matches!(k, Kind::Complete(c) if c == "night")));
        assert_eq!(typed.iter().filter(|k| matches!(k, Kind::Entity(_))).count(), 4);
    }
}
