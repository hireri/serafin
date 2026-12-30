//! Generic popup menu: rounded surface with shadow, items with leading icon or trailing check, headings, dividers, segmented icon rows.
//! Caller owns the `open` flag (toggle it from the anchor button); the menu closes itself on Esc or a press outside it.
//! It stays open after a pick so radio-style menus can show the change; set `open = false` to close on pick.

#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::rfd;
use crate::tip::Tip;
use crate::app::App;
use crate::data::{self, Credit, State, Track};
use crate::gfx::*;
use crate::theme::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Area, Context, Id, Key, Order, Rect, Sense};

const W: f32 = 232.;

/// What a right-click menu is for. Set `App::ctx_menu = Some((pointer, target))` on `secondary_clicked()`; `App::context_menu` draws it.
#[derive(Clone)]
pub enum Target {
    /// A song (track row, song card, the player's current song).
    Track(Track),
    /// A song listed on a playlist page the user can edit: a song menu plus "Remove from this playlist" (the playlist's id).
    PlTrack(Track, String),
    /// An album, playlist (YouTube or Spotify) or artist; `r#type` says which.
    Item(data::Item),
    /// Entry `i` of the play queue.
    Queue(usize),
    /// Several songs picked in a table, and the editable playlist the page lists, if any.
    Tracks(Vec<Track>, Option<String>),
    /// The visualizer's style picker, from right-clicking a visualizer button.
    VizStyle,
    /// How a song list is sorted; the choice is kept in egui's memory under this id.
    Sort(egui::Id),
}

#[derive(Clone)]
pub enum Item<'a> {
    Heading(&'a str),
    Divider,
    /// (id, label, checked): radio-style row, checkmark on the right.
    Check(usize, &'a str, bool),
    /// (id, label, leading icon).
    Action(usize, &'a str, Option<&'static str>),
    /// Icon-only toggle row: (id, icon, tooltip, selected).
    Seg(&'a [(usize, &'static str, &'a str, bool)]),
    /// Strip of side-by-side actions: (id, icon, short label).
    Quick(Vec<(usize, &'static str, &'static str)>),
    /// A row with subtext, led by the picture at the URL, or the icon without one: (id, label, subtext, icon, picture).
    /// An empty URL is a picture still being looked up.
    Rich(usize, &'a str, String, &'static str, Option<String>),
    /// A row of round choices without labels: (id, picture, icon shown without one, tooltip, destructive).
    Strip(Vec<(usize, Option<String>, &'static str, String, bool)>),
}

fn height(i: &Item) -> f32 {
    match i {
        Item::Heading(_) => 26.,
        Item::Divider => 9.,
        Item::Check(..) | Item::Action(..) => 35.,
        Item::Seg(_) => 46.,
        Item::Quick(_) => 56.,
        Item::Rich(..) => 45.,
        Item::Strip(_) => 52.,
    }
}

/// Draws the menu with its top-left near `at` (clamped on screen, flipped upward if it would overflow the bottom).
/// `keep` is a rect whose presses don't count as "outside" (the anchor button, which toggles `open` itself).
/// Returns the id of the item clicked this frame.
pub fn show(ctx: &Context, t: &Theme, id: &'static str, open: &mut bool, at: egui::Pos2, keep: Rect, items: &[Item]) -> Option<usize> {
    show_sized(ctx, t, id, open, at, keep, items, W)
}

/// [`show`] at a width of its own, for menus whose few short labels would swim in the usual one.
pub fn show_sized(ctx: &Context, t: &Theme, id: &'static str, open: &mut bool, at: egui::Pos2, keep: Rect, items: &[Item], width: f32) -> Option<usize> {
    let phone = crate::phone::is_phone();
    let liquid = crate::glass::liquid_on();
    let use_morph = liquid && !phone;
    if !use_morph && !*open {
        return None;
    }
    let full = 12. + items.iter().map(height).sum::<f32>();
    let scr = ctx.content_rect();
    // A list longer than the window (many playlists) scrolls inside it.
    let h = full.min(scr.height() - 16.);
    let mut pos = at;
    if pos.y + h > scr.max.y - 8. {
        pos.y = (at.y - h - 12.).max(scr.min.y + 8.);
    }
    pos.x = pos.x.min(scr.max.x - width - 8.).max(8.);
    let rect = Rect::from_min_size(pos, vec2(width, h));
    let morph_id = Id::unique(id);
    let cache_id = morph_id.with("last_morph");
    let outer_r = if liquid { 18. } else { 14. };
    let row_r = if liquid { 12. } else { 8. };
    let morph = if use_morph {
        let anchor = if keep.is_positive() { keep } else { Rect::from_center_size(at, vec2(18., 18.)) };
        if *open {
            ctx.data_mut(|d| d.insert_temp(cache_id, (anchor, rect)));
        }
        let m = crate::liquid::popup_morph(ctx, morph_id, *open, anchor, rect, outer_r);
        if !*open && !m.live {
            return None;
        }
        Some(m)
    } else {
        None
    };
    let mut picked = None;
    if *open {
        crate::phone::scroll::block(ctx, scr, true);
        crate::modal::popup(ctx, rect);
    }
    let area_pos = morph.map_or(pos, |m| m.rect.min);
    let scroll_id = morph_id.with("scroll");
    Area::new(morph_id).order(Order::Foreground).interactable(*open).fixed_pos(area_pos).show(ctx, |ui| {
        let mut scrolled = 0.;
        if *open {
            let bg = ui.allocate_rect(morph.map_or(rect, |m| m.rect), Sense::click_and_drag()); // swallow clicks so they don't reach widgets beneath
            let wheel = if ui.rect_contains_pointer(rect) { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0. };
            scrolled = ctx.data_mut(|d| {
                let s = d.get_temp_mut_or_default::<f32>(scroll_id);
                *s = (*s - wheel - bg.drag_delta().y).clamp(0., full - h);
                *s
            });
        } else {
            ctx.data_mut(|d| d.remove::<f32>(scroll_id));
        }
        let peek_a = 1. - 0.5 * crate::phone::scroll::peek(ctx);
        let mut draw_items = |ui: &mut egui::Ui, r_box: Rect| {
            if full > h {
                ui.set_clip_rect(r_box.shrink2(vec2(0., 6.)).intersect(ui.clip_rect()));
            }
            let p = ui.painter().clone();
            let on_glass = crate::liquid::is_on_glass();
            let row_hot = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s3 };
            let bar_bg = if on_glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32) } else { t.s1 };
            let div_col = if on_glass { crate::liquid::SurfaceColors::glass_separator(t.dark as u8 as f32) } else { t.edge() };
            let sense = if *open { Sense::click() } else { Sense::hover() };
            let (x0, x1) = (r_box.min.x + 6., r_box.max.x - 6.);
            let mut y = r_box.min.y + 6. - scrolled;
            let hot = |ui: &egui::Ui, k: usize, r: Rect, on: bool| {
                let resp = ui.interact(r, ui.scope_id().with(k), sense);
                if *open && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if on || (*open && resp.hovered()) {
                    ui.painter().rect_filled(r, rad(row_r), row_hot);
                }
                resp
            };
            for (k, item) in items.iter().enumerate() {
                let hh = height(item);
                match item {
                    Item::Heading(s) => {
                        p.text(pos2(x0 + 10., y + 8. + 7.), Align2::LEFT_CENTER, s.to_uppercase(), font_w(10.5, Weight::Semi), t.tf);
                    }
                    Item::Divider => {
                        p.rect_filled(Rect::from_min_max(pos2(x0 + 4., y + 4.), pos2(x1 - 4., y + 5.)), 0., div_col);
                    }
                    Item::Check(id, label, on) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 34.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        p.text(pos2(r.min.x + 10., r.center().y), Align2::LEFT_CENTER, label, if *on { font_w(13., Weight::Medium) } else { font(13.) }, t.tx);
                        if *on {
                            icon(ui, icon!("check"), pos2(r.max.x - 18., r.center().y), 16., t.tx);
                        }
                    }
                    Item::Action(id, label, ic) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 34.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let lx = if ic.is_some() { 36. } else { 10. };
                        trunc(&p, pos2(r.min.x + lx, r.center().y), r.width() - lx - 6., label, font(13.), t.tx);
                        if let Some(ic) = ic {
                            icon(ui, ic, pos2(r.min.x + 19., r.center().y), 16., t.tm);
                        }
                    }
                    Item::Seg(segs) => {
                        let bar = Rect::from_min_size(pos2(x0 + 4., y + 2.), vec2(x1 - x0 - 8., 40.));
                        p.rect_filled(bar, rad(12.), bar_bg);
                        let inner = bar.shrink(3.);
                        let bw = (inner.width() - 2. * (segs.len() as f32 - 1.)) / segs.len() as f32;
                        for (n, (id, ic, tip, on)) in segs.iter().enumerate() {
                            let r = Rect::from_min_size(pos2(inner.min.x + n as f32 * (bw + 2.), inner.min.y), vec2(bw, 34.));
                            let resp = hot(ui, 10_000 + k * 100 + n, r, *on);
                            let resp = if *open { resp.tip(t, tip) } else { resp };
                            if resp.clicked() && *open {
                                picked = Some(*id);
                            }
                            icon(ui, ic, r.center(), 16., if *on { t.tx } else { t.tm });
                        }
                    }
                    Item::Quick(q) => {
                        let bw = (x1 - x0) / q.len() as f32;
                        for (n, (id, ic, label)) in q.iter().enumerate() {
                            let r = Rect::from_min_size(pos2(x0 + n as f32 * bw, y), vec2(bw, 54.));
                            if hot(ui, 10_000 + k * 100 + n, r, false).clicked() && *open {
                                picked = Some(*id);
                            }
                            icon(ui, ic, pos2(r.center().x, r.min.y + 19.), 18., t.tx);
                            p.text(pos2(r.center().x, r.min.y + 40.), Align2::CENTER_CENTER, label, font(10.5), t.tm);
                        }
                    }
                    Item::Strip(chips) => {
                        let mut x = x0 + 4.;
                        for (n, (id, art, ic, tip, danger)) in chips.iter().enumerate() {
                            if *danger && n > 0 {
                                p.rect_filled(Rect::from_min_size(pos2(x - 1., y + 14.), vec2(1., 24.)), 0., div_col);
                                x += 7.;
                            }
                            let r = Rect::from_min_size(pos2(x, y + 6.), vec2(40., 40.));
                            let resp = ui.interact(r, ui.scope_id().with(10_000 + k * 100 + n), sense);
                            let resp = if *open { resp.tip(t, tip) } else { resp };
                            if *open && resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let rose = egui::Color32::from_rgb(0xff, 0x9f, 0xb4);
                            let bg = if *danger { row_hot.lerp_to_gamma(rose, 0.16) } else { row_hot };
                            p.circle_filled(r.center(), 20., if *open && resp.hovered() { bg.lerp_to_gamma(t.tx, 0.12) } else { bg });
                            match art {
                                Some(u) => paint_cover(ui, u, r, rad(20.), egui::Color32::WHITE),
                                None => icon(ui, ic, r.center(), 20., if *danger { rose } else { t.tx }),
                            }
                            if *open && resp.clicked() {
                                picked = Some(*id);
                            }
                            x += 48.;
                        }
                    }
                    Item::Rich(id, label, sub, ic, art) => {
                        let r = Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, 44.));
                        if hot(ui, k, r, false).clicked() && *open {
                            picked = Some(*id);
                        }
                        let c = pos2(r.min.x + 22., r.center().y);
                        match art {
                            Some(u) => {
                                let a = Rect::from_center_size(c, vec2(32., 32.));
                                let corner = rad(if (ARTIST_BASE..NEW_BASE).contains(id) { 16. } else { 6. });
                                paint_slot(ui, Some(u.as_str()).filter(|u| !u.is_empty()), a, corner, false);
                            }
                            None => icon(ui, ic, c, 16., t.tm),
                        }
                        let (x, w) = (r.min.x + 46., r.width() - 52.);
                        trunc(&p, pos2(x, r.center().y - 7.5), w, label, font(13.), t.tx);
                        trunc(&p, pos2(x, r.center().y + 9.), w, sub, font(11.), t.tm);
                    }
                }
                y += hh;
            }
        };
        if let Some(m) = morph {
            let bg_p = ui.painter().clone().with_clip_rect(scr);
            crate::liquid::popover_bg(&bg_p, t, m.rect, m.radius, m.presence);
            if m.content_alpha > 0.01 {
                ui.set_clip_rect(m.rect.shrink(1.0).intersect(scr));
                ui.set_opacity(m.content_alpha * peek_a);
                crate::liquid::with_on_glass(true, || draw_items(ui, rect.translate(m.content_offset)));
            }
        } else {
            ui.set_opacity(peek_a);
            if !liquid {
                shadow(ui.painter(), rect, 14., 16, 40, 102);
            }
            crate::phone::player::paint_modal_bg(ui, rect, rad(outer_r), t);
            if liquid {
                crate::liquid::with_on_glass(true, || draw_items(ui, rect));
            } else {
                draw_items(ui, rect);
            }
        }
    });
    if *open {
        let (esc, outside) = ctx.input(|i| (i.key_pressed(Key::Escape), i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !keep.contains(p))));
        if esc || outside {
            *open = false;
        }
    }
    picked
}

/// Steps the closing morph for a menu whose caller dropped its open state (`pl_pick` / `ctx_menu` became `None`).
fn closing(ctx: &Context, t: &Theme, id: &'static str) {
    if crate::phone::is_phone() || !crate::glass::liquid_on() {
        return;
    }
    let morph_id = Id::unique(id);
    let Some((anchor, rect)) = ctx.data(|d| d.get_temp::<(Rect, Rect)>(morph_id.with("last_morph"))) else {
        return;
    };
    let m = crate::liquid::popup_morph(ctx, morph_id, false, anchor, rect, 18.);
    if !m.live {
        return;
    }
    let scr = ctx.content_rect();
    Area::new(morph_id).order(Order::Foreground).interactable(false).fixed_pos(m.rect.min).show(ctx, |ui| {
        let bg_p = ui.painter().clone().with_clip_rect(scr);
        crate::liquid::popover_bg(&bg_p, t, m.rect, m.radius, m.presence);
    });
}

const PLAY: usize = 0;
const NEXT: usize = 1;
const QUEUE: usize = 2;
const SHUFFLE: usize = 3;
const OPEN: usize = 4;
const SONG: usize = 5;
const SAVE: usize = 8;
const REMOVE: usize = 9;
const LINK: usize = 10;
const DELETE: usize = 11;
const ADD: usize = 12;
const REMOVE_PL: usize = 13;
const RENAME: usize = 14;
const COVER: usize = 15;
const PIN: usize = 16;
const RADIO: usize = 17;
const DOWNLOAD: usize = 18;
const COPY: usize = 19;
const NEWPL: usize = 20;
const RADIO_SAVE: usize = 21;
const RADIO_REFRESH: usize = 22;
const PICK_BASE: usize = 100;
const VIZ_BASE: usize = 1000;
const SORT_BASE: usize = 1100;
/// One "Go to artist" row for each credited artist, in order.
const ARTIST_BASE: usize = 1200;
const NEW_BASE: usize = 100_000;

/// Tracks and items from YouTube Music or Spotify have a public link; a server's or SoundCloud's do not (yet).
fn linkable(src: Option<&str>) -> bool {
    matches!(src, None | Some("yt" | "youtube" | "spotify"))
}

fn open_item(t: &Track) -> Item<'static> {
    match &t.album {
        Some(a) => Item::Rich(SONG, "Open", a.clone(), icon!("mnote"), None),
        None => Item::Action(SONG, "Open", Some(icon!("mnote"))),
    }
}

fn download_all_item(ts: &[Track]) -> Option<Item<'static>> {
    let ok: Vec<&Track> = ts.iter().filter(|t| crate::downloads::can(t)).collect();
    (!ok.is_empty()).then(|| if ok.iter().all(|t| crate::downloads::has(t)) { Item::Action(DOWNLOAD, "Remove downloads", Some(icon!("mtrash"))) } else { Item::Action(DOWNLOAD, "Download", Some(icon!("imp"))) })
}

fn toggle_download(t: Track) {
    if crate::downloads::has(&t) {
        crate::downloads::remove(&t);
        crate::toast::info("Download removed");
    } else {
        crate::downloads::start(t);
    }
}

pub fn track_link(t: &Track) -> String {
    if t.source == "spotify" { format!("https://open.spotify.com/track/{}", t.id.trim_start_matches("spotify:")) } else { format!("https://music.youtube.com/watch?v={}", t.id) }
}

pub(crate) fn item_link(it: &data::Item) -> String {
    if it.source.as_deref() == Some("spotify") {
        return match it.id.trim_start_matches("spotify:") {
            "liked" => "https://open.spotify.com/collection/tracks".into(),
            id => format!("https://open.spotify.com/{}/{id}", it.r#type),
        };
    }
    match it.r#type.as_str() {
        "artist" => format!("https://music.youtube.com/channel/{}", it.id),
        "playlist" => format!("https://music.youtube.com/playlist?list={}", it.id.strip_prefix("VL").unwrap_or(&it.id)),
        _ => format!("https://music.youtube.com/browse/{}", it.id),
    }
}

impl App {
    /// Opens `m`; from a menu button (`btn`) a second click closes it instead.
    pub fn toggle_menu(&mut self, btn: Option<Rect>, m: (egui::Pos2, Target)) {
        if btn.is_some() && self.ctx_menu.is_some() {
            self.ctx_menu = None;
            self.ctx_keep = Rect::NOTHING;
        } else {
            self.ctx_keep = btn.unwrap_or(Rect::NOTHING);
            self.ctx_menu = Some(m);
        }
    }

    /// Toast after "Play next" / "Add to queue"; in a party it warns about songs the room may not be able to play.
    pub(crate) fn queued_toast(&self, next: bool, tracks: &[Track]) {
        let base = if next { "Playing next" } else { "Added to queue" };
        let foreign = tracks.iter().any(|t| !matches!(t.source.as_str(), "youtube" | "yt"));
        crate::toast::info(if foreign && self.party.room.is_some() && crate::phone::is_phone() { format!("{base} · guests may not hear this song") } else { base.to_string() });
    }

    /// Whether an image can be set on `it`: a playlist the user owns on a source that allows it, or (Jellyfin only) an album or artist.
    pub fn can_image(&self, it: &data::Item) -> bool {
        let src = it.source.as_deref().unwrap_or("yt");
        if !self.sources.can(src, "image") {
            return false;
        }
        match it.r#type.as_str() {
            "playlist" => it.editable,
            "album" | "artist" => src.starts_with("jellyfin"),
            _ => false,
        }
    }

    /// Whether some playlist the user can write to could take at least one of `tracks`.
    pub fn can_file(&self, tracks: &[Track]) -> bool {
        self.sources.with_cap("playlist_write").iter().any(|s| !self.sources.plan(s, tracks).is_empty())
    }

    /// Starts a new playlist holding `tracks` (maybe none): asks for the name at once when only one provider fits, else which provider first.
    pub fn new_playlist(&mut self, at: egui::Pos2, tracks: Vec<Track>) {
        let targets = self.playlist_targets(&tracks);
        match &targets[..] {
            [source] => self.name_ask = Some(crate::app::NameAsk { source: source.clone(), tracks, ..Default::default() }),
            _ => {
                self.pl_new_only = true;
                self.pl_pick = Some((at, tracks));
            }
        }
    }

    /// Providers that can host a playlist taking `tracks` (any, when there are none yet).
    fn playlist_targets(&self, tracks: &[Track]) -> Vec<String> {
        self.sources.with_cap("playlist_write").into_iter().filter(|s| tracks.is_empty() || !self.sources.plan(s, tracks).is_empty()).collect()
    }

    /// The "Add to playlist" list: the user's own playlists on every provider that can take the songs (grouped by provider
    /// once there are several), and "New playlist…". Songs from other providers are matched on YouTube Music when added there.
    pub fn playlist_picker(&mut self, ctx: &Context) {
        let made = self.data.open_new.lock().unwrap().take();
        if let Some(id) = made {
            self.open(crate::app::Route::Album, Some(("playlists", id)));
        }
        let Some((at, tracks)) = self.pl_pick.clone() else {
            closing(ctx, &self.t, "pl-pick");
            return;
        };
        // A playlist made since the library was last on screen has to be in the list.
        self.sync_library(ctx);
        let targets = self.playlist_targets(&tracks);
        let names: Vec<String> = targets.iter().map(|s| self.sources.name(s)).collect();
        let many = targets.len() > 1;
        let existing = !tracks.is_empty() && !self.pl_new_only;
        // (id, name, source), in the order shown.
        let mut mine: Vec<(String, String, String, String, Option<String>)> = vec![];
        let mut starts = vec![];
        if existing {
            for src in &targets {
                starts.push(mine.len());
                mine.extend(self.lib_items.iter().filter(|i| i.kind == 1 && i.editable && i.off.is_none() && i.source.as_deref() == Some(src.as_str())).map(|i| (i.id.clone(), i.title.clone(), src.clone(), i.sub.clone(), i.thumb.clone())));
            }
            starts.push(mine.len());
        }
        let mut items = vec![Item::Heading(if targets.is_empty() { "No playlist can take these songs" } else if existing { "Add to playlist" } else { "New playlist" })];
        for k in 0..targets.len() {
            if many {
                items.push(Item::Heading(&names[k]));
            }
            if existing {
                let (from, to) = (starts[k], starts[k + 1]);
                items.extend(mine[from..to].iter().enumerate().map(|(i, (_, name, _, sub, art))| Item::Rich(PICK_BASE + from + i, name.as_str(), sub.clone(), icon!("pl"), art.clone())));
            }
            if existing {
                items.push(Item::Divider);
            }
            items.push(Item::Action(NEW_BASE + k, "New playlist…", Some(icon!("plus"))));
        }
        let t = self.t;
        let mut open = true;
        let picked = show(ctx, &t, "pl-pick", &mut open, at, Rect::NOTHING, &items);
        if !open || picked.is_some() {
            self.pl_pick = None;
            self.pl_new_only = false;
        }
        match picked {
            Some(p) if p >= NEW_BASE => self.name_ask = Some(crate::app::NameAsk { source: targets[p - NEW_BASE].clone(), tracks, ..Default::default() }),
            Some(p) if p >= PICK_BASE => {
                if let Some((id, name, src, ..)) = mine.get(p - PICK_BASE) {
                    let plan = self.sources.plan(src, &tracks);
                    self.data.put_songs(ctx, src, Some(id), name.clone(), plan);
                }
            }
            _ => {}
        }
    }

    /// Draws the right-click menu in `ctx_menu`, if any, and runs the picked action. On a phone it is a bottom sheet.
    pub fn context_menu(&mut self, ctx: &Context) {
        let Some((at, target)) = self.ctx_menu.clone() else {
            if crate::phone::is_phone() {
                crate::phone::player::track_sheet_leaving(self, ctx);
            } else {
                closing(ctx, &self.t, "ctx-menu");
            }
            return;
        };
        let Some((items, songs, saved)) = self.menu_items(ctx, &target) else {
            self.ctx_menu = None;
            closing(ctx, &self.t, "ctx-menu");
            return;
        };
        let picked = if crate::phone::is_phone() {
            crate::phone::player::track_sheet(self, ctx, &target, &items)
        } else {
            let mut open = true;
            let picked = show(ctx, &self.t, "ctx-menu", &mut open, at, self.ctx_keep, &items);
            if !open || picked.is_some() {
                self.ctx_menu = None;
                self.ctx_keep = Rect::NOTHING;
            }
            picked
        };
        if let Some(pick) = picked {
            self.run_pick(ctx, at, target, pick, songs, saved);
        }
    }

    /// "Go to artist" with the artist's picture.
    fn artist_item(&self, ctx: &Context, i: usize, id: &str, name: String) -> Item<'static> {
        let art = match &*self.data.detail(ctx, "artists", id).lock() {
            State::Ready(d) => d.item.thumbnail.clone(),
            State::Failed(_) => None,
            _ => Some(String::new()),
        };
        // The picture goes on from the blobs shown while its address was looked up.
        let waited = Id::unique(("artist-wait", id));
        match art.as_deref() {
            Some("") => {
                ctx.data_mut(|d| d.insert_temp(waited, true));
            }
            Some(url) if ctx.data_mut(|d| d.remove_temp::<bool>(waited)).is_some() => continue_as(ctx, None, url),
            _ => {}
        }
        Item::Rich(ARTIST_BASE + i, "Go to artist", name, icon!("martist"), art)
    }

    fn artist_items(&self, ctx: &Context, all: Vec<Credit>) -> Vec<Item<'static>> {
        all.into_iter().enumerate().filter_map(|(i, (name, id))| Some(self.artist_item(ctx, i, &id?, name))).collect()
    }

    /// A song's artists, looking a bare YouTube one (a party's, a restored queue's) up for their pages.
    fn song_credits(&self, ctx: &Context, t: &Track) -> Vec<Credit> {
        let own = t.credits();
        if own.iter().all(|c| c.1.is_some()) || !matches!(t.source.as_str(), "yt" | "youtube") || t.id.is_empty() {
            return own;
        }
        let found = self.data.song_info(ctx, &t.id).ready().map(|i| i.credits());
        found.filter(|f| f.iter().filter(|c| c.1.is_some()).count() > own.iter().filter(|c| c.1.is_some()).count()).unwrap_or(own)
    }

    /// The artists of an album card: its first song's, once the page has loaded.
    fn album_credits(it: &data::Item, songs: Option<&[Track]>) -> Vec<Credit> {
        let mut all = songs.and_then(|v| v.first()).map(Track::credits).unwrap_or_default();
        match all.first_mut() {
            Some(c) => c.1 = it.artist_id.clone().or(c.1.take()),
            None => all.push((it.sub().to_string(), it.artist_id.clone())),
        }
        all
    }

    /// The rows `target`'s menu offers, the songs an item would play (`None` while its page is loading) and whether it is saved.
    /// `None` when a queue entry is gone.
    fn menu_items(&mut self, ctx: &Context, target: &Target) -> Option<(Vec<Item<'static>>, Option<Vec<Track>>, Option<bool>)> {
        let mut items = vec![];
        // Songs an album/playlist/artist item would play; `None` while its page is still loading.
        let mut songs: Option<Vec<Track>> = None;
        let mut saved = None;
        // Any source with a radio can stand in for one without.
        let radio = (!self.sources.with_cap("radio").is_empty()).then_some(Item::Action(RADIO, "Go to radio", Some(icon!("radio"))));
        match target {
            Target::VizStyle => {
                let n = if crate::viz_pm::available() { crate::viz::STYLES.len() } else { crate::viz::STYLES.len() - 1 };
                items.push(Item::Heading("Visualizer"));
                items.extend((1..n).map(|i| Item::Check(VIZ_BASE + i, crate::viz::STYLES[i], self.opts.viz_style as usize == i)));
            }
            Target::Sort(id) => {
                let cur = ctx.data(|d| d.get_temp::<Option<(usize, bool)>>(*id)).flatten().map_or(0, |s| s.0);
                items.extend(crate::page::SORTS.iter().enumerate().map(|(i, l)| Item::Check(SORT_BASE + i, l, i == cur)));
            }
            Target::Track(tr) | Target::PlTrack(tr, _) => {
                let local = tr.source == crate::local::SOURCE;
                let mut quick = vec![(PLAY, icon!("mplay"), "Play"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue")];
                if !local && !crate::downloads::busy(tr) {
                    quick.push(if crate::downloads::has(tr) { (DOWNLOAD, icon!("mtrash"), "Remove") } else { (DOWNLOAD, icon!("imp"), "Download") });
                }
                items.extend([Item::Quick(quick), Item::Divider]);
                if !local {
                    items.extend(radio);
                    if crate::downloads::busy(tr) {
                        items.push(Item::Heading("Downloading…"));
                    }
                }
                if self.can_file(std::slice::from_ref(tr)) {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                }
                if matches!(target, Target::PlTrack(..)) {
                    items.push(Item::Action(REMOVE_PL, "Remove from this playlist", Some(icon!("mtrash"))));
                }
                items.push(Item::Divider);
                if !local {
                    items.push(open_item(tr));
                }
                items.extend(self.artist_items(ctx, self.song_credits(ctx, tr)));
            }
            Target::Item(it) => {
                if let Some((kind, _)) = crate::live::target(it) {
                    songs = match &*self.data.detail(ctx, kind, &it.id).lock() {
                        State::Ready(d) => Some(d.songs()),
                        _ => None,
                    };
                }
                match &songs {
                    Some(v) if !v.is_empty() => {
                        items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play"), (SHUFFLE, icon!("shuf"), "Shuffle"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue")]), Item::Divider]);
                        if matches!(it.r#type.as_str(), "album" | "playlist" | "spotify") {
                            items.extend(download_all_item(v));
                        }
                    }
                    Some(_) => {}
                    None => items.push(Item::Heading("Loading songs…")),
                }
                if data::is_radio(&it.id) {
                    let can = songs.as_ref().is_some_and(|v| self.radio_target(v).is_some());
                    items.push(if can { Item::Action(RADIO_SAVE, "Save playlist", Some(icon!("msave"))) } else { Item::Heading("Sign in to a service to save") });
                    items.push(Item::Action(RADIO_REFRESH, "Refresh", Some(icon!("refresh"))));
                } else if matches!(it.r#type.as_str(), "album" | "artist" | "playlist") {
                    items.extend(radio);
                }
                items.extend([Item::Divider, Item::Action(OPEN, match it.r#type.as_str() { "artist" => "Go to artist", "album" => "Go to album", _ => "Open playlist" }, Some(icon!("mopen")))]);
                if it.r#type == "album" {
                    items.extend(self.artist_items(ctx, Self::album_credits(it, songs.as_deref())));
                }
                if matches!(it.r#type.as_str(), "album" | "playlist") {
                    let lib = if it.r#type == "album" { 2 } else { 1 };
                    let in_lib = self.lib_items.iter().any(|i| i.kind == lib && i.id == it.id);
                    let on = it.saved.unwrap_or(in_lib);
                    saved = Some(on);
                    if in_lib && lib == 1 {
                        items.push(Item::Action(PIN, if self.is_pinned(&it.id) { "Unpin" } else { "Pin to top" }, Some(icon!("pin"))));
                    }
                    if it.editable {
                        items.push(Item::Action(RENAME, "Rename…", Some(icon!("mnote"))));
                        items.extend([Item::Divider, Item::Action(DELETE, "Delete playlist", Some(icon!("mtrash")))]);
                    } else if it.savable && !it.mine {
                        let label = if it.saved.is_some() {
                            if on { "Remove from favorites" } else { "Add to favorites" }
                        } else if on {
                            "Remove from library"
                        } else {
                            "Save to library"
                        };
                        items.push(Item::Action(SAVE, label, Some(if on { icon!("munsave") } else { icon!("msave") })));
                    }
                }
            }
            Target::Tracks(ts, pid) => {
                items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play"), (NEXT, icon!("mnext"), "Play next"), (QUEUE, icon!("que"), "Queue"), (COPY, icon!("mlink"), "Copy")]), Item::Divider]);
                items.extend(download_all_item(ts));
                if self.can_file(ts) {
                    items.extend([Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))), Item::Action(NEWPL, "New playlist…", Some(icon!("pl")))]);
                }
                if pid.is_some() {
                    items.extend([Item::Divider, Item::Action(REMOVE_PL, "Remove from this playlist", Some(icon!("mtrash")))]);
                }
            }
            Target::Queue(i) => {
                let mut tr = self.pl.track_at(*i)?;
                if tr.artist_id.is_none() && matches!(tr.source.as_str(), "yt" | "youtube") && !tr.id.is_empty() {
                    if let Some(info) = self.data.song_info(ctx, &tr.id).ready() {
                        self.pl.fill_track(&info);
                        tr = self.pl.track_at(*i)?;
                    }
                }
                let cur = self.pl.is_current(&tr);
                if !cur {
                    items.extend([Item::Quick(vec![(PLAY, icon!("mplay"), "Play now"), (NEXT, icon!("mnext"), "Play next"), (REMOVE, icon!("x"), "Remove")]), Item::Divider]);
                }
                items.extend(radio);
                if self.can_file(std::slice::from_ref(&tr)) {
                    items.push(Item::Action(ADD, "Add to playlist…", Some(icon!("pl"))));
                }
                items.push(Item::Divider);
                items.push(open_item(&tr));
                items.extend(self.artist_items(ctx, self.song_credits(ctx, &tr)));
            }
        }
        if let Target::Item(it) = target {
            if self.can_image(it) {
                items.push(Item::Action(COVER, "Change image…", Some(icon!("mopen"))));
            }
        }
        let link_src: Option<String> = match target {
            Target::Track(t) | Target::PlTrack(t, _) => Some(t.source.clone()),
            Target::Item(i) => i.source.clone(),
            Target::Queue(i) => self.pl.track_at(*i).map(|t| t.source),
            Target::Tracks(..) | Target::VizStyle | Target::Sort(_) => None,
        };
        if !matches!(target, Target::VizStyle | Target::Sort(_)) && linkable(link_src.as_deref()) && !matches!(target, Target::Item(i) if data::is_radio(&i.id)) {
            items.extend([Item::Divider, Item::Action(LINK, "Copy link", Some(icon!("mlink")))]);
        }
        let mut sep = true;
        items.retain(|i| !(std::mem::replace(&mut sep, matches!(i, Item::Divider)) && matches!(i, Item::Divider)));
        if sep {
            items.pop();
        }
        Some((items, songs, saved))
    }

    /// Runs `pick` (a row of `menu_items`) on `target`; `at` is where a follow-up popup opens.
    fn run_pick(&mut self, ctx: &Context, at: egui::Pos2, target: Target, pick: usize, songs: Option<Vec<Track>>, saved: Option<bool>) {
        if (ARTIST_BASE..NEW_BASE).contains(&pick) {
            let all = match &target {
                Target::Track(tr) | Target::PlTrack(tr, _) => self.song_credits(ctx, tr),
                Target::Queue(i) => self.pl.track_at(*i).map(|tr| self.song_credits(ctx, &tr)).unwrap_or_default(),
                Target::Item(it) => Self::album_credits(it, songs.as_deref()),
                Target::Tracks(..) | Target::VizStyle | Target::Sort(_) => vec![],
            };
            if let Some(id) = all.get(pick - ARTIST_BASE).and_then(|c| c.1.as_deref()) {
                self.open_artist(id);
            }
            return;
        }
        match target {
            Target::VizStyle => self.opts.viz_style = (pick - VIZ_BASE) as u8,
            // Picking the current column again turns it around.
            Target::Sort(id) => {
                let col = pick - SORT_BASE;
                ctx.data_mut(|d| {
                    let cur = d.get_temp::<Option<(usize, bool)>>(id).flatten();
                    d.insert_temp(id, (col > 0).then(|| (col, cur.is_none_or(|(c, asc)| c != col || !asc))));
                });
            }
            Target::PlTrack(tr, pid) if pick == REMOVE_PL => self.data.remove_from_playlist(ctx, &pid, &[tr]),
            Target::Tracks(ts, pid) => {
                match pick {
                    PLAY => self.pl.play_tracks(ctx, &ts, 0, false, None),
                    NEXT | QUEUE => {
                        self.pl.enqueue(ctx, &ts, pick == NEXT);
                        self.queued_toast(pick == NEXT, &ts);
                    }
                    DOWNLOAD => crate::downloads::toggle_all(&ts),
                    ADD => self.pl_pick = Some((at, ts)),
                    NEWPL => self.new_playlist(at, ts),
                    COPY => self.copy_tracks(ctx, ts),
                    _ => {
                        if let Some(id) = pid {
                            self.data.remove_from_playlist(ctx, &id, &ts);
                            self.picked.clear();
                        }
                    }
                }
            }
            Target::Track(tr) | Target::PlTrack(tr, _) => match pick {
                ADD => self.pl_pick = Some((at, vec![tr])),
                RADIO => self.song_radio(ctx, &tr),
                DOWNLOAD => toggle_download(tr),
                PLAY => self.pl.play_tracks(ctx, std::slice::from_ref(&tr), 0, false, None),
                NEXT | QUEUE => {
                    self.pl.enqueue(ctx, std::slice::from_ref(&tr), pick == NEXT);
                    self.queued_toast(pick == NEXT, std::slice::from_ref(&tr));
                }
                SONG => self.open_song(tr),
                _ => {
                    ctx.copy_text(track_link(&tr));
                    crate::toast::info("Link copied");
                }
            },
            Target::Item(it) => {
                let v = songs.unwrap_or_default();
                match pick {
                    RADIO => self.item_radio(ctx, &it),
                    RADIO_SAVE => self.save_radio(ctx, &it.id),
                    RADIO_REFRESH => self.data.refresh_radio(ctx, &it.id),
                    DOWNLOAD => crate::downloads::toggle_all(&v),
                    PLAY | SHUFFLE => {
                        self.touch_lib(&it.id);
                        let from = crate::live::target(&it).map(|(kind, _)| crate::data::Origin::new(kind, it.id.clone(), it.title.clone()));
                        self.pl.play_tracks(ctx, &v, 0, pick == SHUFFLE, from);
                    }
                    NEXT | QUEUE => {
                        self.pl.enqueue(ctx, &v, pick == NEXT);
                        self.queued_toast(pick == NEXT, &v);
                    }
                    OPEN => {
                        if let Some((kind, route)) = crate::live::target(&it) {
                            self.open(route, Some((kind, it.id.clone())));
                        }
                    }
                    PIN => {
                        if self.pin_flipped.contains(&it.id) {
                            self.pin_flipped.retain(|id| *id != it.id);
                        } else {
                            self.pin_flipped.push(it.id.clone());
                        }
                    }
                    DELETE => self.confirm_delete(ctx, &it.id),
                    RENAME => self.name_ask = Some(crate::app::NameAsk { rename: Some(it.id.clone()), text: it.title.clone(), ..Default::default() }),
                    COVER => {
                        let kind = match it.r#type.as_str() { "artist" => "artist", "album" => "album", _ => "playlist" };
                        let (data, ctx, id) = (self.data.clone(), ctx.clone(), it.id.clone());
                        std::thread::spawn(move || {
                            let file = rfd::FileDialog::new().set_title("Choose an image").add_filter("Image", &["jpg", "jpeg", "png", "webp"]).pick_file();
                            if let Some(path) = file {
                                data.set_image(&ctx, kind, &id, path);
                            }
                        });
                    }
                    SAVE => {
                        if !it.editable && !it.mine {
                            let kind = if it.r#type == "album" { "albums" } else { "playlists" };
                            self.data.save(ctx, kind, &it.id, !saved.unwrap_or(false));
                        }
                    }
                    _ => {
                        ctx.copy_text(item_link(&it));
                        crate::toast::info("Link copied");
                    }
                }
            }
            Target::Queue(i) => {
                let Some(tr) = self.pl.track_at(i) else { return };
                match pick {
                    ADD => self.pl_pick = Some((at, vec![tr])),
                    PLAY => self.pl.play_index(ctx, i),
                    RADIO => self.song_radio(ctx, &tr),
                    NEXT => self.pl.move_next(i),
                    REMOVE => {
                        self.pl.remove_with_undo(i);
                        crate::toast::info("Removed from queue");
                    }
                    SONG => self.open_song(tr),
                    _ => {
                        ctx.copy_text(track_link(&tr));
                        crate::toast::info("Link copied");
                    }
                }
            }
        }
    }
}
