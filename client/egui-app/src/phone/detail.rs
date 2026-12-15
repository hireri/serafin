//! Phone album, playlist and artist pages and the "Show all" shelf page. The data and rules are the desktop's
//! (`App::detail_head`, `detail_playable`, `Data::detail`); only the layout differs: a centred header, a row of
//! actions, swipe-to-queue song rows and the page's shelves.

use super::home::{dev_scroll, visible_rows, BOTTOM, PAD, TOP};
use super::liquid::{self, MaterialKind, PressEffect};
use crate::app::{App, Route};
use crate::data::{Detail, Item, Section, State, Track};
use crate::gfx::*;
use crate::menu::Target;
use eframe::egui::{self, pos2, vec2, Align2, Rect, ScrollArea, Sense, Ui};

const ROW: f32 = 60.;
const BAR_H: f32 = TOP;
const HERO_H: f32 = 308.;

impl App {
    /// The round back button, an optional title, and an optional overflow (`...`) button, in the row under the top bar.
    fn back_row(&mut self, ui: &mut Ui, rect: Rect, title: Option<&str>, more: Option<Target>) {
        let t = self.t;
        let (_, r) = ui.allocate_space(vec2(rect.width(), TOP + 52.));
        let c = pos2(rect.min.x + 8. + 22., r.max.y - 26.);
        let hit = liquid::icon_button(ui, &t, "detail-back", Rect::from_center_size(c, vec2(44., 44.)), icon!("back"), 24., MaterialKind::Regular, None, t.tx);
        if let Some(title) = title {
            let right = if more.is_some() { 60. } else { PAD };
            trunc(ui.painter(), pos2(c.x + 34., c.y), rect.max.x - right - c.x - 34., title, font_w(20., Weight::Bold), t.tx);
        }
        if let Some(target) = more {
            let mc = pos2(rect.max.x - 8. - 22., r.max.y - 26.);
            let mhit = liquid::icon_button(ui, &t, "detail-more", Rect::from_center_size(mc, vec2(44., 44.)), icon!("more"), 24., MaterialKind::Regular, None, t.tx);
            if mhit.clicked() {
                self.ctx_menu = Some((pos2(mc.x, r.max.y), target));
            }
        }
        if hit.clicked() {
            self.back();
        }
    }

    /// A round 48px action button; true when tapped.
    fn round_btn(&self, ui: &Ui, key: &str, c: egui::Pos2, ic: &'static str, on: bool) -> bool {
        let t = self.t;
        liquid::icon_button(
            ui,
            &t,
            ("detail-btn", key),
            Rect::from_center_size(c, vec2(48., 48.)),
            ic,
            24.,
            MaterialKind::Regular,
            on.then_some(t.axc),
            if on { t.ax } else { t.tx },
        )
        .clicked()
    }

    /// Plain pinned back bar shown on error or empty states.
    fn pinned_back_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let hdr = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        ui.painter().rect_filled(hdr.with_min_y(status_top), 0., t.s0);
        let c = pos2(rect.min.x + 8. + 22., rect.min.y + BAR_H / 2.);
        let hit = liquid::icon_button(ui, &t, "detail-back", Rect::from_center_size(c, vec2(44., 44.)), icon!("back"), 24., MaterialKind::Regular, None, t.tx);
        if hit.clicked() {
            self.back();
        }
    }

    /// Album, playlist or artist `id` of `kind` ("albums", "playlists", "artists", "spotify").
    pub(crate) fn phone_detail(&mut self, ui: &mut Ui, rect: Rect, kind: &'static str, id: &str) {
        let d = self.data.detail(ui.ctx(), kind, id);
        // Cloned out so no lock is held while drawing: rows read the Liked songs page, which may be this very one.
        let state = match &*d.lock() {
            State::Ready(p) => Ok(p.clone()),
            State::Failed(e) => Err(Some(e.clone())),
            _ => Err(None),
        };
        let loaded = state.as_ref().ok().map(|p| {
            let h = self.detail_head(kind, id, p);
            let own = Self::detail_playable(ui.ctx(), kind, id, p);
            (p, h, own)
        });
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let peek = self.peek.clone().filter(|i| i.id == id);
        let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let scroll_rect = rect.with_min_y(status_top);
        let po = area.show_viewport(&mut App::region(ui, scroll_rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            match &loaded {
                Some((p, h, own)) => {
                    let playable = own.as_deref().map_or(&p.tracks[..], Vec::as_slice);
                    let by = h.by.as_ref().map(|(a, b)| (a.as_str(), b.as_deref()));
                    let banner = (kind == "artists" && self.opts.artist_banner).then(|| p.item.banner.as_deref()).flatten();
                    let one = if p.item.r#type == "playlist" { p.item.id.as_str() } else { "" };
                    self.detail_hero(ui, rect, status_h, h.round, &p.item.title, p.item.thumbnail.as_deref(), banner, &h.sub, by, p.item.author_avatar.as_deref(), one, false);
                    self.detail_body(ui, rect, vp, kind, id, p, h, playable);
                }
                None => match &state {
                    Err(Some(e)) => {
                        ui.add_space(status_h + BAR_H);
                        let (_, r) = ui.allocate_space(vec2(rect.width(), 80.));
                        trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, e, font(13.), self.t.tf);
                    }
                    _ => {
                        let (title, cover) = peek.as_ref().map_or(("", None), |i| (i.title.as_str(), i.thumbnail.as_deref().filter(|_| !(kind == "artists" && id.starts_with("UC")))));
                        self.detail_hero(ui, rect, status_h, kind == "artists", title, cover, None, "", None, None, "", true);
                    }
                },
            }
            ui.add_space(BOTTOM);
        });
        let off = po.state.clamped_offset().y;
        super::scroll::post(ui.ctx(), pend, &po);
        match &loaded {
            Some((p, h, own)) => {
                let playable = own.as_deref().map_or(&p.tracks[..], Vec::as_slice);
                let one = if p.item.r#type == "playlist" { p.item.id.as_str() } else { "" };
                self.detail_bar(ui, rect, off, h.round, &p.item.title, p.item.thumbnail.as_deref(), one, false, Some(Target::Item(p.item.clone())), playable);
            }
            None => match &state {
                Err(Some(_)) => self.pinned_back_bar(ui, rect),
                _ => self.detail_bar(ui, rect, 0., kind == "artists", "", None, "", true, None, &[]),
            },
        }
    }

    /// A song or video with no album, shown like a one-track album page.
    pub(crate) fn phone_single(&mut self, ui: &mut Ui, rect: Rect, id: &str) {
        let Some(track) = self.song.clone() else {
            let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
            let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
            let po = area.show_viewport(&mut App::region(ui, rect), |ui, _| {
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                ui.add_space(BAR_H);
                let (_, r) = ui.allocate_space(vec2(rect.width(), 80.));
                trunc(ui.painter(), pos2(rect.min.x + PAD, r.center().y), rect.width() - 2. * PAD, "Pick a song", font(13.), self.t.tf);
                ui.add_space(BOTTOM);
            });
            super::scroll::post(ui.ctx(), pend, &po);
            self.pinned_back_bar(ui, rect);
            return;
        };
        let mut artist_id = track.artist_id.clone();
        let mut loading = false;
        // Feed items rarely say which album they are on; look it up and, if there is one, show that album instead.
        if matches!(track.source.as_str(), "yt" | "youtube") && !track.id.is_empty() {
            let info = self.data.song_info(ui.ctx(), &track.id);
            let g = info.lock();
            match &*g {
                State::Ready(t) if t.album_id.is_some() => {
                    self.sel = Some(("albums", t.album_id.clone().unwrap_or_default()));
                    self.song = None;
                    ui.ctx().request_repaint();
                    return;
                }
                State::Ready(t) => {
                    if artist_id.is_none() {
                        artist_id = t.artist_id.clone();
                    }
                }
                State::Failed(_) => {}
                _ => loading = true,
            }
        }
        let one = std::slice::from_ref(&track);
        let by = Some(track.artists.first().map_or((crate::data::UNKNOWN_ARTIST, None), |n| (n.as_str(), artist_id.as_deref())));
        let sub = if loading { String::new() } else { crate::live::summary(one) };
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-detail", id)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, ("phone-detail", id), area, false, false);
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let scroll_rect = rect.with_min_y(status_top);
        let po = area.show_viewport(&mut App::region(ui, scroll_rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            if loading {
                self.detail_hero(ui, rect, status_h, false, &track.title, track.thumbnail.as_deref(), None, "", None, None, "", true);
            } else {
                self.detail_hero(ui, rect, status_h, false, &track.title, track.thumbnail.as_deref(), None, &sub, by, None, "", false);
                self.detail_actions(ui, rect, one, None, None);
                ui.add_space(12.);
                self.track_block(ui, rect, vp, one, "tracks", Some(by.map_or("", |b| b.0)));
            }
            ui.add_space(BOTTOM);
        });
        let off = po.state.clamped_offset().y;
        super::scroll::post(ui.ctx(), pend, &po);
        if loading {
            self.detail_bar(ui, rect, 0., false, &track.title, track.thumbnail.as_deref(), "", true, None, &[]);
        } else {
            self.detail_bar(ui, rect, off, false, &track.title, track.thumbnail.as_deref(), "", false, Some(Target::Track(track.clone())), one);
        }
    }

    /// Scrollable hero block (wash/banner, cover art, title, artist, subtitle), drawn inside the page's `ScrollArea`.
    #[allow(clippy::too_many_arguments)]
    fn detail_hero(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        status_h: f32,
        round: bool,
        title: &str,
        cover: Option<&str>,
        banner: Option<&str>,
        sub: &str,
        by: Option<(&str, Option<&str>)>,
        author_avatar: Option<&str>,
        one: &str,
        bones: bool,
    ) {
        let t = self.t;
        let (_, hero_full) = ui.allocate_space(vec2(rect.width(), status_h + HERO_H));
        if hero_full.max.y <= rect.min.y - status_h {
            return;
        }
        let y0 = hero_full.min.y + status_h;
        let badge = if one.is_empty() { None } else { crate::live::list_badge(one) };
        let below_bar = Rect::from_min_max(pos2(rect.min.x, rect.min.y + BAR_H), rect.max);

        ui.painter().rect_filled(hero_full, 0., t.s0);
        if let Some(url) = banner.filter(|_| self.opts.artist_banner) {
            paint_cover(ui, url, hero_full, rad(0.), egui::Color32::WHITE);
            fade_down(ui.painter(), hero_full, t.s0);
        } else if self.opts.tint {
            let wash_tex = self.g.wash(ui.ctx(), &t, cover);
            egui::Image::new(sized(wash_tex, 1.)).fit_to_exact_size(hero_full.size()).paint_at(ui, hero_full);
            fade_down(ui.painter(), hero_full, t.s0);
        }

        // Cover artwork.
        let side = 184.;
        let wide = cover.filter(|_| !round).and_then(|u| wide_aspect(ui.ctx(), u, vec2(side, side))).filter(|a| *a > 1.3);
        let (art_w, art_h) = match wide {
            Some(a) => {
                let w = (side * a).min(rect.width() - 2. * PAD);
                (w, w / a)
            }
            None => (side, side),
        };
        let art = Rect::from_min_size(
            pos2(rect.center().x - art_w / 2., y0 + 38. + (side - art_h) / 2.),
            vec2(art_w, art_h),
        );
        let ar = if round { side / 2. } else { 16. };

        // While the picture is enlarged it has left its slot; the viewer flies back to wherever the slot is now.
        if let Some(v) = self.viewer.as_mut().filter(|v| Some(v.url.as_str()) == cover) {
            (v.from, v.radius) = (art, ar);
        } else {
            let from = self.origin.as_ref().and_then(|o| o.url.clone()).filter(|u| badge.is_none() && Some(u.as_str()) != cover);
            let over = from.as_ref().and(cover).map(|u| {
                let loaded = cover_texture(ui.ctx(), u, art.size()).is_some();
                (u.to_owned(), ui.ctx().animate_bool_with_time(egui::Id::NULL.with(("hero-fade", u)), loaded, 0.2))
            });
            super::morph::hero(ui, art, rad(ar), over.clone(), || {
                shadow(ui.painter(), art, ar, 8, 24, 80);
                match &from {
                    Some(u) => {
                        self.thumb(ui, Some(u), art, ar);
                        if let Some((u, alpha)) = &over {
                            paint_cover(ui, u, art, rad(ar), egui::Color32::WHITE.gamma_multiply(*alpha));
                        }
                    }
                    None => self.thumb_l(ui, cover, art, ar, false, badge),
                }
            });
        }
        if !bones {
            let art_hit = art.intersect(below_bar);
            if art_hit.is_positive() {
                if let Some(u) = cover.filter(|u| badge.is_none() && cover_aspect(ui.ctx(), u, art.size()).is_some()) {
                    if press(ui, "detail-art", art_hit).clicked() {
                        self.open_viewer(ui.ctx(), u, title, art, ar);
                    }
                }
            }
        }

        // Title & metadata (or loading skeleton).
        let cx = rect.center().x;
        let w = rect.width() - 2. * PAD;
        if bones {
            let mut y = y0 + 38. + side + 16.;
            for (bw, bh) in [(w * 0.6, 22.), (w * 0.35, 14.)] {
                ui.painter().rect_filled(Rect::from_center_size(pos2(cx, y + bh / 2.), vec2(bw, bh)), rad(bh / 2.), t.s2);
                y += bh + 14.;
            }
        } else {
            let title_y = y0 + 38. + side + 24.;
            let title_font = font_w(24., Weight::Bold);
            let tw = text_w(ui.painter(), title, title_font.clone()).min(w);
            trunc(ui.painter(), pos2(cx - tw / 2., title_y), w, title, title_font, t.tx);

            let mut my = title_y + 24.;
            if let Some((name, aid)) = by {
                let f = font_w(15., Weight::Semi);
                let av_gap = 27.;
                let max_nw = (w - av_gap).max(40.);
                let nw = text_w(ui.painter(), name, f.clone()).min(max_nw);
                let total_w = av_gap + nw;
                let start_x = cx - total_w / 2.;
                let pic = author_avatar
                    .map(str::to_owned)
                    .or_else(|| self.data.detail(ui.ctx(), "artists", aid?).ready().and_then(|d| d.item.thumbnail.clone()));
                self.avatar(ui, pic.as_deref(), pos2(start_x + 10., my), 10., Some(name));
                trunc(ui.painter(), pos2(start_x + av_gap, my), max_nw, name, f, t.tx);
                if let Some(id) = aid {
                    let b = Rect::from_center_size(pos2(cx, my), vec2(total_w + 8., 28.)).intersect(below_bar);
                    if b.is_positive() && ui.interact(b, ui.scope_id().with("detail-by"), Sense::click()).clicked() {
                        self.open_artist(id);
                    }
                }
                my += 21.;
            }
            if !sub.is_empty() {
                let sw = text_w(ui.painter(), sub, font(13.)).min(w);
                trunc(ui.painter(), pos2(cx - sw / 2., my), w, sub, font(13.), t.tm);
            }
        }
    }

    /// Pinned top bar (Back, More) plus the solid sticky strip (mini cover, title, Play) that fades in as one unit once scrolled past the hero.
    #[allow(clippy::too_many_arguments)]
    fn detail_bar(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        off: f32,
        round: bool,
        title: &str,
        cover: Option<&str>,
        one: &str,
        bones: bool,
        more: Option<Target>,
        playable: &[Track],
    ) {
        let t = self.t;
        let status_top = super::layout::screen(ui.ctx()).min.y;
        let status_h = (rect.min.y - status_top).max(0.);
        let ease = |x: f32| bezier(0.22, 1., 0.36, 1., x);
        let dur = if reduced_motion() { 0. } else { 0.22 };
        let bar_k = if bones { 0. } else { tween(ui.ctx(), ui.scope_id().with("phone-bar"), if off > HERO_H - BAR_H { 1. } else { 0. }, dur, ease) };
        let bar_rect = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        let bar_cy = rect.min.y + BAR_H / 2.;
        let badge = if one.is_empty() { None } else { crate::live::list_badge(one) };
        let has_play = !bones && !playable.is_empty();
        let btn_s = if crate::glass::liquid_on() { 40. } else { 44. };
        let btn_edge = if crate::glass::liquid_on() { 12. } else { 8. };
        let play_s = if crate::glass::liquid_on() { 40. } else { 32. };
        let btn_gap = if crate::glass::liquid_on() { 10. } else { 6. };
        let right_base = if more.is_some() { btn_edge + btn_s + btn_gap } else { PAD };

        if status_h > 0. && bar_k < 0.99 {
            let scrim = Rect::from_min_max(pos2(rect.min.x, status_top), pos2(rect.max.x, rect.min.y + 12.));
            fade_up(ui.painter(), scrim, t.s0.gamma_multiply(0.55 * (1. - bar_k)));
        }

        if bar_k > 0.01 {
            let [r, g, b, _] = t.s0.to_srgba_unmultiplied();
            ui.painter().rect_filled(bar_rect.with_min_y(status_top), 0., egui::Color32::from_rgba_unmultiplied(r, g, b, (255. * bar_k).round() as u8));
            ui.painter().hline(bar_rect.x_range(), bar_rect.max.y, egui::Stroke::new(1., t.edge().gamma_multiply(bar_k)));

            let dy = -5. * (1. - bar_k);
            let mut bui = ui.new_child(egui::UiBuilder::new().id_salt("phone-bar-content").max_rect(bar_rect));
            bui.set_clip_rect(bar_rect.expand2(vec2(0., 8.)).intersect(ui.clip_rect()));
            bui.set_opacity(bar_k);

            let mini_x = rect.min.x + btn_edge + btn_s + btn_gap;
            let mini = Rect::from_min_size(pos2(mini_x, bar_cy - 16. + dy), vec2(32., 32.));
            let mr = if round { 16. } else { 6. };
            if bar_k > 0.5 {
                let over = self
                    .origin
                    .as_ref()
                    .and_then(|o| o.url.as_deref())
                    .filter(|u| badge.is_none() && Some(*u) != cover)
                    .and(cover)
                    .map(|u| (u.to_owned(), 1.));
                super::morph::hero(&bui, mini, rad(mr), over, || {
                    self.thumb_l(&bui, cover, mini, mr, false, badge);
                });
            } else {
                self.thumb_l(&bui, cover, mini, mr, false, badge);
            }

            let tx = mini.max.x + 10.;
            let right_pad = right_base + if has_play { play_s + 12. } else { 0. };
            let max_w = (rect.max.x - right_pad - tx).max(40.);
            trunc(bui.painter(), pos2(tx, bar_cy + dy), max_w, title, font_w(16., Weight::Bold), t.tx);

            if has_play {
                let pc = pos2(rect.max.x - right_base - play_s * 0.5, bar_cy + dy);
                let pr = Rect::from_center_size(pc, vec2(play_s, play_s));
                let play_ic = if crate::glass::liquid_on() { 20. } else { 17. };
                if bar_k > 0.5 {
                    if liquid::icon_button(&bui, &t, "detail-compact-play", pr, icon!("play"), play_ic, MaterialKind::Regular, Some(t.ax), t.s0).clicked() {
                        self.touch_page();
                        self.pl.play_tracks(ui.ctx(), playable, 0, false);
                    }
                } else {
                    let corner = crate::glass::capsule((pr.width(), pr.height()));
                    liquid::surface(bui.painter(), &t, pr, corner, play_s * 0.5, MaterialKind::Regular, bar_k, None, Some((t.ax.gamma_multiply(0.86), 0.0)));
                    icon(&bui, icon!("play"), pc, play_ic, t.s0);
                }
            }
        }

        // Pinned Back and More buttons.
        let btn_kind = if bar_k < 0.5 { MaterialKind::Clear } else { MaterialKind::Regular };
        let back_c = pos2(rect.min.x + btn_edge + btn_s * 0.5, bar_cy);
        let back_hit = liquid::icon_button(ui, &t, "detail-back", Rect::from_center_size(back_c, vec2(btn_s, btn_s)), icon!("back"), 22., btn_kind, None, t.tx);
        if back_hit.clicked() {
            self.back();
        }

        if let Some(target) = more {
            let mc = pos2(rect.max.x - btn_edge - btn_s * 0.5, bar_cy);
            let mhit = liquid::icon_button(ui, &t, "detail-more", Rect::from_center_size(mc, vec2(btn_s, btn_s)), icon!("more"), 22., btn_kind, None, t.tx);
            if mhit.clicked() {
                self.ctx_menu = Some((pos2(mc.x, rect.min.y + BAR_H), target));
            }
        }
    }

    /// Actions row: Shuffle, Play pill in the middle, and Favorite (or Discography for artists), lined up with the songs below.
    fn detail_actions(&mut self, ui: &mut Ui, rect: Rect, playable: &[Track], save: Option<(&'static str, &str, bool)>, discography: Option<&str>) {
        let t = self.t;
        ui.add_space(6.);
        let (_, r) = ui.allocate_space(vec2(rect.width(), 48.));
        let has_right = save.is_some() || discography.is_some();
        let rounds = 1 + has_right as usize;
        let play_w = rect.width() - 2. * PAD - rounds as f32 * 56.;
        let mut x = rect.min.x + PAD;
        if self.round_btn(ui, "shuffle", pos2(x + 24., r.center().y), icon!("shuf"), false) {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), playable, 0, true);
        }
        x += 56.;
        let play = Rect::from_min_size(pos2(x, r.min.y), vec2(play_w, 48.));
        let hit = ui.interact(play, ui.scope_id().with("detail-play"), Sense::click());
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let pe = PressEffect::update(ui, &hit, 1.0);
        let body = pe.rect;
        let corner = crate::glass::capsule((body.width(), body.height()));
        let radius = body.width().min(body.height()) * 0.5;
        liquid::surface(ui.painter(), &t, body, corner, radius, MaterialKind::Regular, 1.0, Some(&pe), Some((t.ax, 0.88)));
        let label = font_w(16. * pe.scale, Weight::Semi);
        let icon_s = 20. * pe.scale;
        let gap = 8. * pe.scale;
        let lead = icon_s + gap + text_w(ui.painter(), "Play", label.clone());
        let left_x = body.center().x - lead * 0.5;
        icon_scaled(ui, icon!("play"), pos2(left_x + icon_s * 0.5, body.center().y), 20., pe.scale, t.on_ax);
        ui.painter().text(pos2(left_x + icon_s + gap, body.center().y), Align2::LEFT_CENTER, "Play", label, t.on_ax);
        if hit.clicked() {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), playable, 0, false);
        }
        x += play_w + 8.;
        if let Some((k, sid, on)) = save {
            if self.round_btn(ui, "save", pos2(x + 24., r.center().y), if on { icon!("starf") } else { icon!("star") }, on) {
                self.data.save(ui.ctx(), k, sid, !on);
            }
        } else if let Some(id) = discography {
            if self.round_btn(ui, "discography", pos2(x + 24., r.center().y), icon!("alb"), false) {
                self.open(Route::Discography, Some(("discography", id.to_string())));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn detail_body(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, kind: &'static str, id: &str, p: &std::sync::Arc<Detail>, h: &crate::live::Head, playable: &[Track]) {
        let t = self.t;
        let by = h.by.as_ref().map(|(a, b)| (a.as_str(), b.as_deref()));
        self.pl_ctx = (kind == "playlists" && p.item.editable).then(|| id.to_string());
        let save = h.save.as_ref().map(|(k, sid, on)| (*k, sid.as_str(), *on));
        self.detail_actions(ui, rect, playable, save, (kind == "artists").then_some(id));
        // Page-specific actions not in the overflow menu
        if kind == "spotify" {
            ui.add_space(12.);
            let (_, cr) = ui.allocate_space(vec2(rect.width(), super::home::CHIP_H));
            let hit = self.chip_row(ui, "detail-chips", rect, cr.min.y, &["Export"], usize::MAX);
            if hit == 0 {
                self.data.export_spotify(ui.ctx(), &p.item.title, &p.tracks);
            }
        }
        ui.add_space(12.);
        // Songs
        if !p.tracks.is_empty() {
            let tracks = &p.tracks;
            self.track_block(ui, rect, vp, tracks, "tracks", (kind == "albums").then_some(by.map_or("", |b| b.0)));
        }
        // The page's shelves; an artist's Top songs are rows
        for s in &p.sections {
            self.detail_section(ui, rect, vp, s, kind == "artists");
        }
        if !h.note.is_empty() {
            let (_, r) = ui.allocate_space(vec2(rect.width(), 40.));
            ui.painter().text(pos2(rect.min.x + PAD, r.center().y), Align2::LEFT_CENTER, &h.note, font(13.), t.tf);
        }
    }

    /// `tracks` as swipe rows, only the visible ones drawn; a tap plays the list from there.
    pub(crate) fn track_block(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, tracks: &[Track], key: &str, album: Option<&str>) {
        let (_, body) = ui.allocate_space(vec2(rect.width(), tracks.len() as f32 * ROW));
        let mut play = None;
        for n in visible_rows(ui, vp, body, ROW, tracks.len()) {
            let row = Rect::from_min_size(pos2(rect.min.x + PAD, body.min.y + n as f32 * ROW), vec2(rect.width() - 2. * PAD, ROW));
            let tr = &tracks[n];
            let lead = album.map(|_| tr.track_no.unwrap_or(n as u32 + 1));
            // The album's own artist is on the page already, so a row names one only when it is somebody else.
            let own = album.is_some_and(|a| tr.artists.is_empty() || tr.artists.join(", ") == a);
            if self.song_row_as(ui, row, &tr.item(), own.then_some(""), (key, n), n % 2 == 1, lead) {
                play = Some(n);
            }
        }
        if let Some(n) = play {
            self.touch_page();
            self.pl.play_tracks(ui.ctx(), tracks, n, false);
        }
    }

    fn detail_section(&mut self, ui: &mut Ui, rect: Rect, vp: Rect, s: &Section, top_songs: bool) {
        let songs: Vec<Track> = s.items.iter().filter(|i| i.r#type == "song").map(|i| i.track()).collect();
        if top_songs && s.title == "Top songs" && songs.len() == s.items.len() {
            self.section_head(ui, rect, &s.title, None, false);
            return self.track_block(ui, rect, vp, &songs, "top", None);
        }
        let items: Vec<&Item> = s.items.iter().collect();
        if !items.is_empty() {
            self.card_shelf(ui, rect, &s.title, s.source.as_deref(), &items);
        }
    }

    /// A home shelf listed in full: a two-column grid of covers.
    pub(crate) fn phone_shelf(&mut self, ui: &mut Ui, rect: Rect) {
        let t = self.t;
        let Some((_, title)) = self.sel.clone() else { return };
        let items: Vec<Item> = match self.shelf.clone().filter(|s| s.0 == title) {
            Some((_, _, items)) => items,
            None => {
                let d = self.data.clone();
                let g = d.home.lock();
                let State::Ready(secs) = &*g else { return };
                let kind = crate::live::CHIPS[self.home_chip].1;
                secs.iter().filter(|s| s.title == title).flat_map(|s| &s.items).filter(|i| kind.is_empty() || i.r#type == kind).cloned().collect()
            }
        };
        let cw = (rect.width() - 2. * PAD - 12.) / 2.;
        let rh = cw + 8. + 20. + 20. + 12.;
        let rows = items.len().div_ceil(2);
        let badge = crate::sources::mixed(items.iter().map(|i| i.src()));
        let area = dev_scroll(ScrollArea::vertical().id_salt(("phone-shelf", &title)).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden));
        let (area, pend) = super::scroll::pre(ui, ("phone-shelf", &title), area, false, false);
        let po = area.show_viewport(&mut App::region(ui, rect), |ui, vp| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            self.back_row(ui, rect, Some(&title), None);
            ui.add_space(8.);
            let (_, body) = ui.allocate_space(vec2(rect.width(), rows as f32 * rh));
            for r in visible_rows(ui, vp, body, rh, rows) {
                for c in 0..2 {
                    let Some(it) = items.get(r * 2 + c) else { break };
                    let cell = Rect::from_min_size(pos2(rect.min.x + PAD + c as f32 * (cw + 12.), body.min.y + r as f32 * rh), vec2(cw, rh));
                    let hit = ui.interact(cell, ui.scope_id().with(("shelf-card", r, c)), Sense::click());
                    let art = Rect::from_min_size(cell.min, vec2(cw, cw));
                    let (k, from) = (held(ui, &hit), mark(ui));
                    let ar = if it.r#type == "artist" { cw / 2. } else { 14. };
                    super::morph::card(ui, "grid", &it.id, art, rad(ar), || self.thumb(ui, it.thumbnail.as_deref(), art, ar));
                    let ty = cell.min.y + cw + 8. + 10.;
                    title_trunc(ui, ui.painter(), pos2(cell.min.x, ty), cw, &it.title, font_w(14., Weight::Semi), t.tx, (it.explicit && it.r#type == "song").then_some((14., t.tm)));
                    let dx = self.source_mark_if(ui, (badge || it.unavailable).then_some(it.src()), it.unavailable, cell.min.x, ty + 20., t.tm);
                    trunc(ui.painter(), pos2(cell.min.x + dx, ty + 20.), cw - dx, it.sub(), font(13.), t.tm);
                    squish(ui, from, cell.center(), 1. - 0.04 * k);
                    if hit.clicked() {
                        self.morph_from("grid", &it.id, it.thumbnail.as_deref(), None);
                        self.open_item(ui.ctx(), it);
                    }
                    self.card_menu(&hit, cell, it);
                }
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
    }
}
