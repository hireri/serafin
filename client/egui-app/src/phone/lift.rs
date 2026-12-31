//! An item whose menu opens leaves its row or card and flies up to stand above the menu: on a glass blob of its own, or into the
//! top of the sheet when glass is off. Dismissing the menu flies it back. A row moves as one; a card, whose text is under its
//! cover, sends only the cover.

use crate::gfx::Hold as _;
use super::layout::SHEET_R;
use super::liquid::{self, MaterialKind};
use super::sheet;
use crate::app::App;
use crate::data::Item;
use crate::gfx::*;
use crate::theme::Theme;
use eframe::egui::{self, lerp, pos2, vec2, Align2, Color32, Context, CornerRadius, Id, Rect, Response, Ui};

/// Height of the blob, and its distance from the sheet.
const BLOB: f32 = 72.;
const GAP: f32 = 10.;
/// What a sheet leaves free above itself for the blob.
pub const ROOM: f32 = BLOB + GAP;

/// The glass behind a pressed row, which becomes the blob.
pub fn glass(p: &egui::Painter, t: &Theme, body: Rect, r: f32, alpha: f32) {
    liquid::surface(p, t, body, crate::glass::rounded((body.width(), body.height()), r), r, MaterialKind::Thick, alpha, None, None);
}

/// How far the glass under a row has come in, from the first frame of the press.
pub fn press(ui: &Ui, id: Id, tap: &Response) -> f32 {
    let on = (tap.is_pointer_button_down_on() && !super::scroll::is_dragging(ui.ctx())) || super::scroll::touch_hold_tap(ui, tap.rect).0;
    ui.ctx().calm_bool_ease(id.with("glass"), on, if on { 0.2 } else { 0.15 }, ease_out)
}

/// Presence of the glass under a row `g` of the way into a press. The shader's body follows smoothstep(0, 0.25), so the root
/// makes what shows about linear in `g`, ending about half solid.
pub fn press_presence(g: f32) -> f32 {
    0.12 * g.sqrt()
}

/// How far the glass is in, `f` of the way up.
fn glass_in(f: f32) -> f32 {
    let x = (f / 0.6).min(1.);
    x * x * (3. - 2. * x)
}

fn blob_alpha(f: f32, g: f32) -> f32 {
    lerp(press_presence(g)..=1., glass_in(f))
}

fn bar_key() -> Id {
    Id::NULL.with("bar-top")
}

/// The mini player and the dock report their top edge each pass: a song in flight stays under them.
pub fn under_bar(ctx: &Context, y: f32) {
    let now = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(bar_key(), || (now, y));
        *e = (now, if e.0 == now { e.1.min(y) } else { y });
    });
}

/// Where the flying song is cut off: at the bars' edge when it comes to rest above that, else opening with the flight.
fn floor(edge: f32, to_bottom: f32, screen_bottom: f32, f: f32) -> f32 {
    if to_bottom <= edge { edge } else { lerp(edge..=screen_bottom, f) }
}

/// Where a row or card has the item, and how it looks there.
#[derive(Clone)]
pub struct Spot {
    pub item: String,
    pub kind: String,
    pub title: String,
    pub explicit: bool,
    pub url: Option<String>,
    /// Painted by `thumb_l` (placeholder glyph, own-playlist gradient, grey when off), as its source does.
    pub thumb: bool,
    pub badge: Option<&'static str>,
    pub gray: bool,
    pub round: bool,
    /// The source draws covers without the edge line.
    pub flat: bool,
    pub art: Option<Rect>,
    pub corners: CornerRadius,
    /// Title and sub beside the cover, moving with it; `None` leaves them on the card, and they fade in above.
    pub text: Option<Rect>,
    /// The title there is 13pt over two lines.
    pub wrapped: bool,
    /// An album row's number, where others have a cover.
    pub number: Option<u32>,
    /// The playing song's number is the equaliser, bouncing when true.
    pub eq: Option<bool>,
    /// Without the artist under the title.
    pub one_line: bool,
    /// The line under the title, and the pin and provider icon before it.
    pub sub: String,
    pub pin: bool,
    pub ink: Color32,
    pub dim: f32,
    /// How much the pressed source has shrunk.
    pub give: f32,
    /// How far the glass under the pressed row has come in.
    pub press: f32,
    /// A song row's star or length, and its menu dots.
    pub tail: bool,
    pub liked: bool,
    pub length: Option<String>,
    /// The fill behind the block, which fades as it leaves.
    pub bg: Option<(Rect, Color32)>,
    /// Where the blob starts from.
    pub glass: Rect,
    pub row: Rect,
}

impl Spot {
    pub fn new(item: &str, kind: &str, title: &str, row: Rect) -> Self {
        Spot {
            item: item.into(), kind: kind.into(), title: title.into(), explicit: false, url: None, thumb: false, badge: None, gray: false, round: false, flat: false,
            art: None, corners: rad(10.), text: None, wrapped: false, number: None, eq: None, one_line: false, sub: String::new(), pin: false,
            ink: Color32::WHITE, dim: 1., give: 0., press: 0., tail: false, liked: false, length: None, bg: None, glass: row, row,
        }
    }
}

impl App {
    /// `card_menu` for a card whose cover lifts to the menu. True while that cover is away, when the card leaves its place empty.
    /// `shape` adjusts the default, which sends the cover alone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn card_lift(&mut self, ui: &Ui, r: &Response, cell: Rect, it: &Item, art: Rect, corners: CornerRadius, give: f32, shape: impl FnOnce(&mut Spot)) -> bool {
        if !super::is_phone() {
            self.card_menu(r, cell, it);
            return false;
        }
        let away = up(ui.ctx(), r.id).is_some();
        let opens = (r.menu_click() || r.menu_hold()) && it.source.as_deref() != Some(crate::local::SOURCE);
        if opens || away {
            let mut s = Spot::new(&it.id, &it.r#type, &it.title, cell);
            (s.url, s.art, s.glass, s.corners) = (it.thumbnail.clone(), Some(art), art, corners);
            (s.round, s.sub, s.give) = (it.r#type == "artist", it.sub().to_string(), give);
            s.explicit = it.explicit && it.r#type == "song";
            s.ink = self.t.tx;
            s.flat = glint_off(ui.ctx());
            shape(&mut s);
            note(ui.ctx(), r.id, opens, s);
        }
        self.card_menu(r, cell, it);
        away
    }
}

#[derive(Clone)]
struct Lift {
    row: Id,
    spot: Spot,
    /// Passes its row and the song above the menu were last drawn in.
    seen: u64,
    drawn: u64,
    k: f32,
    /// Pass the row was still painting itself in when the menu opened.
    born: u64,
    /// Back in its row, which draws it again while the sheet finishes leaving.
    landed: bool,
    /// The page the menu was opened on; once that is left (`off`), the item will not go back and leaves with the sheet.
    page: Option<Id>,
    off: bool,
}

fn key() -> Id {
    Id::NULL.with("row-lift")
}

fn get(ctx: &Context) -> Option<Lift> {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<Lift>(key())).filter(|l| l.drawn + 1 >= now)
}

/// How far the song of `row` has gone to its menu, 0..1; `None` while it has not left.
pub fn up(ctx: &Context, row: Id) -> Option<f32> {
    get(ctx).filter(|l| l.row == row && !l.landed && !l.off).map(|l| l.k)
}

/// A row says where it is: when its menu opens (`opens`), then in every frame it is drawn while its song is away.
pub fn note(ctx: &Context, row: Id, opens: bool, spot: Spot) {
    let now = ctx.cumulative_pass_nr();
    // One still flying carries on from where it is; a landed one takes off afresh.
    let l = match get(ctx).filter(|l| l.row == row && !(opens && (l.landed || l.off))) {
        Some(l) => Lift { spot, seen: now, ..l },
        None if opens => Lift { row, spot, seen: now, drawn: now, k: 0., born: now, landed: false, page: None, off: false },
        None => return,
    };
    ctx.data_mut(|d| d.insert_temp(key(), l));
}

/// Whether this item's menu was opened from a row or card.
pub fn is_up(ctx: &Context, item: &str, kind: &str) -> bool {
    get(ctx).is_some_and(|l| l.spot.item == item && l.spot.kind == kind)
}

/// [`draw`] behind the sheet `id`, for a page further in of the item's menu and on the way back from one: the blob flies home as
/// that page comes, out of the way of it, and up again as it goes. Without glass the item is part of its menu's page.
pub fn draw_behind(ui: &mut Ui, app: &App, t: &Theme, id: &str) {
    let ctx = &ui.ctx().clone();
    if crate::glass::liquid_on() {
        let from = ui.painter().add(egui::Shape::Noop).0;
        draw(ui, app, t, id, None);
        // It leaves a row that lies under the sheet's scrim and is drawn over that, so it takes on the dimming as it gets there.
        let (all, k) = (sheet::progress(ctx, id).0, sheet::first_progress(ctx, id).0);
        let light = 1. - sheet::SCRIM / 255. * (all - k).max(0.);
        if light < 0.999 {
            let dim = move |c: &mut Color32| if *c != Color32::PLACEHOLDER {
                let [r, g, b, a] = c.to_array();
                let on = |v: u8| (v as f32 * light).round() as u8;
                *c = Color32::from_rgba_premultiplied(on(r), on(g), on(b), a);
            };
            ctx.graphics_mut(|g| {
                let list = g.entry(ui.layer_id());
                for i in from + 1..list.next_idx().0 {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |s| egui::epaint::shape_transform::adjust_colors(&mut s.shape, dim));
                }
            });
        }
        return;
    }
    if let Some(l) = get(ctx) {
        let now = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(key(), Lift { drawn: now, k: 0., landed: true, ..l }));
    }
}

/// Draws the item on its way, in the sheet `id`'s content `ui` and after everything else there. `slot` is the place kept for it at
/// the top of the sheet; without one it stands above the sheet on glass.
pub fn draw(ui: &mut Ui, app: &App, t: &Theme, id: &str, slot: Option<Rect>) {
    let ctx = &ui.ctx().clone();
    let Some(l) = get(ctx) else { return };
    let (k, below) = if slot.is_none() { sheet::first_progress(ctx, id) } else { sheet::progress(ctx, id) };
    let now = ctx.cumulative_pass_nr();
    let page = Id::NULL.with((app.route, &app.sel, app.phone.dock.searching, app.phone.anim.p.to > 0.5));
    let l = Lift { off: l.off || l.page.is_some_and(|p| p != page), page: l.page.or(Some(page)), ..l };
    // The song is painted once a pass: not here while the row still has it, unless the sheet is pulled back up.
    if l.born == now || (l.landed && k < 0.02) {
        ctx.data_mut(|d| d.insert_temp(key(), Lift { drawn: now, ..l }));
        return;
    }
    // Painted here one last time, then the row takes over, a pass before the sheet is dropped.
    let landed = !l.off && k < 0.001 && k < l.k;
    if landed {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(key(), Lift { drawn: now, k, landed, ..l.clone() }));
    let s = &l.spot;
    // The page has gone, so there is no row to come from: it just moves with the sheet.
    // Off again from a page further in, its row learns of it only after this.
    let home = (l.seen == now || l.landed) && !l.off;
    let screen = super::layout::screen(ctx);
    let top = ui.clip_rect().min.y - sheet::HANDLE_H;
    let wide = ui.clip_rect().x_range();
    let to = slot.unwrap_or_else(|| Rect::from_x_y_ranges(wide, top - GAP - BLOB..=top - GAP));
    // Heads for where the sheet will come to rest, not for where it is now.
    let to = if home { to.translate(vec2(0., -below)) } else { to };
    // Staying above a leaving sheet, the blob has to get off the screen too, but not over the menu while that still shows.
    let to = if l.off && slot.is_none() { to.translate(vec2(0., (1. - k).powi(4) * (ROOM + 24.))) } else { to };
    // Exactly 0 on landing: the row takes over from the identical picture.
    let f = if !home { 1. } else if landed { 0. } else { k };
    let mix = |a: Rect, b: Rect| Rect::from_min_max(a.min.lerp(b.min, f), a.max.lerp(b.max, f));
    let edge = ctx.data(|d| d.get_temp::<(u64, f32)>(bar_key())).filter(|e| home && e.0 == now && s.row.max.y > e.1);
    let bottom = edge.map_or(screen.max.y, |e| floor(e.1, to.max.y, screen.max.y, f));

    let sheet_clip = ui.clip_rect();
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("row-lift").max_rect(screen));
    ui.set_clip_rect(if slot.is_some() && f >= 1. { sheet_clip } else { screen.with_max_y(bottom) });
    let ui = &ui;
    let from_r = if s.text.is_some() || s.number.is_some() { 14. } else { s.corners.nw as f32 };
    let start = if slot.is_none() {
        let start = mark(ui);
        let alpha = if home { blob_alpha(f, s.press) } else if l.off { 1. } else { k };
        glass(ui.painter(), t, mix(s.glass, to), lerp(from_r..=24., f), alpha);
        start
    } else {
        // A piece of the sheet carries it there, or the page's text would run through its own. A backdrop cannot be
        // matched by a flat piece, so there it goes again on arrival.
        if f < 1. {
            let gone = if super::player::has_backdrop(ctx) { ((1. - f) * 3.).min(1.) } else { 1. };
            // It arrives as the sheet's own top, so no corner of it pokes out over the rounded one.
            let piece = mix(s.glass, Rect::from_x_y_ranges(wide, to.min.y - sheet::HANDLE_H..=to.max.y));
            let (hi, lo) = (lerp(14. ..=SHEET_R, f) as u8, lerp(14. ..=0., f) as u8);
            ui.painter().rect_filled(piece, CornerRadius { nw: hi, ne: hi, sw: lo, se: lo }, t.s2.gamma_multiply((4. * f).min(1.) * gone));
            // It covers the sheet's handle on arriving, so it brings one, clear of the title.
            sheet::handle(ui, piece, ((f - 0.7) / 0.3).max(0.));
        }
        // The piece is the sheet's, so the press does not scale it.
        mark(ui)
    };
    // What only the source has, fading as it leaves.
    let a = (1. - 3. * f).max(0.);
    if let Some((r, c)) = s.bg {
        ui.painter().rect_filled(mix(r, to), rad(12.), c.gamma_multiply(1. - glass_in(f)));
    }
    let side = if slot.is_some() { 56. } else { 48. };
    let pad = if slot.is_some() { 4. } else { 12. };
    let art_to = Rect::from_min_size(pos2(to.min.x + pad, to.center().y - side / 2.), vec2(side, side));
    // A numbered row has no cover to bring, so one grows where the number was.
    let art = mix(s.art.unwrap_or(Rect::from_center_size(pos2(s.row.min.x + 16., s.row.center().y), vec2(24., 24.))), art_to);
    let shown = if s.art.is_some() { 1. } else { f };
    let r_to = if s.round { side / 2. } else if slot.is_some() { 8. } else { 12. };
    let corner = |c: u8| lerp(c as f32..=r_to, f) as u8;
    let c = s.corners;
    let corners = CornerRadius { nw: corner(c.nw), ne: corner(c.ne), sw: corner(c.sw), se: corner(c.se) };
    if s.flat {
        no_glint(ctx, true);
    }
    if s.thumb {
        app.thumb_l(ui, s.url.as_deref(), art, corners.nw as f32, s.gray, s.badge);
    } else {
        ui.painter().rect_filled(art, corners, t.s3.gamma_multiply(shown));
        if let Some(u) = &s.url {
            paint_cover(ui, u, art, corners, Color32::WHITE.gamma_multiply(shown));
        }
    }
    if s.flat {
        no_glint(ctx, false);
        // The edge comes in with the flight.
        glint(ui, art, corners, Color32::WHITE.gamma_multiply(f));
    }
    let give = 1. - s.give * (1. - f);
    let center = s.row.center().lerp(to.center(), f);
    // A card's title and sub are not the card's own moving: they only fade in, so the press does not scale them.
    if home && s.text.is_none() {
        squish(ui, start, center, give);
    }
    if let Some(n) = s.number {
        if let Some(live) = s.eq {
            if live && a > 0. {
                ctx.request_repaint_after(std::time::Duration::from_millis(66));
            }
            crate::page::equaliser(ui.painter(), s.row.min.x + 11., s.row.center().y, ui.input(|i| i.time) as f32, live, t.ax.gamma_multiply(a));
        } else {
            ui.painter().text(pos2(s.row.min.x + 16., s.row.center().y), Align2::CENTER_CENTER, n.to_string(), font_w(15., Weight::Medium), t.tm.gamma_multiply(a));
        }
    }
    let text_to = Rect::from_min_max(pos2(art_to.max.x + 14., to.center().y - 24.), pos2(to.max.x - 14., to.center().y + 24.));
    // A card's fades in once the blob has room for it, riding along inside.
    let body = mix(s.glass, to);
    let text = s.text.map_or_else(|| Rect::from_min_max(pos2(art.max.x + 14., body.center().y - 24.), pos2(body.max.x - 14., body.center().y + 24.)), |r| mix(r, text_to));
    let in_a = if s.text.is_some() { 1. } else { (2. * f - 1.).max(0.) };
    let cy = text.center().y;
    let two = if s.one_line { f } else { 1. };
    // Laid out at its final size and scaled, so that no size in between has its letters drawn. At rest it is the row's own.
    let size = if slot.is_some() && (f > 0. || s.text.is_none()) { 17. } else { 15. };
    let title_a = in_a * s.dim;
    // A wrapped title keeps its first line all the way: its size and height there, and how much of the new title shows. The rest
    // of the title and the "E" mark come in as its second line goes.
    let (mut size_from, mut rise, mut mark_a, mut late, mut there) = (15., 10. * two, 1., 1., false);
    let (mut p, mut room) = (ui.painter().clone(), text.width().max(0.));
    if let Some(r) = s.text.filter(|_| s.wrapped) {
        there = f == 0.;
        let line_a = if there { 1. } else { (1. - 4. * f).max(0.) };
        let g = wrapped(ui.painter(), &s.title, font_w(13., Weight::Semi), s.ink.gamma_multiply(line_a), r.width(), 2);
        late = ((f - 0.25) / 0.35).clamp(0., 1.);
        let (h, two_rows, first) = (g.size().y, g.rows.len() > 1, g.rows.first().map_or(0., |r| r.rect().width()));
        (size_from, mark_a, room) = (13., f, text_to.width());
        rise = lerp(if two_rows { h / 4. } else { 0. }..=10., f);
        if two_rows {
            // Its width counts the space it ends in. The squish below scales the clip along with the text.
            let shows = lerp(first - 2. ..=text.width(), (f / 0.6).min(1.));
            let end = text.min.x + shows / lerp(size_from / size..=1., f);
            p.set_clip_rect(p.clip_rect().intersect(Rect::everything_left_of(end)));
        }
        if there || two_rows {
            let below = if there { Rect::EVERYTHING } else { Rect::everything_below(cy) };
            ui.painter().with_clip_rect(ui.clip_rect().intersect(below)).galley(pos2(text.min.x, cy - h / 2.), g, s.ink);
        }
    }
    if !there {
        let from = mark(ui);
        let grow = if s.text.is_some() { lerp(size_from / size..=1., f) } else { 1. };
        let ink = s.ink.lerp_to_gamma(t.tx, f).gamma_multiply(title_a);
        let title = pos2(text.min.x, cy - rise);
        let explicit = s.explicit.then_some((14. / grow, t.tm.gamma_multiply(title_a * mark_a)));
        title_trunc(ui, &p, title, room / grow, &s.title, font_w(size, Weight::Semi), ink, explicit);
        squish(ui, from, title, grow);
    }
    // A tile has no second line of its own to bring.
    let sub_a = in_a * two * late;
    let (sy, mut x) = (cy + 11., text.min.x);
    if s.pin {
        icon(ui, icon!("pin"), pos2(x + 6., sy), 12., t.ax.gamma_multiply(sub_a));
        x += 16.;
    }
    // The same icon, offset and width as in the source.
    let sub_w = text.max.x - x;
    trunc(ui.painter(), pos2(x, sy), sub_w.max(0.), &s.sub, font(13.), t.tm.gamma_multiply(sub_a * s.dim));
    if s.tail && a > 0. {
        let body = mix(s.row, to);
        let (cy, slot_x, more_x) = (body.center().y, body.max.x - 42., body.max.x - 12.);
        if s.liked {
            icon(ui, icon!("starf"), pos2(slot_x, cy), 20., t.ax.gamma_multiply(a));
        } else if let Some(len) = &s.length {
            ui.painter().text(pos2(slot_x + 14., cy), Align2::RIGHT_CENTER, len, font(13.), t.tm.gamma_multiply(a));
        }
        for dy in [-6.5, 0., 6.5] {
            ui.painter().circle_filled(pos2(more_x, cy + dy), 1.9, t.tm.gamma_multiply(a));
        }
    }
    if home && s.text.is_some() {
        squish(ui, start, center, give);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn takes_off_from_the_held_row_and_never_turns_back() {
        use super::*;
        assert_eq!((press_presence(0.), press_presence(1.)), (0., 0.12));
        assert_eq!(blob_alpha(0., 0.7), press_presence(0.7));
        assert!((0..100).all(|i| blob_alpha(i as f32 / 100., 0.7) <= blob_alpha((i + 1) as f32 / 100., 0.7)));
    }

    #[test]
    fn the_bars_cut_the_flight_without_a_pop() {
        use super::floor;
        assert_eq!(floor(700., 500., 900., 0.3), 700.);
        assert_eq!((floor(700., 800., 900., 0.), floor(700., 800., 900., 1.)), (700., 900.));
    }
}
