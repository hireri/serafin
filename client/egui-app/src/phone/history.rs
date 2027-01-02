//! Phone History & stats: range pills, source chips, the totals card, activity, sources and time of day panels,
//! top artists and songs, then the play log by day. Same numbers and painters as the desktop page (`stats.rs`).

use super::home::{BOTTOM, CHIP_H, PAD, TOP};
use super::liquid::{self, PressEffect};
use crate::app::{App, Route};
use crate::data::{Item, Range, State, Track};
use crate::gfx::*;
use crate::stats::{clock, dots, duration, phrase, plural, ring, shades, PAGE};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, ScrollArea, Sense, Ui};

impl App {
    /// A panel (s1, radius 20) with a bold title and a muted note on the right.
    fn phone_panel(&self, ui: &Ui, r: Rect, title: &str, note: &str) {
        let t = self.t;
        ui.painter().rect_filled(r, rad(20.), t.s1);
        ui.painter().text(pos2(r.min.x + 16., r.min.y + 26.), Align2::LEFT_CENTER, title, font_w(16., Weight::Bold), t.tx);
        if !note.is_empty() {
            let nw = r.width() - 32. - text_w(ui.painter(), title, font_w(16., Weight::Bold)) - 8.;
            if nw > 60. {
                ui.painter().text(pos2(r.max.x - 16., r.min.y + 26.), Align2::RIGHT_CENTER, note, font(12.), t.tm);
            }
        }
    }

    /// The History tab. `rect` is the whole screen area below the status bar.
    pub(crate) fn phone_history(&mut self, ui: &mut Ui, rect: Rect) {
        let (t, d) = (self.t, self.data.clone());
        d.ensure_history(ui.ctx());
        let log = match &*d.history.lock() {
            State::Ready(l) => Some(l.clone()),
            _ => None,
        };
        let failed = match &*d.history.lock() {
            State::Failed(e) => Some(e.clone()),
            _ => None,
        };
        let st = log.as_ref().map(|l| self.stats_ui.stats(l));
        let range = self.stats_ui.range;
        let mut play: Option<(Vec<Track>, usize)> = None;
        let mut pick: Option<Option<String>> = None;
        let mut more = false;
        let shown_max = self.stats_ui.shown;
        let selected = self.stats_ui.src.clone();
        let (area, pend) = super::scroll::pre(ui, "phone-history", super::home::dev_scroll(ScrollArea::vertical().id_salt("phone-history").auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)), false, false);
        let page = rect;
        let rect = super::layout::column(page, super::layout::WIDE);
        let po = area.show(&mut super::layout::page_region(ui, page), |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let w = rect.width();
            let (l, iw) = (rect.min.x + PAD, w - 2. * PAD);
            let (_, r) = ui.allocate_space(vec2(w, TOP));
            trunc(ui.painter(), pos2(l, r.center().y), iw - 52., "History & stats", font_w(30., Weight::Bold), t.tx);
            let note = |ui: &mut Ui, text: &str| {
                let (_, r) = ui.allocate_space(vec2(w, 120.));
                let g = wrapped(ui.painter(), text, font(14.), t.tm, iw, 4);
                ui.painter().galley(pos2(l, r.min.y + 30.), g, t.tm);
            };
            if let Some(e) = &failed {
                return note(ui, e);
            }
            let (Some(log), Some(st)) = (&log, &st) else { return };
            if log.0.is_empty() {
                return note(ui, "Nothing here yet. A song is logged once it has played for 30 seconds, from any source (not during a private session).");
            }
            ui.add_space(16.);
            self.wrapped_banner(ui, l, iw, false);
            // Range pills
            let (_, cr) = ui.allocate_space(vec2(w, CHIP_H));
            let labels: Vec<&str> = Range::ALL.iter().map(|r| r.label()).collect();
            let rcur = Range::ALL.iter().position(|r| *r == range).unwrap_or(0);
            let rsel = self.chip_row(ui, "hist-range", rect, cr.min.y, &labels, rcur);
            if rsel != rcur {
                (self.stats_ui.range, self.stats_ui.shown) = (Range::ALL[rsel], PAGE);
            }
            // Source chips: each names its plays, so the filter is also a summary
            ui.add_space(16.);
            let order = self.sources.names();
            let mut ids = st.sources.clone();
            ids.sort_by_key(|s| order.iter().position(|(o, _)| *o == s.0).unwrap_or(usize::MAX));
            let all_plays: usize = ids.iter().map(|s| s.1).sum();
            let chips: Vec<(Option<String>, String, usize)> =
                std::iter::once((None, "All sources".to_string(), all_plays)).chain(ids.iter().map(|(id, n, _)| (Some(id.clone()), self.sources.name(id), *n))).collect();
            let sr = super::layout::strip(ui, rect, 52.);
            let (fb, fs) = (font_w(14., Weight::Bold), font(12.));
            let ws: Vec<f32> = chips.iter().map(|(_, name, n)| (14. + 22. + 10. + text_w(ui.painter(), name, fb.clone()).max(text_w(ui.painter(), &plural(*n, "play"), fs.clone())) + 14.).max(132.)).collect();
            let off = super::home::hscroll(ui, ui.scope_id().with("hist-src"), sr, ws.iter().sum::<f32>() + 8. * ws.len() as f32 + PAD, false);
            let sp = ui.painter().with_clip_rect(super::layout::across(ui, sr).expand2(vec2(0., 16.)).intersect(ui.clip_rect()));
            let mut x = sr.min.x + PAD - off;
            for (i, ((id, name, n), cw)) in chips.iter().zip(&ws).enumerate() {
                let b = Rect::from_min_size(pos2(x, sr.min.y), vec2(*cw, 52.));
                x += cw + 8.;
                if !b.intersects(super::layout::across(ui, sr)) {
                    continue;
                }
                let on = selected == *id;
                let hit = ui.interact(b.intersect(sr), ui.scope_id().with(("hist-src-chip", i)), Sense::click());
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let pe = PressEffect::update(ui, &hit, 1.0);
                let body = Rect::from_center_size(
                    b.center() + (pe.rect.center() - hit.rect.center()),
                    (b.size() + (pe.rect.size() - hit.rect.size())).max(vec2(4., 4.)),
                );
                let fill = if on { t.tx } else { t.s2.lerp_to_gamma(t.s3, pe.hover.max(pe.amount.clamp(0., 1.))) };
                sp.rect_filled(body, rad(14.0), fill);
                let ink = if on { t.s0 } else { t.tx };
                let s = pe.scale;
                let ic = pos2(body.min.x + 25. * s, body.center().y);
                match id.as_deref().and_then(crate::live::source_icon) {
                    Some(uri) => icon_scaled(ui, uri, ic, 22., s, ink),
                    None => {
                        for (dx, dy) in [(-5., -5.), (5., -5.), (-5., 5.), (5., 5.)] {
                            sp.rect_filled(Rect::from_center_size(ic + vec2(dx, dy) * (0.9 * s), vec2(8., 8.) * s), rad(2. * s), ink);
                        }
                    }
                }
                sp.text(pos2(body.min.x + 46. * s, body.center().y - 9. * s), Align2::LEFT_CENTER, name, font_w(14. * s, Weight::Bold), ink);
                sp.text(pos2(body.min.x + 46. * s, body.center().y + 10. * s), Align2::LEFT_CENTER, plural(*n, "play"), font(12. * s), if on { t.s2 } else { t.tm });
                if hit.clicked() && !on {
                    pick = Some(id.clone());
                }
            }

            // Totals card, washed in the top song's cover
            ui.add_space(16.);
            let hero_h = 20. + 20. + 76. + 20. + 18. + 108. + 18. + 112. + 20.;
            let (_, hr) = ui.allocate_space(vec2(w, hero_h));
            let hero = Rect::from_min_size(pos2(l, hr.min.y), vec2(iw, hero_h));
            let p = ui.painter().clone();
            let top_song = st.top_songs.first();
            let cover = top_song.and_then(|(it, _)| it.thumbnail.clone());
            match cover.as_deref().and_then(|u| self.g.backdrop(ui.ctx(), u)) {
                Some(tex) => {
                    egui::Image::new(sized(tex, 1.)).uv(Rect::from_min_max(pos2(0., 0.12), pos2(1., 0.62))).fit_to_exact_size(hero.size()).corner_radius(rad(22.)).paint_at(ui, hero);
                    p.rect_filled(hero, rad(22.), Color32::from_black_alpha(if cover.as_deref().is_some_and(|u| self.g.light(u)) { 140 } else { 105 }));
                }
                None => { p.rect_filled(hero, rad(22.), t.axc); }
            }
            let (ink, soft) = (Color32::WHITE, Color32::from_white_alpha(215));
            let (hx, mut hy) = (hero.min.x + 20., hero.min.y + 20.);
            let when = ["Past 7 days", "Past 30 days", "Past year", "All time"][range as usize];
            p.text(pos2(hx, hy + 10.), Align2::LEFT_CENTER, when, font(14.), ink);
            hy += 20. + 8.;
            let (h, m) = duration(st.secs);
            let mut tx = hx;
            for (v, unit) in [(h.to_string(), "h"), (format!("{m:02}"), "m")] {
                let g = p.layout_no_wrap(v, font_w(64., Weight::Extra), ink);
                let gw = g.size().x;
                p.galley(pos2(tx, hy), g, ink);
                p.text(pos2(tx + gw + 3., hy + 58.), Align2::LEFT_BOTTOM, unit, font_w(30., Weight::Bold), ink);
                tx += gw + 3. + text_w(&p, unit, font_w(30., Weight::Bold)) + 6.;
            }
            hy += 64. + 4. + 10.;
            p.text(pos2(hx, hy), Align2::LEFT_CENTER, phrase(range), font(14.), soft);
            hy += 10. + 18.;
            let counts = [(st.plays.to_string(), "plays"), (st.songs.to_string(), "songs"), (st.artists.to_string(), "artists"), (st.days_active.to_string(), "days active")];
            for (i, (v, label)) in counts.iter().enumerate() {
                let (cx, cy) = (hx + (i % 2) as f32 * (hero.width() - 40.) / 2., hy + (i / 2) as f32 * 60.);
                p.text(pos2(cx, cy + 15.), Align2::LEFT_CENTER, v, font_w(30., Weight::Bold), ink);
                p.text(pos2(cx, cy + 38.), Align2::LEFT_CENTER, *label, font(13.), soft);
            }
            hy += 108. + 18. - 8.;
            let artist = st.top_artists.first();
            let artist_pic = artist.and_then(|(name, id, _)| self.artist_pic(ui, name, id.as_deref()).0);
            let entries: Vec<(Option<String>, bool, String, String, String)> = [
                top_song.map(|(it, n)| (it.thumbnail.clone(), false, format!("Top song · {}", plural(*n, "play")), it.title.clone(), it.sub().to_string())),
                artist.map(|(name, _, n)| (artist_pic.clone(), true, format!("Top artist · {}", plural(*n, "play")), name.clone(), st.top_artists.get(1).map_or(String::new(), |b| format!("ahead of {}", b.0)))),
            ]
            .into_iter()
            .flatten()
            .collect();
            for (i, (pic, round, kicker, title, sub)) in entries.iter().enumerate() {
                let ey = hy + i as f32 * 56.;
                let art = Rect::from_min_size(pos2(hx, ey), vec2(46., 46.));
                if *round {
                    self.avatar(ui, pic.as_deref(), art.center(), 23., Some(title));
                } else {
                    self.thumb(ui, pic.as_deref(), art, 8.);
                }
                let (lx, lw) = (hx + 58., hero.max.x - 20. - hx - 58.);
                trunc(&p, pos2(lx, ey + 8.), lw, kicker, font(12.), soft);
                trunc(&p, pos2(lx, ey + 24.), lw, title, font_w(16., Weight::Bold), ink);
                trunc(&p, pos2(lx, ey + 40.), lw, sub, font(12.), soft);
            }

            // Listening activity
            ui.add_space(12.);
            let (_, ar) = ui.allocate_space(vec2(w, 16. + 20. + 12. + 150. + 36. + 12.));
            let act = Rect::from_min_size(pos2(l, ar.min.y), vec2(iw, ar.height()));
            let busiest = st.bars.iter().max_by_key(|b| b.plays).filter(|b| b.plays > 0);
            self.phone_panel(ui, act, "Listening activity", &busiest.map_or(String::new(), |b| format!("busiest {} · {}", b.name, plural(b.plays, "play"))));
            let plot = Rect::from_min_size(pos2(act.min.x + 16., act.min.y + 16. + 20. + 12.), vec2(act.width() - 32., 150.));
            let n = st.bars.len().max(1);
            let gap = if n > 12 { 3. } else { 6. };
            let pitch = dots(&p, &t, plot, &st.bars, None);
            for (i, b) in st.bars.iter().enumerate() {
                let cx = plot.min.x + i as f32 * pitch + (pitch - gap) / 2.;
                let strong = busiest.is_some_and(|x| std::ptr::eq(x, b));
                if !b.label.is_empty() {
                    p.text(pos2(cx, plot.max.y + 14.), Align2::CENTER_CENTER, &b.label, font_w(12., if strong { Weight::Bold } else { Weight::Medium }), if strong { t.tx } else { t.tm });
                }
                if !b.sub.is_empty() {
                    p.text(pos2(cx, plot.max.y + 29.), Align2::CENTER_CENTER, &b.sub, font(11.), t.tm);
                }
            }

            // Sources ring and time of day, side by side
            ui.add_space(12.);
            let ph = 14. + 20. + 12. + 118. + 10. + 3. * 20. + 14.;
            let (_, pr) = ui.allocate_space(vec2(w, ph));
            let pw = (iw - 12.) / 2.;
            let src_r = Rect::from_min_size(pos2(l, pr.min.y), vec2(pw, ph));
            let clk_r = src_r.translate(vec2(pw + 12., 0.));
            for (r, title) in [(src_r, "Sources"), (clk_r, "Time of day")] {
                p.rect_filled(r, rad(20.), t.s1);
                p.text(pos2(r.min.x + 14., r.min.y + 14. + 10.), Align2::LEFT_CENTER, title, font_w(16., Weight::Bold), t.tx);
            }
            let total = st.sources.iter().map(|s| s.1).sum::<usize>().max(1) as f32;
            let cols = shades(&t);
            let shares: Vec<(f32, Color32)> = st.sources.iter().zip(cols).map(|(s, c)| (s.1 as f32 / total, c)).collect();
            let rc = pos2(src_r.center().x, src_r.min.y + 14. + 20. + 12. + 59.);
            ring(&p, &t, rc, 59., &shares);
            p.text(rc - vec2(0., 7.), Align2::CENTER_CENTER, all_plays.to_string(), font_w(18., Weight::Extra), t.tx);
            p.text(rc + vec2(0., 11.), Align2::CENTER_CENTER, "plays", font(11.), t.tm);
            for (i, ((id, n, _), col)) in st.sources.iter().zip(cols).enumerate() {
                let y = rc.y + 59. + 22. + i as f32 * 20.;
                p.circle_filled(pos2(src_r.min.x + 20., y), 4.5, col);
                trunc(&p, pos2(src_r.min.x + 32., y), src_r.width() - 80., &self.sources.name(id).replace(" Music", ""), font_w(12.5, Weight::Semi), t.tx);
                p.text(pos2(src_r.max.x - 14., y), Align2::RIGHT_CENTER, format!("{:.0}%", 100. * *n as f32 / total), font(12.5), t.tm);
            }
            let peak = st.hours.iter().enumerate().max_by_key(|(i, n)| (**n, usize::MAX - i)).filter(|(_, n)| **n > 0).map(|(h, _)| h);
            let size = (clk_r.width() - 12.).min(168.);
            clock(&p, &t, pos2(clk_r.center().x, clk_r.min.y + 14. + 20. + 12. + 72.), size, &st.hours);
            if let Some(h) = peak {
                p.text(pos2(clk_r.center().x, clk_r.max.y - 24.), Align2::CENTER_CENTER, format!("busiest {} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "am" } else { "pm" }), font(12.), t.tm);
            }

            // Top artists, round
            let artists: Vec<(String, Option<String>, Option<String>, usize)> = st
                .top_artists
                .iter()
                .map(|(name, id, n)| {
                    let (pic, id) = self.artist_pic(ui, name, id.as_deref());
                    (name.clone(), id, pic, *n)
                })
                .collect();
            if !artists.is_empty() {
                self.section_head(ui, rect, "Top artists", false);
                let row = super::layout::strip(ui, rect, 112. + 6. + 20. + 20.);
                let total_w = artists.len() as f32 * 124. + 2. * PAD - 12.;
                let off = super::home::hscroll(ui, ui.scope_id().with("hist-artists"), row, total_w, false);
                let rp = ui.painter().with_clip_rect(super::layout::across(ui, row).intersect(ui.clip_rect()));
                for (n, (name, id, pic, plays)) in artists.iter().enumerate() {
                    let x = row.min.x + PAD + n as f32 * 124. - off;
                    let cell = Rect::from_min_size(pos2(x, row.min.y), vec2(112., row.height()));
                    if !cell.intersects(super::layout::across(ui, row)) {
                        continue;
                    }
                    let hit = ui.interact(cell.intersect(row), ui.scope_id().with(("hist-artist", n)), Sense::click());
                    self.avatar(ui, pic.as_deref(), pos2(cell.center().x, cell.min.y + 56.), 56., Some(name));
                    trunc_center(&rp, pos2(cell.center().x, cell.min.y + 112. + 6. + 10.), 112., name, font_w(14., Weight::Semi), t.tx);
                    trunc_center(&rp, pos2(cell.center().x, cell.min.y + 112. + 6. + 30.), 112., &plural(*plays, "play"), font(13.), t.tm);
                    if let (true, Some(id)) = (hit.clicked(), id) {
                        self.open(Route::Artist, Some(("artists", id.clone())));
                    }
                }
            }
            // Top songs, as a shelf
            let songs: Vec<Item> = st.top_songs.iter().map(|(it, n)| Item { subtitle: Some(format!("{} · {}", it.sub(), plural(*n, "play"))), ..it.clone() }).collect();
            if !songs.is_empty() {
                let refs: Vec<&Item> = songs.iter().collect();
                self.card_shelf(ui, rect, "Top songs", &refs);
            }

            // The play log by local day, newest first
            let (_, hd) = ui.allocate_space(vec2(w, 26. + 28. + 12.));
            p.text(pos2(l, hd.min.y + 26. + 14.), Align2::LEFT_CENTER, "History", font_w(21., Weight::Bold), t.tx);
            let recent: Vec<Track> = st.days.iter().flat_map(|(_, v)| v).take(shown_max).map(|p| p.track.clone()).collect();
            let (mut left, mut n) = (shown_max, 0);
            for (title, plays) in &st.days {
                if left == 0 {
                    break;
                }
                let (_, h) = ui.allocate_space(vec2(w, 34.));
                let secs: u32 = plays.iter().map(|p| p.track.duration_sec.unwrap_or(0)).sum();
                let (dh, dm) = duration(secs);
                p.text(pos2(l, h.max.y - 12.), Align2::LEFT_CENTER, title, font_w(13., Weight::Bold), t.tm);
                p.text(pos2(l + iw, h.max.y - 12.), Align2::RIGHT_CENTER, format!("{} · {}", plural(plays.len(), "play"), if dh > 0 { format!("{dh}h {dm}m") } else { format!("{dm}m") }), font(12.5), t.tm);
                for pl in plays.iter().take(left) {
                    let (rh, _) = self.row_metrics();
                    let (_, rr) = ui.allocate_space(vec2(w, rh));
                    let row = Rect::from_min_size(pos2(l, rr.min.y), vec2(iw, rh));
                    if ui.is_rect_visible(row) {
                        let it = pl.track.item();
                        let at = {
                            use chrono::TimeZone;
                            chrono::Local.timestamp_millis_opt(pl.at).single().map_or(String::new(), |d| d.format("%H:%M").to_string())
                        };
                        let sub = format!("{} · {at}", it.sub());
                        if self.song_row(ui, row, &it, Some(&sub), ("hist", n)) {
                            play = Some((recent.clone(), n));
                        }
                    }
                    n += 1;
                }
                left -= plays.len().min(left);
            }
            if st.plays > shown_max {
                ui.add_space(12.);
                let r = super::layout::strip(ui, rect, 44.);
                let label = format!("Show more · {} left", st.plays - shown_max);
                let b = Rect::from_center_size(r.center(), vec2(text_w(&p, &label, font_w(14., Weight::Semi)) + 40., 40.));
                let (hit, gel) = liquid::plain_press_button(ui, &t, "hist-more", b, 20., t.s2, false);
                ui.painter().text(gel.rect.center(), Align2::CENTER_CENTER, &label, font_w(14. * gel.scale, Weight::Semi), t.tx);
                more = hit.clicked();
            }
            ui.add_space(BOTTOM);
        });
        super::scroll::post(ui.ctx(), pend, &po);
        if let Some(src) = pick {
            (self.stats_ui.src, self.stats_ui.shown) = (src, PAGE);
        }
        if more {
            self.stats_ui.shown += PAGE;
        }
        if let Some((list, i)) = play {
            let here = Some(crate::data::Origin::new("history", "", "History"));
            self.pl.play_tracks(ui.ctx(), &list, i, false, here);
        }
    }
}

/// Single-line text centred on `pos`, ellipsised at `max_w`.
fn trunc_center(p: &egui::Painter, pos: egui::Pos2, max_w: f32, text: &str, f: egui::FontId, color: Color32) {
    let w = text_w(p, text, f.clone()).min(max_w);
    trunc(p, pos2(pos.x - w / 2., pos.y), max_w, text, f, color);
}
