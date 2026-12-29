//! Local Music: shelves of artists and albums read from the user's folders, an artist page and an album page behind
//! them, and the full song list. Cards are `Item`s of source `local`, so they ride on the shelves and "Show all" wall the
//! rest of the app uses; their id is the artist's name or the album's folder-and-tag key (see `local::Index`).

use crate::app::{App, Route};
use crate::data::{Item, Section, Track};
use crate::gfx::*;
use crate::page::{page_x, Look};
use eframe::egui::{self, pos2, vec2, Align2, Rect, ScrollArea};

impl App {
    pub fn local_page(&mut self, ui: &mut egui::Ui, card: Rect) {
        match self.sel.clone() {
            Some(("local-artist", id)) => self.local_group(ui, card, "a", &id),
            Some(("local-album", id)) => self.local_group(ui, card, "b", &id),
            Some(("local-songs", _)) => {
                let songs = crate::local::list();
                let sub = format!("{} song{} in your folders", songs.len(), if songs.len() == 1 { "" } else { "s" });
                self.songs_page(ui, card, "local", "Songs", &sub, &songs, "No music found in your folders.");
            }
            _ => self.local_overview(ui, card),
        }
    }

    /// An artist's page (songs with covers, their albums as a shelf beneath) or an album's (numbered songs).
    fn local_group(&mut self, ui: &mut egui::Ui, card: Rect, kind: &str, id: &str) {
        let ix = crate::local::index();
        let Some(songs) = ix.songs(kind, id) else {
            return self.note(ui, card, card.min.y + 40., "That is no longer in your folders.");
        };
        let cover = songs.iter().find_map(|t| t.thumbnail.clone());
        let off = if kind == "a" {
            let ids: Vec<String> = songs.iter().filter_map(|t| crate::local::album_id(t)).collect();
            let items: Vec<Item> = ix.albums.iter().filter(|a| ids.contains(&a.id)).cloned().collect();
            let own = [Section { title: "Albums".into(), source: None, items }];
            self.tracks_table(ui, card, &songs, Some(("", if own[0].items.is_empty() { &[] } else { &own }, "")))
        } else {
            self.tracks_table(ui, card, &songs, None)
        };
        let secs: u32 = songs.iter().filter_map(|t| t.duration_sec).sum();
        let n = songs.len();
        let mut sub = format!("{n} song{}", if n == 1 { "" } else { "s" });
        match secs {
            0 => {}
            s if s >= 3600 => sub += &format!(", {} hr {} min", s / 3600, s % 3600 / 60),
            s => sub += &format!(", {} min", (s / 60).max(1)),
        }
        if kind == "a" {
            let albums = ix.albums.iter().filter(|a| songs.iter().any(|t| crate::local::album_id(t).as_deref() == Some(a.id.as_str()))).count();
            if albums > 0 {
                sub = format!("{albums} album{} · {sub}", if albums == 1 { "" } else { "s" });
            }
            self.hero(ui, card, true, "Artist", id, &[], &sub, cover.as_deref(), &songs, None, off);
        } else {
            let album = ix.albums.iter().find(|a| a.id == id);
            let title = album.map_or("Album", |a| a.title.as_str());
            let by = album.and_then(|a| a.subtitle.as_deref());
            let by: Vec<_> = by.map(|b| (b.to_string(), None)).into_iter().collect();
            self.hero(ui, card, false, "Album", title, &by, &sub, cover.as_deref(), &songs, None, off);
        }
    }

    fn local_overview(&mut self, ui: &mut egui::Ui, card: Rect) {
        let t = self.t;
        let p = ui.painter().clone();
        #[cfg(target_os = "android")]
        if !self.opts.local_dirs.is_empty() {
            static ASKED: std::sync::Once = std::sync::Once::new();
            ASKED.call_once(|| {
                std::thread::spawn(|| {
                    if crate::android::ask_audio() {
                        crate::local::rescan();
                    }
                });
            });
        }
        let songs = crate::local::list();
        let ix = crate::local::index();
        let sub = match (crate::local::scanning(), songs.len()) {
            (true, _) => "Looking for music…".to_string(),
            (_, n) => format!("{n} song{} · {} album{} · {} artist{}", if n == 1 { "" } else { "s" }, ix.albums.len(), if ix.albums.len() == 1 { "" } else { "s" }, ix.artists.len(), if ix.artists.len() == 1 { "" } else { "s" }),
        };
        let inset = self.page_top_inset();
        let y0 = card.min.y + inset;
        trunc(&p, pos2(card.min.x + page_x(), y0 + 38.), card.width() - 2. * page_x(), "Local Music", font_w(26., Weight::Bold), t.tx);
        trunc(&p, pos2(card.min.x + page_x(), y0 + 66.), card.width() - 2. * page_x(), &sub, font(13.), t.tm);
        if songs.is_empty() {
            let empty = if self.opts.local_dirs.is_empty() { "No local music folders yet. Add one under Settings › Storage." } else if crate::local::scanning() { "" } else { "No music found in your folders." };
            return self.note(ui, card, y0 + 90., empty);
        }
        let (l, w) = (card.min.x + page_x() - 8., card.width() - 2. * page_x() + 16.);
        let area = Rect::from_min_max(pos2(card.min.x, y0 + 90.), card.max);
        let mut lui = App::region(ui, area);
        let out = ScrollArea::vertical().id_salt("local-overview").auto_shrink(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.carousel(ui, (l, w, area.width()), "Artists", ix.artists.iter(), 0, true);
            self.carousel(ui, (l, w, area.width()), "Albums", ix.albums.iter(), 1, true);

            // Songs: the first few as rows, the rest behind "Show all".
            let (_, hd) = ui.allocate_space(vec2(area.width(), 44.));
            let cy = hd.center().y + 6.;
            let p = ui.painter().clone();
            trunc(&p, pos2(l + 8., cy), w - 100., "Songs", font_w(17., Weight::Bold), t.tx);
            let f = font_w(13., Weight::Semi);
            let bw = text_w(&p, "Show all", f.clone()) + 16.;
            let b = Rect::from_center_size(pos2(l + w - 8. - bw / 2., cy), vec2(bw, 28.));
            let r = press(ui, "local-songs-all", b);
            p.text(b.center(), Align2::CENTER_CENTER, "Show all", f, if r.hovered() { t.tx } else { t.tm });
            if r.clicked() {
                self.open(Route::Local, Some(("local-songs", String::new())));
            }
            let look = Look { cover_w: self.cover_px(), open: false, album: true };
            let (tl, tr) = (card.min.x + page_x() - 10., card.max.x - page_x() + 10.);
            let acts = self.track_rows(ui, "local-songs", &songs, 0..songs.len().min(6), (tl, tr), self.cover_row_h(), look);
            ui.add_space(crate::gfx::MINI_GUTTER);
            acts
        });
        scroll_fades(&lui, &out, self.page_bg());
        self.apply_acts(ui, &songs, out.inner, Look { cover_w: self.cover_px(), open: false, album: true });
    }
}

impl crate::local::Index {
    /// Plays an artist's or an album's songs from the start; the card's play button.
    pub fn play_all(&self, ctx: &egui::Context, pl: &mut crate::player::Player, it: &Item) {
        let kind = if it.r#type == "artist" { "a" } else { "b" };
        if let Some(songs) = self.songs(kind, &it.id) {
            let v: &[Track] = &songs;
            let page = if kind == "a" { "local-artist" } else { "local-album" };
            pl.play_tracks(ctx, v, 0, false, Some(crate::data::Origin::new(page, it.id.clone(), it.title.clone())));
        }
    }
}
