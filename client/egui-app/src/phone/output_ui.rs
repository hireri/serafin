//! Phone UI: the output's name under the player controls and the "Audio output" sheet it opens (ported from BitChord).

use super::gesture::{haptic, Haptic};
use super::sheet;
use crate::app::App;
use crate::gfx::{bezier, ease_out, font, font_w, icon, icon_scaled, press, text_w, trunc, Calm, Weight};
use crate::theme::Theme;
use eframe::egui::{pos2, vec2, Context, Id, Pos2, Rect, Sense, Ui};

const OPEN: &str = "output-open";
/// In place of a card's mark: not an icon, a spinner.
const SPINNER: &str = "spinner";

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OutputKind {
    Phone,
    Wired,
    Usb,
    Bluetooth,
    Hdmi,
    Other,
}

#[allow(dead_code)]
impl OutputKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Phone,
            1 => Self::Wired,
            2 => Self::Usb,
            3 => Self::Bluetooth,
            4 => Self::Hdmi,
            _ => Self::Other,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BtForm {
    Unknown,
    Buds,
    Headphones,
    Speaker,
    Car,
}

#[allow(dead_code)]
impl BtForm {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Buds,
            2 => Self::Headphones,
            3 => Self::Speaker,
            4 => Self::Car,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OutputDevice {
    pub id: i32,
    pub kind: OutputKind,
    pub form: BtForm,
    pub active: bool,
    pub name: String,
}

fn phone_fallback() -> OutputDevice {
    OutputDevice { id: 0, kind: OutputKind::Phone, form: BtForm::Unknown, active: true, name: String::new() }
}

/// Every available music output on this device, with one marked active.
fn outputs() -> Vec<OutputDevice> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let list = crate::host::outputs();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let list: Vec<OutputDevice> = Vec::new();
    if list.is_empty() {
        vec![phone_fallback()]
    } else {
        list
    }
}

fn icon_for(d: &OutputDevice) -> &'static str {
    match d.kind {
        OutputKind::Phone => crate::remote::device_icon(&crate::sync::device_name(), false),
        OutputKind::Wired => icon!("headphones"),
        OutputKind::Usb => icon!("usb"),
        OutputKind::Bluetooth => match d.form {
            BtForm::Buds => icon!("earbuds"),
            BtForm::Headphones => icon!("headphones"),
            BtForm::Speaker => icon!("speaker"),
            BtForm::Car => icon!("car"),
            BtForm::Unknown => icon!("bluetooth"),
        },
        OutputKind::Hdmi => icon!("tv"),
        OutputKind::Other => icon!("speaker"),
    }
}

fn label_for(d: &OutputDevice) -> String {
    if d.kind != OutputKind::Phone && !d.name.trim().is_empty() {
        return d.name.clone();
    }
    match d.kind {
        OutputKind::Wired => "Wired headphones".into(),
        OutputKind::Usb => "USB audio".into(),
        OutputKind::Hdmi => "HDMI".into(),
        _ => "This phone".into(),
    }
}

/// Name and icon of the active output, derived from the same device list the sheet shows.
pub(crate) fn current() -> (String, &'static str) {
    let devs = outputs();
    let active = devs.iter().find(|d| d.active).or(devs.first());
    match active {
        Some(d) => (label_for(d), icon_for(d)),
        None => (label_for(&phone_fallback()), icon!("phone")),
    }
}

/// Name, icon, and whether it is another device (drawn in the accent colour).
type Entry = (String, &'static str, bool);

#[derive(Clone)]
struct CaptionSwap {
    cur: Entry,
    at: f64,
    /// On their way out: the entry, the height and alpha it left from, and when.
    out: Vec<(Entry, f32, f32, f64)>,
}

/// Icon and name, centred on `at`; crossfades cleanly when the active output changes. A tap opens the sheet.
/// `mirror`: the device being played on (name, icon), which replaces the local output.
pub fn caption(ui: &mut Ui, t: &Theme, at: Pos2, max_w: f32, mirror: Option<(String, &'static str)>) {
    caption_ex(ui, t, at, max_w, 1., false, mirror);
}

/// Left-aligned variant of [`caption`] at `scale` (used on tablet landscape so it matches the panel icons' weight).
pub fn caption_left(ui: &mut Ui, t: &Theme, left_mid: Pos2, max_w: f32, scale: f32, mirror: Option<(String, &'static str)>) {
    caption_ex(ui, t, left_mid, max_w, scale, true, mirror);
}

fn caption_ex(ui: &mut Ui, t: &Theme, at: Pos2, max_w: f32, scale: f32, left_align: bool, mirror: Option<(String, &'static str)>) {
    let ctx = ui.ctx().clone();
    let now = match mirror {
        Some((name, ic)) => (name, ic, true),
        None => {
            let (n, i) = current();
            (n, i, false)
        }
    };
    let time = ctx.input(|i| i.time);
    let swap_id = Id::NULL.with("output-cap-swap");
    let mut swap = ctx.data(|d| d.get_temp::<CaptionSwap>(swap_id)).unwrap_or_else(|| CaptionSwap { cur: now.clone(), at: time - 1.0, out: vec![] });
    let k = |t0: f64| if crate::gfx::reduced_motion() { 1.0 } else { ease_out(((time - t0) as f32 / 0.18).clamp(0.0, 1.0)) };
    if swap.cur != now {
        let p = k(swap.at);
        swap.out.push((std::mem::replace(&mut swap.cur, now), 4. * (1. - p), p, time));
        swap.at = time;
    }
    let p = k(swap.at);
    swap.out.retain(|o| k(o.3) < 1.);
    if p < 1. || !swap.out.is_empty() {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(swap_id, swap.clone()));

    let fs = 12. * scale;
    let ic_sz = 14. * scale;
    let icon_gap = 20. * scale;
    let f = font(fs);
    let w = text_w(ui.painter(), &swap.cur.0, f.clone()).min((max_w - 40. * scale).max(20.));
    let hit_r = if left_align {
        Rect::from_min_size(pos2(at.x - 10. * scale, at.y - 18. * scale), vec2(w + 42. * scale, 36. * scale))
    } else {
        Rect::from_center_size(at, vec2(w + 52. * scale, 32. * scale))
    };
    let hit = press(ui, "output-caption", hit_r);
    let gel = super::liquid::PressEffect::update(ui, &hit, 1.0);
    let body = gel.rect;
    let pill_a = gel.amount.max(if swap.cur.2 { 0.45 } else { 0.0 }).clamp(0.0, 1.0);
    if pill_a > 0.01 {
        let corner = crate::glass::capsule((body.width(), body.height()));
        super::liquid::surface(
            ui.painter(),
            t,
            body,
            corner,
            body.height() * 0.5,
            super::liquid::MaterialKind::Clear,
            pill_a,
            Some(&gel),
            None,
        );
    }

    let sf = font(fs * gel.scale);
    let clip = if left_align {
        Rect::from_min_size(pos2(body.min.x, body.center().y - 14. * scale * gel.scale), vec2(max_w * gel.scale, 28. * scale * gel.scale))
    } else {
        Rect::from_center_size(body.center(), vec2(max_w * gel.scale, 24. * scale * gel.scale))
    };
    let mut draw_entry = |name: &str, ic: &'static str, other: bool, dy: f32, alpha: f32| {
        if alpha <= 0.01 {
            return;
        }
        let ew = text_w(ui.painter(), name, sf.clone()).min((max_w - 40. * scale).max(20.) * gel.scale);
        let x = if left_align {
            body.min.x + 10. * scale * gel.scale
        } else {
            body.center().x - (ew + icon_gap * gel.scale) / 2.
        };
        let y = body.center().y + dy * gel.scale;
        let col = t.tm.gamma_multiply(alpha);
        let ic_col = if other { t.ax.gamma_multiply(alpha) } else { col };
        let prev_clip = ui.clip_rect();
        ui.set_clip_rect(prev_clip.intersect(clip));
        icon_scaled(ui, ic, pos2(x + (ic_sz * 0.5) * gel.scale, y), ic_sz, gel.scale, ic_col);
        trunc(&ui.painter().with_clip_rect(prev_clip.intersect(clip)), pos2(x + icon_gap * gel.scale, y), ew + 1., name, sf.clone(), col);
        ui.set_clip_rect(prev_clip);
    };

    for ((name, ic, other), dy, a, t0) in &swap.out {
        let q = k(*t0);
        draw_entry(name, ic, *other, eframe::egui::lerp(*dy..=-4., q), a * (1. - q));
    }
    draw_entry(&swap.cur.0, swap.cur.1, swap.cur.2, 4. * (1. - p), p);

    if hit.clicked() {
        #[cfg(target_os = "android")]
        crate::android::request_bt_permission();
        open(&ctx);
    }
}

/// Opens the audio output sheet.
pub fn open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(OPEN), true));
}

#[derive(Clone)]
struct TrackedDevice {
    dev: OutputDevice,
    present: bool,
    from: f32,
    t0: f64,
    vis: f32,
}

#[derive(Clone, Default)]
struct DeviceListAnim {
    was_open: bool,
    items: Vec<TrackedDevice>,
}

const ANIM_ID: &str = "output-dev-anim";
const ENTER_DUR: f32 = 0.32;
const EXIT_DUR: f32 = 0.26;

fn dev_ease(x: f32) -> f32 {
    bezier(0.3, 0.9, 0.25, 1., x)
}

/// Syncs `anim` with `devs`. While the sheet is open, newly added devices fade/expand in and
/// removed devices fade/collapse out; on the frame the sheet opens (or with reduced motion), it snaps cleanly.
fn sync_device_list(ctx: &Context, open: bool, devs: &[OutputDevice]) -> Vec<TrackedDevice> {
    let list_id = Id::NULL.with(ANIM_ID);
    let now = ctx.input(|i| i.time);
    let mut state = ctx.data(|d| d.get_temp::<DeviceListAnim>(list_id)).unwrap_or_default();
    let instant = (!state.was_open && open) || crate::gfx::reduced_motion();
    if open {
        state.was_open = true;
    }

    if instant {
        state.items = devs.iter().cloned().map(|dev| TrackedDevice { dev, present: true, from: 1.0, t0: f64::NEG_INFINITY, vis: 1.0 }).collect();
    } else {
        // Mark removed entries as exiting and update still-present ones.
        for item in &mut state.items {
            if let Some(cur) = devs.iter().find(|d| d.id == item.dev.id) {
                item.dev = cur.clone();
                if !item.present {
                    item.present = true;
                    item.from = item.vis;
                    item.t0 = now;
                }
            } else if item.present {
                item.present = false;
                item.dev.active = false;
                item.from = item.vis;
                item.t0 = now;
            }
        }
        // Insert newly arrived devices in their target order.
        for (idx, d) in devs.iter().enumerate() {
            if !state.items.iter().any(|it| it.dev.id == d.id) {
                let pos = devs[..idx]
                    .iter()
                    .rev()
                    .find_map(|prev| state.items.iter().position(|it| it.dev.id == prev.id).map(|p| p + 1))
                    .unwrap_or(0);
                state.items.insert(pos, TrackedDevice { dev: d.clone(), present: true, from: 0.0, t0: now, vis: 0.0 });
            }
        }
        let mut animating = false;
        for item in &mut state.items {
            let to = if item.present { 1.0 } else { 0.0 };
            let dur = if item.present { ENTER_DUR } else { EXIT_DUR };
            let k = ((now - item.t0) as f32 / dur).clamp(0.0, 1.0);
            item.vis = item.from + (to - item.from) * dev_ease(k);
            if k < 1.0 {
                animating = true;
            } else {
                item.vis = to;
            }
        }
        state.items.retain(|it| it.present || it.vis > 0.001);
        if animating {
            ctx.request_repaint();
        }
    }

    let out = state.items.clone();
    ctx.data_mut(|d| d.insert_temp(list_id, state));
    out
}

/// One 64 pt output device card with a crisp ease-out colour/opacity transition when active changes,
/// and smooth expand/collapse + fade when added or removed.
fn device_card(ui: &mut Ui, t: &Theme, id: Id, entry: &TrackedDevice, moving: bool) -> bool {
    let vis = entry.vis.clamp(0.0, 1.0);
    if vis <= 0.005 {
        return false;
    }
    let d = &entry.dev;
    let ctx = ui.ctx().clone();
    let slot_h = 64. * vis;
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), slot_h), Sense::hover());
    let hit = entry.present.then(|| press(ui, ("out-dev", d.id), slot));
    let gel = hit.as_ref().map(|h| super::liquid::PressEffect::update(ui, h, if d.active || !entry.present { 0.0 } else { 1.0 }));
    let a = ctx.calm_bool_ease(id.with(("a", d.id)), d.active, 0.16, ease_out);
    let content_a = ((vis - 0.15) / 0.85).clamp(0.0, 1.0);
    let enter_scale = 0.94 + 0.06 * vis;
    let base_slot = gel.map_or(slot, |g| g.rect);
    let draw_slot = if vis < 0.999 {
        Rect::from_center_size(base_slot.center(), base_slot.size() * enter_scale)
    } else {
        base_slot
    };
    let sc = gel.map_or(1.0, |g| g.scale) * enter_scale;
    let r = Rect::from_center_size(draw_slot.center(), vec2(draw_slot.width(), 64. * enter_scale * gel.map_or(1.0, |g| g.scale)));

    let prev_clip = ui.clip_rect();
    if vis < 0.999 {
        ui.set_clip_rect(prev_clip.intersect(slot));
    }
    let p = ui.painter().with_clip_rect(ui.clip_rect());

    let corner = 16. * (draw_slot.height() / 32.).min(1.);
    p.rect_filled(draw_slot, corner, t.tx.gamma_multiply((0.05 + 0.06 * a) * vis));
    if let Some(g) = gel {
        let hi_base = if super::player::has_backdrop(ui.ctx()) {
            if t.dark { eframe::egui::Color32::WHITE } else { eframe::egui::Color32::BLACK }
        } else {
            t.tx
        };
        let hi_a = (0.05 * g.hover + 0.08 * g.amount.max(0.0)) * (1. - a) * vis;
        if hi_a > 0.001 {
            p.rect_filled(draw_slot, corner, hi_base.gamma_multiply(hi_a));
        }
    }
    if content_a > 0.01 {
        let c = pos2(r.min.x + 34. * sc, r.center().y);
        p.circle_filled(c, 20. * sc, t.tx.gamma_multiply((0.08 + 0.08 * a) * content_a));
        icon_scaled(ui, icon_for(d), c, 19., sc, t.tx.gamma_multiply((0.70 + 0.30 * a) * content_a));

        let title = label_for(d);
        let (x, w) = (r.min.x + 68. * sc, r.width() - (68. + 44.) * sc);
        let title_y = r.center().y - 9. * a * sc;
        let title_font = if a > 0.5 { font_w(15. * sc, Weight::Semi) } else { font(15. * sc) };
        trunc(&p, pos2(x, title_y), w, &title, title_font, t.tx.gamma_multiply((0.85 + 0.15 * a) * content_a));
        if moving {
            spin(ui, t, pos2(r.max.x - 24. * sc, r.center().y), sc);
        }
        if a > 0.02 {
            trunc(&p, pos2(x, r.center().y + 11. * sc), w, "Playing here", font(12. * sc), t.tm.gamma_multiply(a * content_a));
            icon_scaled(ui, icon!("check"), pos2(r.max.x - 24. * sc, r.center().y), 16., sc, t.tx.gamma_multiply(a * content_a));
        }
    }
    ui.set_clip_rect(prev_clip);
    ui.add_space(6. * vis);
    entry.present && !d.active && hit.is_some_and(|h| h.clicked())
}

/// Where the check will be, while the music is still on its way.
fn spin(ui: &Ui, t: &Theme, at: Pos2, sc: f32) {
    crate::page::spinner(ui.painter(), at, 7. * sc, ui.input(|i| i.time) as f32, t.tx);
    ui.ctx().request_repaint();
}

/// One 64 pt action/info card (Cast, Audio quality).
fn card(ui: &mut Ui, t: &Theme, key: &str, ic: &'static str, title: &str, sub: &str, mark: Option<&'static str>, clickable: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
    let (hit, gel) = if clickable {
        let (h, g) = super::liquid::plain_press_button(ui, t, key, r, 16., t.tx.gamma_multiply(0.05), super::player::has_backdrop(ui.ctx()));
        (Some(h), Some(g))
    } else {
        ui.painter().rect_filled(r, 16., t.tx.gamma_multiply(0.05));
        (None, None)
    };
    let body = gel.map_or(r, |g| g.rect);
    let sc = gel.map_or(1.0, |g| g.scale);
    let c = pos2(body.min.x + 34. * sc, body.center().y);
    ui.painter().circle_filled(c, 20. * sc, t.tx.gamma_multiply(0.08));
    icon_scaled(ui, ic, c, 19., sc, t.tx.gamma_multiply(0.75));
    let (x, w) = (body.min.x + 68. * sc, body.width() - (68. + if mark.is_some() { 44. } else { 16. }) * sc);
    trunc(ui.painter(), pos2(x, body.center().y - 9. * sc), w, title, font(15. * sc), t.tx.gamma_multiply(0.88));
    trunc(ui.painter(), pos2(x, body.center().y + 11. * sc), w, sub, font(12. * sc), t.tm);
    if mark == Some(SPINNER) {
        spin(ui, t, pos2(body.max.x - 24. * sc, body.center().y), sc);
    } else if let Some(m) = mark {
        icon_scaled(ui, m, pos2(body.max.x - 24. * sc, body.center().y), 16., sc, t.tm);
    }
    ui.add_space(6.);
    hit.is_some_and(|h| h.clicked())
}

/// Call every frame.
pub fn show(ctx: &Context, t: &Theme, app: &mut App) {
    let id = Id::NULL.with(OPEN);
    let mut open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if !open && !sheet::visible(ctx, "output") {
        let list_id = Id::NULL.with(ANIM_ID);
        if ctx.data(|d| d.get_temp::<DeviceListAnim>(list_id).is_some_and(|s| s.was_open)) {
            ctx.data_mut(|d| {
                if let Some(mut s) = d.get_temp::<DeviceListAnim>(list_id) {
                    s.was_open = false;
                    d.insert_temp(list_id, s);
                }
            });
        }
        return;
    }
    let sheet_open = open;
    let quality = app.pl.quality_label().map(|q| q.1);
    let eq_sub = app.opts.eq_name();
    let (mut volume, mut picked, mut cast, mut eq_open) = (None, None, false, false);
    let (cards, mirrored) = (app.dev_cards(), app.pl.remote.is_some());
    let mut moved: Option<String> = None;
    let moving_here = app.moving_here();

    sheet::sheet(ctx, t, "output", &mut open, |ui| {
        let mut devs = outputs();
        // The output the music comes back to.
        let here = devs.iter().find(|d| d.active).map(|d| d.id);
        // Another device is the speaker: no local output is "playing here", and tapping one brings the music back.
        if mirrored {
            devs.iter_mut().for_each(|d| d.active = false);
        }
        let tracked = sync_device_list(ctx, sheet_open, &devs);
        ui.spacing_mut().item_spacing.y = 0.;
        sheet::title(ui, t, "Audio output");

        for entry in &tracked {
            if device_card(ui, t, id, entry, moving_here && here == Some(entry.dev.id)) {
                picked = Some(entry.dev.id);
            }
        }

        if !cards.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
            trunc(ui.painter(), pos2(r.min.x + 4., r.center().y + 4.), r.width(), "Your devices", font_w(12., Weight::Semi), t.tm);
            for c in &cards {
                let speaker = app.pl.remote.as_deref() == Some(&c.dev);
                let sub = if c.playing && !c.off { format!("Playing · {}", c.sub) } else { c.sub.clone() };
                let hit = ui.scope(|ui| {
                    ui.set_opacity(if c.off && !c.moving { 0.45 } else { 1. });
                    let mark = if c.moving { Some(SPINNER) } else { speaker.then_some(icon!("check")) };
                    card(ui, t, &format!("out-dev-{}", c.dev), c.icon(), &c.name, &sub, mark, !c.off && !speaker)
                });
                if hit.inner {
                    moved = Some(c.dev.clone());
                }
            }
            ui.add_space(6.);
        }

        let (name, of) = if cfg!(target_os = "ios") { ("AirPlay", "Speakers and TVs") } else { ("Cast", "TVs and speakers") };
        cast = card(ui, t, "out-cast", icon!("cast"), name, of, Some(icon!("fwd")), true);

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
        ui.painter().rect_filled(r, 16., t.tx.gamma_multiply(0.05));
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let shown_vol = if mirrored { app.volume } else { crate::player::sys_volume_display(ctx, "out-vol") };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let shown_vol = app.volume;
        let vol_ic = if shown_vol > 0.01 { icon!("vhi") } else { icon!("vlo") };
        icon(ui, vol_ic, pos2(r.min.x + 24., r.center().y), 18., t.tm);
        volume = if crate::phone::is_phone() && crate::glass::liquid_on() {
            let mut v = shown_vol;
            let slider_rect = Rect::from_min_max(pos2(r.min.x + 48., r.min.y + 8.), pos2(r.max.x - 18., r.max.y - 8.));
            super::liquid::slider(ui, t, "out-vol", slider_rect, &mut v, 0.0, 1.0, 0.0).then_some(v)
        } else {
            let track = Rect::from_min_max(pos2(r.min.x + 48., r.center().y - 3.5), pos2(r.max.x - 18., r.center().y + 3.5));
            crate::player::bar(ui, "out-vol", track, t.tx.gamma_multiply(0.22), t.tx, shown_vol, false, &[])
        };
        ui.add_space(6.);

        eq_open = card(ui, t, "out-eq", icon!("eq"), "Equalizer", &eq_sub, Some(icon!("fwd")), true);

        if let Some(q) = &quality {
            card(ui, t, "out-quality", icon!("aqs"), "Audio quality", q, None, false);
        }
    });

    #[cfg(any(target_os = "android", target_os = "ios"))]
    if !mirrored {
        crate::player::sys_volume_commit(ctx, "out-vol", volume);
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let volume = volume.filter(|_| mirrored);
    if let Some(v) = volume {
        app.volume = v;
        app.apply_volume();
    }
    if let Some(dev) = moved {
        haptic(Haptic::Tick);
        app.play_on(ctx, Some(dev));
    }
    if let Some(dev_id) = picked {
        haptic(Haptic::Tick);
        if mirrored {
            app.play_on(ctx, None);
        }
        #[cfg(target_os = "android")]
        {
            crate::android::select_output(Some(dev_id));
            app.set_output_id(ctx, Some(dev_id));
        }
        #[cfg(not(target_os = "android"))]
        let _ = dev_id;
    }
    if cast {
        haptic(Haptic::Tick);
        #[cfg(target_os = "android")]
        crate::android::open_cast();
        #[cfg(target_os = "ios")]
        crate::ios::airplay();
        open = false;
    }
    if eq_open {
        haptic(Haptic::Tick);
        super::eq_ui::open(ctx);
        open = false;
    }
    ctx.data_mut(|d| d.insert_temp(id, open));
}
