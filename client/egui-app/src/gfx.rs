//! Textures (placeholder art, header wash, blurred backdrop), icons, fonts and small paint helpers.

use crate::theme::{from_linear, linear, mix, oklab, Theme};
use std::collections::HashMap;
use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{
    self, load::{SizedTexture, TexturePoll}, text::LayoutJob, Align2, Color32, ColorImage, Context, CornerRadius, FontData, FontFamily, FontId, Image, Painter,
    Pos2, Rect, Response, Sense, TextFormat, TextureHandle, TextureId, TextureOptions, Ui,
};

// ---------- icons ----------

/// `icon!("play")` is a static URI into the compiled-in SVG set; draw with [`icon`].
macro_rules! icon {
    ($n:literal) => {
        concat!("bytes://icons/", $n, ".svg")
    };
}

const ICONS: &[(&str, &[u8])] = &[
    // The queue artwork under its own name, so a held sort button is not called "Queue".
    ("bytes://icons/sort.svg", include_bytes!("../assets/icons/que.svg")),
    ("bytes://icons/b-sliders.svg", include_bytes!("../assets/icons/b-sliders.svg")),
    ("bytes://icons/b-look.svg", include_bytes!("../assets/icons/b-look.svg")),
    ("bytes://icons/b-song.svg", include_bytes!("../assets/icons/b-song.svg")),
    ("bytes://icons/b-group.svg", include_bytes!("../assets/icons/b-group.svg")),
    ("bytes://icons/b-play.svg", include_bytes!("../assets/icons/b-play.svg")),
    ("bytes://icons/b-lyr.svg", include_bytes!("../assets/icons/b-lyr.svg")),
    ("bytes://icons/b-lib.svg", include_bytes!("../assets/icons/b-lib.svg")),
    ("bytes://icons/b-user.svg", include_bytes!("../assets/icons/b-user.svg")),
    ("bytes://icons/b-phone.svg", include_bytes!("../assets/icons/b-phone.svg")),
    ("bytes://icons/b-desktop.svg", include_bytes!("../assets/icons/b-desktop.svg")),
    ("bytes://icons/b-party.svg", include_bytes!("../assets/icons/b-party.svg")),
    ("bytes://icons/b-dir.svg", include_bytes!("../assets/icons/b-dir.svg")),
    ("bytes://icons/b-gear.svg", include_bytes!("../assets/icons/b-gear.svg")),
    ("bytes://icons/b-info.svg", include_bytes!("../assets/icons/b-info.svg")),
    ("bytes://icons/b-priv.svg", include_bytes!("../assets/icons/b-priv.svg")),
    ("bytes://icons/b-plus.svg", include_bytes!("../assets/icons/b-plus.svg")),
    ("bytes://icons/b-link.svg", include_bytes!("../assets/icons/b-link.svg")),
    ("bytes://icons/serafin-code.svg", include_bytes!("../assets/icons/serafin-code.svg")),
    ("bytes://icons/offcover.svg", include_bytes!("../assets/icons/offcover.svg")),
    ("bytes://icons/offcover-front.svg", include_bytes!("../assets/icons/offcover-front.svg")),
    ("bytes://icons/qmark.svg", include_bytes!("../assets/icons/qmark.svg")),
    ("bytes://icons/refresh.svg", include_bytes!("../assets/icons/refresh.svg")),
    ("bytes://icons/sparkle.svg", include_bytes!("../assets/icons/sparkle.svg")),
    ("bytes://icons/mplay.svg", include_bytes!("../assets/icons/mplay.svg")),
    ("bytes://icons/mnext.svg", include_bytes!("../assets/icons/mnext.svg")),
    ("bytes://icons/mnote.svg", include_bytes!("../assets/icons/mnote.svg")),
    ("bytes://icons/martist.svg", include_bytes!("../assets/icons/martist.svg")),
    ("bytes://icons/mopen.svg", include_bytes!("../assets/icons/mopen.svg")),
    ("bytes://icons/msave.svg", include_bytes!("../assets/icons/msave.svg")),
    ("bytes://icons/munsave.svg", include_bytes!("../assets/icons/munsave.svg")),
    ("bytes://icons/mtrash.svg", include_bytes!("../assets/icons/mtrash.svg")),
    ("bytes://icons/pencil.svg", include_bytes!("../assets/icons/pencil.svg")),
    ("bytes://icons/mlink.svg", include_bytes!("../assets/icons/mlink.svg")),
    ("bytes://icons/mgear.svg", include_bytes!("../assets/icons/mgear.svg")),
    ("bytes://icons/macct.svg", include_bytes!("../assets/icons/macct.svg")),
    ("bytes://icons/mkeys.svg", include_bytes!("../assets/icons/mkeys.svg")),
    ("bytes://icons/mspot.svg", include_bytes!("../assets/icons/mspot.svg")),
    ("bytes://icons/mpriv.svg", include_bytes!("../assets/icons/mpriv.svg")),
    ("bytes://icons/homef.svg", include_bytes!("../assets/icons/homef.svg")),
    ("bytes://icons/linkbrk.svg", include_bytes!("../assets/icons/linkbrk.svg")),
    ("bytes://icons/impf.svg", include_bytes!("../assets/icons/impf.svg")),
    ("bytes://icons/dirf.svg", include_bytes!("../assets/icons/dirf.svg")),
    ("bytes://icons/histf.svg", include_bytes!("../assets/icons/histf.svg")),
    ("bytes://icons/lyrf.svg", include_bytes!("../assets/icons/lyrf.svg")),
    ("bytes://icons/quef.svg", include_bytes!("../assets/icons/quef.svg")),
    ("bytes://icons/moon.svg", include_bytes!("../assets/icons/moon.svg")),
    ("bytes://icons/moonf.svg", include_bytes!("../assets/icons/moonf.svg")),
    ("bytes://icons/partyf.svg", include_bytes!("../assets/icons/partyf.svg")),
    ("bytes://icons/alb.svg", include_bytes!("../assets/icons/alb.svg")),
    ("bytes://icons/aqh.svg", include_bytes!("../assets/icons/aqh.svg")),
    ("bytes://icons/aqs.svg", include_bytes!("../assets/icons/aqs.svg")),
    ("bytes://icons/back.svg", include_bytes!("../assets/icons/back.svg")),
    ("bytes://icons/revert.svg", include_bytes!("../assets/icons/revert.svg")),
    ("bytes://icons/bell.svg", include_bytes!("../assets/icons/bell.svg")),
    ("bytes://icons/explicit.svg", include_bytes!("../assets/icons/explicit.svg")),
    ("bytes://icons/lock.svg", include_bytes!("../assets/icons/lock.svg")),
    ("bytes://icons/party.svg", include_bytes!("../assets/icons/party.svg")),
    ("bytes://icons/crown.svg", include_bytes!("../assets/icons/crown.svg")),
    ("bytes://icons/group.svg", include_bytes!("../assets/icons/group.svg")),
    ("bytes://icons/gear.svg", include_bytes!("../assets/icons/gear.svg")),
    ("bytes://icons/moon.svg", include_bytes!("../assets/icons/moon.svg")),
    ("bytes://icons/phone.svg", include_bytes!("../assets/icons/phone.svg")),
    ("bytes://icons/desktop.svg", include_bytes!("../assets/icons/desktop.svg")),
    ("bytes://icons/fish.svg", include_bytes!("../assets/icons/fish.svg")),
    ("bytes://icons/headphones.svg", include_bytes!("../assets/icons/headphones.svg")),
    ("bytes://icons/cast.svg", include_bytes!("../assets/icons/cast.svg")),
    ("bytes://icons/bluetooth.svg", include_bytes!("../assets/icons/bluetooth.svg")),
    ("bytes://icons/speaker.svg", include_bytes!("../assets/icons/speaker.svg")),
    ("bytes://icons/earbuds.svg", include_bytes!("../assets/icons/earbuds.svg")),
    ("bytes://icons/usb.svg", include_bytes!("../assets/icons/usb.svg")),
    ("bytes://icons/tv.svg", include_bytes!("../assets/icons/tv.svg")),
    ("bytes://icons/car.svg", include_bytes!("../assets/icons/car.svg")),
    ("bytes://icons/eq.svg", include_bytes!("../assets/icons/eq.svg")),
    ("bytes://icons/col.svg", include_bytes!("../assets/icons/col.svg")),
    ("bytes://icons/colr.svg", include_bytes!("../assets/icons/colr.svg")),
    ("bytes://icons/cdown.svg", include_bytes!("../assets/icons/cdown.svg")),
    ("bytes://icons/expand.svg", include_bytes!("../assets/icons/expand.svg")),
    ("bytes://icons/shrink.svg", include_bytes!("../assets/icons/shrink.svg")),
    ("bytes://icons/sliders.svg", include_bytes!("../assets/icons/sliders.svg")),
    ("bytes://icons/dir.svg", include_bytes!("../assets/icons/dir.svg")),
    ("bytes://icons/ff.svg", include_bytes!("../assets/icons/ff.svg")),
    ("bytes://icons/fwd.svg", include_bytes!("../assets/icons/fwd.svg")),
    ("bytes://icons/grip.svg", include_bytes!("../assets/icons/grip.svg")),
    ("bytes://icons/hist.svg", include_bytes!("../assets/icons/hist.svg")),
    ("bytes://icons/home.svg", include_bytes!("../assets/icons/home.svg")),
    ("bytes://icons/imp.svg", include_bytes!("../assets/icons/imp.svg")),
    ("bytes://icons/inf.svg", include_bytes!("../assets/icons/inf.svg")),
    ("bytes://icons/pause.svg", include_bytes!("../assets/icons/pause.svg")),
    ("bytes://icons/lib.svg", include_bytes!("../assets/icons/lib.svg")),
    ("bytes://icons/lyrtile.svg", include_bytes!("../assets/icons/lyrtile.svg")),
    ("bytes://icons/quetile.svg", include_bytes!("../assets/icons/quetile.svg")),
    ("bytes://icons/viztile.svg", include_bytes!("../assets/icons/viztile.svg")),
    ("bytes://icons/playblur.svg", include_bytes!("../assets/icons/playblur.svg")),
    ("bytes://icons/pauseblur.svg", include_bytes!("../assets/icons/pauseblur.svg")),
    ("bytes://icons/lyr.svg", include_bytes!("../assets/icons/lyr.svg")),
    ("bytes://icons/more.svg", include_bytes!("../assets/icons/more.svg")),
    ("bytes://icons/menu.svg", include_bytes!("../assets/icons/menu.svg")),
    ("bytes://icons/pin.svg", include_bytes!("../assets/icons/pin.svg")),
    ("bytes://icons/pl.svg", include_bytes!("../assets/icons/pl.svg")),
    ("bytes://icons/play.svg", include_bytes!("../assets/icons/play.svg")),
    ("bytes://icons/que.svg", include_bytes!("../assets/icons/que.svg")),
    ("bytes://icons/rep.svg", include_bytes!("../assets/icons/rep.svg")),
    ("bytes://icons/rep1.svg", include_bytes!("../assets/icons/rep1.svg")),
    ("bytes://icons/rw.svg", include_bytes!("../assets/icons/rw.svg")),
    ("bytes://icons/serafin.svg", include_bytes!("../assets/logo/serafin.svg")),
    ("bytes://icons/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("bytes://icons/sorder.svg", include_bytes!("../assets/icons/sorder.svg")),
    ("bytes://icons/stitle.svg", include_bytes!("../assets/icons/stitle.svg")),
    ("bytes://icons/slength.svg", include_bytes!("../assets/icons/slength.svg")),
    ("bytes://icons/aup.svg", include_bytes!("../assets/icons/aup.svg")),
    ("bytes://icons/adown.svg", include_bytes!("../assets/icons/adown.svg")),
    ("bytes://icons/shuf.svg", include_bytes!("../assets/icons/shuf.svg")),
    ("bytes://icons/radio.svg", include_bytes!("../assets/icons/radio.svg")),
    ("bytes://icons/viz.svg", include_bytes!("../assets/icons/viz.svg")),
    ("bytes://icons/song.svg", include_bytes!("../assets/icons/song.svg")),
    ("bytes://icons/star.svg", include_bytes!("../assets/icons/star.svg")),
    ("bytes://icons/starf.svg", include_bytes!("../assets/icons/starf.svg")),
    ("bytes://icons/vhi.svg", include_bytes!("../assets/icons/vhi.svg")),
    ("bytes://icons/vmute.svg", include_bytes!("../assets/icons/vmute.svg")),
    ("bytes://icons/vlo.svg", include_bytes!("../assets/icons/vlo.svg")),
    ("bytes://icons/check.svg", include_bytes!("../assets/icons/check.svg")),
    ("bytes://icons/grid.svg", include_bytes!("../assets/icons/grid.svg")),
    ("bytes://icons/vc.svg", include_bytes!("../assets/icons/vc.svg")),
    ("bytes://icons/vg.svg", include_bytes!("../assets/icons/vg.svg")),
    ("bytes://icons/vl.svg", include_bytes!("../assets/icons/vl.svg")),
    ("bytes://icons/src-youtube.svg", include_bytes!("../assets/sources/youtube.svg")),
    ("bytes://icons/src-jellyfin.svg", include_bytes!("../assets/sources/jellyfin.svg")),
    ("bytes://icons/src-navidrome.svg", include_bytes!("../assets/sources/navidrome.svg")),
    ("bytes://icons/src-soundcloud.svg", include_bytes!("../assets/sources/soundcloud.svg")),
    ("bytes://icons/src-bandcamp.svg", include_bytes!("../assets/sources/bandcamp.svg")),
    ("bytes://icons/src-generic.svg", include_bytes!("../assets/sources/generic.svg")),
    ("bytes://icons/src-youtube-color.svg", include_bytes!("../assets/sources/youtube-color.svg")),
    ("bytes://icons/src-jellyfin-color.svg", include_bytes!("../assets/sources/jellyfin-color.svg")),
    ("bytes://icons/src-navidrome-color.svg", include_bytes!("../assets/sources/navidrome-color.svg")),
    ("bytes://icons/src-soundcloud-color.svg", include_bytes!("../assets/sources/soundcloud-color.svg")),
    ("bytes://icons/src-bandcamp-color.svg", include_bytes!("../assets/sources/bandcamp-color.svg")),
    ("bytes://icons/src-spotify-color.svg", include_bytes!("../assets/sources/spotify-color.svg")),
    ("bytes://icons/x.svg", include_bytes!("../assets/icons/x.svg")),
    ("bytes://icons/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    ("bytes://icons/vid.svg", include_bytes!("../assets/icons/vid.svg")),
    ("bytes://icons/vidoff.svg", include_bytes!("../assets/icons/vidoff.svg"))
];

/// Allo axes besides weight (wght 100..900 is set per entry below). opsz 9..32; egui can't auto-size it, so pick one, and
/// the tighter cut for `Weight::Display`.
const ALLO_OPSZ: f32 = 9.;

pub fn install(ctx: &Context) {
    ctx.add_plugin(BlurFeed);
    egui_extras::install_image_loaders(ctx);
    crate::covers::install(ctx);
    crate::svg::install(ctx);
    for (uri, bytes) in ICONS {
        ctx.include_bytes(*uri, *bytes);
    }
    set_fonts(ctx, "");
    // In place of eframe's own, which is turned off where the window is made.
    ctx.add_font_provider(crate::fonts::system());
    ctx.add_font_provider(std::sync::Arc::new(crate::fonts::AnyFont::new()));
    #[cfg(target_os = "ios")]
    ctx.add_glyph_rasterizer(crate::ios::rasterizer());
}

fn system_cjk() -> Option<&'static std::sync::Arc<FontData>> {
    static CJK: std::sync::OnceLock<Option<std::sync::Arc<FontData>>> = std::sync::OnceLock::new();
    CJK.get_or_init(|| {
        ["/system/fonts/NotoSansCJK-Regular.ttc", "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"]
            .iter().find_map(|p| std::fs::File::open(p).ok())
            // Mapped, not read: the ~20 MB font stays file-backed and only the pages of glyphs actually drawn become resident.
            // Leaked because the font lives for the whole process.
            .and_then(|f| unsafe { memmap2::Mmap::map(&f) }.ok())
            .map(|m| FontData::from_static(&Box::leak(Box::new(m))[..]).into())
    }).as_ref()
}

/// Allo (bundled default) in every weight, with the installed font called `user` (if any) ahead of it; the default fonts stay as glyph fallback.
/// Returns false when no installed font has that family name (the UI then keeps Allo).
pub fn set_fonts(ctx: &Context, user: &str) -> bool {
    let mut defs = egui::FontDefinitions::default();
    let fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    // One font entry per weight so FontId can pick weight through its family.
    let weights = [("400", 400., FontFamily::Proportional), ("500", 500., w(Weight::Medium)), ("600", 600., w(Weight::Semi)), ("650", 650., w(Weight::Bold)), ("800", 800., w(Weight::Extra)), ("display", 650., w(Weight::Display))];
    let user = user.trim();
    let mut ok = true;
    // Japanese glyphs Allo lacks, in a rounded face that suits it.
    defs.font_data.insert("kosugi".into(), FontData::from_static(include_bytes!("../assets/fonts/KosugiMaru-Regular.ttf")).into());
    // Hangul and the rest of CJK: the bundled fonts have none, so use the system's Noto CJK when there is one (always on Android).
    let cjk = system_cjk();
    if let Some(d) = cjk { defs.font_data.insert("cjk".into(), d.clone()); }
    #[cfg(not(target_os = "android"))]
    let mut font_lookup = (!user.is_empty()).then(|| {
        use fontique::{Collection, CollectionOptions, SourceCache};
        (Collection::new(CollectionOptions { shared: false, system_fonts: true }), SourceCache::new(Default::default()))
    });
    for (tag, wght, fam) in weights {
        // The installed face closest to this weight (a variable font is also set to it); the same family for every weight of the UI.
        #[cfg(not(target_os = "android"))]
        let mine = font_lookup.as_mut().and_then(|(coll, cache)| {
            use fontique::{QueryFamily, QueryStatus};
            let mut q = coll.query(cache);
            q.set_families([QueryFamily::Named(user)]);
            q.set_attributes(fontique::Attributes::new(fontique::FontWidth::NORMAL, fontique::FontStyle::Normal, fontique::FontWeight::new(wght)));
            let mut out = None;
            q.matches_with(|f| {
                let d = FontData { index: f.index, ..FontData::from_owned(f.blob.as_ref().to_vec()) };
                out = Some(d.tweak(egui::FontTweak { coords: VariationCoords::new([(b"wght", wght)]), ..Default::default() }));
                QueryStatus::Stop
            });
            out
        });
        #[cfg(target_os = "android")]
        let mine: Option<FontData> = None;
        ok &= mine.is_some() || user.is_empty();
        let data = FontData::from_static(include_bytes!("../assets/fonts/AlloVariable-Round60.ttf"))
            .tweak(egui::FontTweak { coords: VariationCoords::new([(b"wght", wght), (b"opsz", if tag == "display" { 32. } else { ALLO_OPSZ })]), ..Default::default() });
        defs.font_data.insert(format!("allo-{tag}"), data.into());
        let mut list = vec![];
        if let Some(d) = mine {
            defs.font_data.insert(format!("user-{tag}"), d.into());
            list.push(format!("user-{tag}"));
        }
        list.push(format!("allo-{tag}"));
        list.push("kosugi".into());
        if cjk.is_some() { list.push("cjk".into()); }
        list.extend(fallback.iter().cloned());
        defs.families.insert(fam, list);
    }
    ctx.set_fonts(defs);
    ok
}

#[derive(Clone, Copy)]
pub enum Weight {
    Medium,
    Semi,
    Bold,
    Extra,
    /// Bold in the cut drawn for large sizes, from about 30 up.
    Display,
}

fn w(weight: Weight) -> FontFamily {
    FontFamily::Name(match weight { Weight::Medium => "w500", Weight::Semi => "w600", Weight::Bold => "w650", Weight::Extra => "w800", Weight::Display => "display" }.into())
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn font_w(size: f32, weight: Weight) -> FontId {
    FontId::new(size, w(weight))
}

/// Standard ease-out for hover/fade transitions (egui's default animate_* is linear).
pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

static REDUCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The "Reduce motion" preference; `METROLIST_REDUCE_MOTION` forces it on.
pub fn set_reduced_motion(on: bool) {
    REDUCED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// True when motion should be skipped: the preference, or `METROLIST_REDUCE_MOTION` set.
pub fn reduced_motion() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    #[cfg(target_os = "ios")]
    if crate::ios::system_still() {
        return true;
    }
    REDUCED.load(std::sync::atomic::Ordering::Relaxed) || *ENV.get_or_init(|| std::env::var_os("METROLIST_REDUCE_MOTION").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Gentle ease-out (`cubic-bezier(0.22, 1, 0.36, 1)`) for slides that should settle softly.
pub fn ease_out_soft(t: f32) -> f32 {
    bezier(0.22, 1., 0.36, 1., t)
}

/// CSS-style cubic-bezier easing (Compose `CubicBezierEasing`): finds the curve parameter whose x is `t`, returns its y.
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let at = |a: f32, b: f32, s: f32| 3. * a * s * (1. - s).powi(2) + 3. * b * s * s * (1. - s) + s * s * s;
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let m = (lo + hi) / 2.;
        if at(x1, x2, m) < t { lo = m } else { hi = m }
    }
    at(y1, y2, (lo + hi) / 2.)
}

/// (from, to, start time, duration). The duration is kept: a reversal may ask for another one.
type Tween = (f32, f32, f64, f32);

/// Tween toward `target` over `secs` with `ease`; a new target starts from the value on screen, so it is interruptible.
pub fn tween(ctx: &Context, id: egui::Id, target: f32, secs: f32, ease: impl Fn(f32) -> f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let (mut from, to, mut t0, mut dur) = ctx.data(|d| d.get_temp::<Tween>(id)).unwrap_or((target, target, f64::NEG_INFINITY, secs));
    let k = |t0: f64, dur: f32| if dur <= 0. { 1. } else { ((now - t0) / dur as f64).clamp(0., 1.) as f32 };
    if to != target {
        (from, t0, dur) = (egui::lerp(from..=to, ease(k(t0, dur))), now, secs);
    }
    // A jump leaves nothing to resume once `secs` is back.
    if secs <= 0. {
        (from, dur) = (target, 0.);
    }
    ctx.data_mut(|d| d.insert_temp::<Tween>(id, (from, target, t0, dur)));
    if k(t0, dur) < 1. {
        ctx.request_repaint();
    }
    egui::lerp(from..=target, ease(k(t0, dur)))
}

/// Puts a [`tween`] at rest on `v`, so the next target animates from there.
pub fn tween_set(ctx: &Context, id: egui::Id, v: f32) {
    ctx.data_mut(|d| d.insert_temp::<Tween>(id, (v, v, f64::NEG_INFINITY, 0.)));
}

/// Where the [`tween`] `id` is heading, if it has run.
pub fn tween_target(ctx: &Context, id: egui::Id) -> Option<f32> {
    ctx.data(|d| d.get_temp::<Tween>(id)).map(|t| t.1)
}

/// A crossfade that takes a new picture at any point: each comes in over whatever is on screen, so nothing jumps.
/// Bottom first: the picture, and when it started coming in.
#[derive(Clone, Default)]
pub struct Dissolve(Vec<(Option<String>, f64)>);

impl Dissolve {
    /// The newest picture.
    pub fn top(&self) -> Option<&str> {
        self.0.last()?.0.as_deref()
    }

    /// Starts over on `url`, with no crossfade.
    pub fn snap(&mut self, url: Option<String>) {
        self.0 = vec![(url, f64::NEG_INFINITY)];
    }

    /// Brings `url` in over what is there. No picture at all just replaces it.
    pub fn show(&mut self, url: Option<String>, now: f64) {
        if url.is_none() {
            self.snap(url);
        } else if self.top() != url.as_deref() {
            self.0.push((url, now));
        }
    }

    /// Bottom first, with how far each has come in (0..=1, not eased). Forgets what a finished one hides.
    pub fn layers(&mut self, ctx: &Context, secs: f32) -> Vec<(Option<String>, f32)> {
        let now = ctx.input(|i| i.time);
        // A time still to come is from another window's clock: that fade is long over.
        let k = |t0: f64| if secs <= 0. || t0 > now { 1. } else { ((now - t0) / secs as f64).min(1.) as f32 };
        if let Some(i) = self.0.iter().rposition(|p| k(p.1) >= 1.) {
            self.0.drain(..i);
        }
        if self.0.iter().any(|p| k(p.1) < 1.) {
            ctx.request_repaint();
        }
        self.0.iter().map(|p| (p.0.clone(), k(p.1))).collect()
    }
}

// Drag-to-reorder parts shared by the settings' ranked lists and the queue.

/// Where row `i` sits once row `from` has been moved to `to`.
pub fn shifted(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        to
    } else if from < i && i <= to {
        i - 1
    } else if to <= i && i < from {
        i + 1
    } else {
        i
    }
}

/// A row's animated position: follows the pointer exactly while `held`, otherwise slides (or settles after release) to `target`.
pub fn slide(ctx: &Context, id: egui::Id, target: f32, held: bool) -> f32 {
    tween(ctx, id, target, if held || reduced_motion() { 0. } else { 0.16 }, ease_out)
}

/// Blur strengths (sigma in points) that get a texture; anything between two of them crossfades. 0 is the plain text.
const BLUR_LEVELS: [f32; 4] = [0., 1., 1.7, 2.4];

/// A blurred galley: its texture, and where that sits (physical pixels) relative to the text's position.
#[derive(Clone)]
struct Blurred {
    tex: egui::TextureHandle,
    at: egui::Vec2,
    size: egui::Vec2,
    used: u64,
    /// The exact layout it was made from (wrap width and fonts included).
    full: u64,
}

type BlurCache = std::sync::Arc<std::sync::Mutex<BlurStore>>;
/// A line's identity (its text and formats, not its wrap width) and a strength level.
type BlurKey = (u64, usize);
type BlurDone = (BlurKey, u64, Option<(ColorImage, egui::Vec2, egui::Vec2)>);

struct AlphaAtlas {
    size: [usize; 2],
    alpha: Vec<u8>,
}

impl AlphaAtlas {
    #[cfg(test)]
    fn from_color(img: &ColorImage) -> Self {
        Self { size: img.size, alpha: img.pixels.iter().map(|p| p.a()).collect() }
    }
}

enum ToBlur {
    /// A change to the font atlas (only the alpha channel), for the thread's own copy of it.
    Atlas(Option<[usize; 2]>, [usize; 2], Vec<u8>),
    Line(BlurKey, u64, std::sync::Arc<egui::Galley>, f32),
}

#[derive(Default)]
struct BlurStore {
    /// One texture per line and level: a newer layout of the line replaces the older.
    lines: std::collections::HashMap<BlurKey, Blurred>,
    /// At most one job per line and level, so a resize can't queue one per frame.
    pending: std::collections::HashSet<BlurKey>,
    /// Lines asked for this pass, sent once its new glyphs have been.
    queued: Vec<ToBlur>,
    thread: Option<(std::sync::mpsc::Sender<ToBlur>, std::sync::mpsc::Receiver<BlurDone>)>,
}

fn blur_cache(ctx: &Context) -> BlurCache {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<BlurCache>(egui::Id::unique("blur-cache")).clone())
}

fn apply_delta(atlas: &mut Option<AlphaAtlas>, pos: Option<[usize; 2]>, size: [usize; 2], alpha: Vec<u8>) {
    match (pos, atlas) {
        (None, atlas) => *atlas = Some(AlphaAtlas { size, alpha }),
        (Some([x, y]), Some(atlas)) => {
            let [w, h] = size;
            for row in 0..h {
                let at = (y + row) * atlas.size[0] + x;
                atlas.alpha[at..at + w].copy_from_slice(&alpha[row * w..(row + 1) * w]);
            }
        }
        (Some(_), None) => {}
    }
}

/// Blurring a big line takes several milliseconds, so it happens off the UI thread. The thread follows the font atlas from
/// egui's texture updates: copying the whole atlas out of egui took 14 ms on a phone.
fn blur_thread() -> (std::sync::mpsc::Sender<ToBlur>, std::sync::mpsc::Receiver<BlurDone>) {
    let (jobs, rx) = std::sync::mpsc::channel::<ToBlur>();
    let (tx, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut atlas = None;
        for job in rx {
            match job {
                ToBlur::Atlas(pos, size, alpha) => apply_delta(&mut atlas, pos, size, alpha),
                ToBlur::Line(key, full, g, sigma) => {
                    let made = atlas.as_ref().and_then(|a| blur_image(&g, a, g.pixels_per_point, sigma));
                    if tx.send((key, full, made)).is_err() {
                        break;
                    }
                    // Not a `Context` of its own: that one owns this thread's channel, and neither would ever be freed.
                    crate::tray::wake();
                }
            }
        }
    });
    (jobs, done)
}

/// Feeds the blur thread at the end of every pass. It has to see the atlas from the first one.
struct BlurFeed;

impl egui::Plugin for BlurFeed {
    fn debug_name(&self) -> &'static str {
        "blur-feed"
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut egui::FullOutput) {
        let now = ctx.cumulative_pass_nr();
        let cache = blur_cache(ctx);
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        let BlurStore { lines, queued, thread, .. } = &mut *cache;
        if now % 120 == 0 && !lines.is_empty() {
            lines.retain(|_, e| now.saturating_sub(e.used) < 600);
        }
        let (jobs, _) = thread.get_or_insert_with(blur_thread);
        for (id, deltas) in output.textures_delta.set.iter() {
            if *id == TextureId::default() {
                for d in deltas {
                    let egui::ImageData::Color(img) = &d.image;
                    let alpha = img.pixels.iter().map(|p| p.a()).collect();
                    let _ = jobs.send(ToBlur::Atlas(d.pos, img.size, alpha));
                }
            }
        }
        for job in queued.drain(..) {
            let _ = jobs.send(job);
        }
    }
}

/// Separable Gaussian blur of a `w`-wide coverage image, treating everything outside it as empty.
fn gaussian(src: &[f32], w: usize, sigma: f32) -> Vec<f32> {
    let h = src.len() / w;
    let r = (3. * sigma).ceil() as usize;
    let mut k: Vec<f32> = (0..=2 * r).map(|i| (-(i as f32 - r as f32).powi(2) / (2. * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    // `len` samples `step` apart, in `lines` runs `stride` apart: rows, then columns.
    let pass = |src: &[f32], len: usize, lines: usize, step: usize, stride: usize| {
        let mut out = vec![0.; src.len()];
        for l in 0..lines {
            for i in 0..len {
                let v = src[l * stride + i * step];
                // Spreading from set pixels skips the empty space around text.
                if v > 0. {
                    for t in i.saturating_sub(r)..(i + r + 1).min(len) {
                        out[l * stride + t * step] += v * k[t + r - i];
                    }
                }
            }
        }
        out
    };
    let across = pass(src, w, h, 1, w);
    pass(&across, h, w, w, 1)
}

/// The galley's glyphs from the font atlas as blurred white coverage; `sigma` is in physical pixels. Stronger blurs are built
/// at half size, which the sampler stretches back. Returns the image, its offset and its size in physical pixels.
fn blur_image(g: &egui::Galley, atlas: &AlphaAtlas, ppp: f32, sigma: f32) -> Option<(ColorImage, egui::Vec2, egui::Vec2)> {
    if !g.mesh_bounds.is_positive() {
        return None;
    }
    let d: usize = if sigma >= 2. { 2 } else { 1 };
    let pad = (3. * sigma).ceil();
    let min = (g.mesh_bounds.min.to_vec2() * ppp).floor() - egui::Vec2::splat(pad);
    let max = (g.mesh_bounds.max.to_vec2() * ppp).ceil() + egui::Vec2::splat(pad);
    let (w, h) = (((max.x - min.x) as usize).div_ceil(d), ((max.y - min.y) as usize).div_ceil(d));
    let (fw, fh) = (w * d, h * d);
    let mut cov = vec![0f32; fw * fh];
    let [aw, ah] = atlas.size;
    for row in &g.rows {
        // Four corners per glyph: left top, right top, left bottom, right bottom. Italics shear the top edge.
        for q in row.visuals.mesh.vertices[row.visuals.glyph_vertex_range.clone()].chunks_exact(4) {
            let at = |i: usize| (row.pos.to_vec2() + q[i].pos.to_vec2()) * ppp - min;
            let (tl, tr, bl) = (at(0), at(1), at(2));
            let (qw, qh) = (tr.x - tl.x, bl.y - tl.y);
            if qw <= 0. || qh <= 0. {
                continue;
            }
            let (uv0, uv1) = (q[0].uv, q[3].uv);
            for y in tl.y.round().max(0.) as usize..(bl.y.round().max(0.) as usize).min(fh) {
                let ty = (y as f32 + 0.5 - tl.y) / qh;
                let left = tl.x + (bl.x - tl.x) * ty;
                for x in left.round().max(0.) as usize..((left + qw).round().max(0.) as usize).min(fw) {
                    let tx = (x as f32 + 0.5 - left) / qw;
                    let u = ((uv0.x + (uv1.x - uv0.x) * tx) as usize).min(aw - 1);
                    let v = ((uv0.y + (uv1.y - uv0.y) * ty) as usize).min(ah - 1);
                    let c = &mut cov[y * fw + x];
                    *c += atlas.alpha[v * aw + u] as f32 / 255. * (1. - *c);
                }
            }
        }
    }
    if d > 1 {
        cov = (0..w * h).map(|i| {
            let (x, y) = (i % w * d, i / w * d);
            (0..d * d).map(|k| cov[(y + k / d) * fw + x + k % d]).sum::<f32>() / (d * d) as f32
        }).collect();
    }
    let px = gaussian(&cov, w, sigma / d as f32).into_iter().map(|v| Color32::from_white_alpha((v * 255.).round() as u8)).collect();
    Some((ColorImage::new([w, h], px), min, egui::vec2(fw as f32, fh as f32)))
}

/// Paints a galley blurred by `sigma` points. Each galley is blurred once per strength into a cached texture, so a frame
/// costs a quad (two while crossfading between strengths).
pub fn blur_galley(p: &Painter, g: &std::sync::Arc<egui::Galley>, pos: Pos2, rgb: Color32, a: f32, sigma: f32) {
    let top = BLUR_LEVELS.len() - 1;
    let sigma = sigma.clamp(0., BLUR_LEVELS[top]);
    let hi = BLUR_LEVELS.iter().position(|l| *l >= sigma).unwrap_or(top).max(1);
    let k = (sigma - BLUR_LEVELS[hi - 1]) / (BLUR_LEVELS[hi] - BLUR_LEVELS[hi - 1]);
    let a = a.min(0.98);
    for (level, share) in [(hi - 1, 1. - k), (hi, k)] {
        if share <= 0.01 {
            continue;
        }
        // The two layers together composite to `a`.
        let color = rgb.gamma_multiply(1. - (1. - a).powf(share));
        if level == 0 {
            p.galley_with_override_text_color(pos, g.clone(), color);
        } else {
            blurred(p, g, pos, color, level);
        }
    }
}

/// The cached blurred texture of a galley at a strength level, with its offset and size in physical pixels. While that
/// level is still being made (or remade for a new wrap width), the nearest one there is; `None` before any.
fn blur_texture(p: &Painter, g: &std::sync::Arc<egui::Galley>, level: usize) -> Option<(egui::TextureId, egui::Vec2, egui::Vec2)> {
    use std::hash::BuildHasher;
    let ctx = p.ctx();
    let (ppp, now) = (ctx.pixels_per_point(), ctx.cumulative_pass_nr());
    let h = std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default();
    let key = (h.hash_one((&g.job.text, &g.job.sections, ppp.to_bits())), level);
    // The bounds tell apart the same text set in a different font.
    let b = g.mesh_bounds;
    let full = h.hash_one((&*g.job, [ppp, b.min.x, b.min.y, b.max.x, b.max.y].map(f32::to_bits)));
    let cache = blur_cache(ctx);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let BlurStore { lines, pending, queued, thread } = &mut *cache;
    for (k, made_for, made) in thread.iter().flat_map(|t| t.1.try_iter()) {
        pending.remove(&k);
        if let Some((image, at, size)) = made {
            // Lines not drawn for a while (an old song) give their textures back.
            lines.retain(|_, e| now.saturating_sub(e.used) < 600);
            let tex = ctx.load_texture("blurred-line", image, egui::TextureOptions::LINEAR);
            lines.insert(k, Blurred { tex, at, size, used: now, full: made_for });
        }
    }
    // A layout that changed while its job ran is queued again here, as it is by then.
    if lines.get(&key).is_none_or(|e| e.full != full) && pending.insert(key) {
        queued.push(ToBlur::Line(key, full, g.clone(), BLUR_LEVELS[level] * ppp));
    }
    let near = (1..BLUR_LEVELS.len()).filter(|&l| lines.contains_key(&(key.0, l))).min_by_key(|l| l.abs_diff(level))?;
    let e = lines.get_mut(&(key.0, near))?;
    e.used = now;
    Some((e.tex.id(), e.at, e.size))
}

/// Paints a galley's cached blur at one strength level.
pub fn blurred(p: &Painter, g: &std::sync::Arc<egui::Galley>, pos: Pos2, color: Color32, level: usize) {
    // Nothing made yet: the sharp text, fainter, stands in for a few frames.
    let Some((tex, at, size)) = blur_texture(p, g, level) else { return p.galley_with_override_text_color(pos, g.clone(), color.gamma_multiply(0.7)) };
    let ppp = p.ctx().pixels_per_point();
    // Snapped to the pixel grid like the sharp text, so the two line up while crossfading.
    let min = (pos.to_vec2() * ppp).round() + at;
    let rect = Rect::from_min_size((min / ppp).to_pos2(), size / ppp);
    p.image(tex, rect, Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)), color);
}

/// The strongest blur of `g` as a glow, faded left to right by `mask(x)` (x in points from `pos`, result 0..=1).
fn glow_wiped(p: &Painter, g: &std::sync::Arc<egui::Galley>, pos: Pos2, color: Color32, mask: impl Fn(f32) -> f32) {
    const COLS: usize = 10;
    let Some((tex, at, size)) = blur_texture(p, g, BLUR_LEVELS.len() - 1) else { return };
    let ppp = p.ctx().pixels_per_point();
    let min = (pos.to_vec2() * ppp).round() + at;
    let rect = Rect::from_min_size((min / ppp).to_pos2(), size / ppp);
    let mut m = egui::Mesh::with_texture(tex);
    for i in 0..=COLS {
        let u = i as f32 / COLS as f32;
        let x = rect.min.x + rect.width() * u;
        let c = color.gamma_multiply(mask(x - pos.x).clamp(0., 1.));
        m.vertices.push(egui::epaint::Vertex { pos: egui::pos2(x, rect.min.y), uv: egui::pos2(u, 0.), color: c });
        m.vertices.push(egui::epaint::Vertex { pos: egui::pos2(x, rect.max.y), uv: egui::pos2(u, 1.), color: c });
        if i > 0 {
            let k = 2 * i as u32;
            m.indices.extend([k - 2, k - 1, k, k - 1, k + 1, k]);
        }
    }
    p.add(m);
}

pub fn icon(ui: &Ui, uri: &'static str, center: Pos2, size: f32, color: Color32) {
    Image::new(uri).fit_to_exact_size(egui::vec2(size, size)).tint(color).paint_at(ui, Rect::from_center_size(center, egui::vec2(size, size)));
}

/// [`icon`] rasterised once at `base` and drawn as a quad scaled by `scale`: the SVG loader renders every distinct pixel size
/// anew, so an icon whose size animates must not ask for each one.
pub fn icon_scaled(ui: &Ui, uri: &'static str, center: Pos2, base: f32, scale: f32, color: Color32) {
    let load = egui::vec2(base, base);
    if let Ok(TexturePoll::Ready { texture }) = Image::new(uri).fit_to_exact_size(load).load_for_size(ui.ctx(), load) {
        ui.painter().image(texture.id, Rect::from_center_size(center, load * scale), Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), color);
    }
}

// ---------- shapes & text ----------

pub fn rad(r: f32) -> CornerRadius {
    CornerRadius::same(r.min(255.) as u8)
}

/// Paints the bottom corners' outside-the-curve wedges in `bg`, so rectangular-clipped content looks rounded.
pub fn round_bottom_corners(painter: &Painter, rect: Rect, r: f32, bg: Color32) {
    corner_wedges(painter, rect, r, bg, true, None);
}

/// All four corners, for a card that casts `shadow(.., dy, blur, alpha)`: the wedges carry the shadow's falloff
/// so they don't show up as flat squares of `bg` inside the shadow.
pub fn round_corners_shadowed(painter: &Painter, rect: Rect, r: f32, bg: Color32, dy: i8, blur: u8, alpha: u8) {
    let lit = Some((rect, r, dy as f32, blur as f32 / 2., shadow_alpha(painter, alpha) as f32 / 255.));
    corner_wedges(painter, rect, r, bg, true, lit);
    corner_wedges(painter, rect, r, bg, false, lit);
}

/// Same for the top corners.
pub fn round_top_corners(painter: &Painter, rect: Rect, r: f32, bg: Color32) {
    corner_wedges(painter, rect, r, bg, false, None);
}

/// Signed distance from `p` to a rounded rect (negative inside).
fn rrect_sd(p: egui::Pos2, rect: Rect, r: f32) -> f32 {
    let q = (p - rect.center()).abs() - rect.size() / 2. + egui::vec2(r, r);
    q.max(egui::Vec2::ZERO).length() + q.x.max(q.y).min(0.) - r
}

fn corner_wedges(painter: &Painter, rect: Rect, r: f32, bg: Color32, bottom: bool, lit: Option<(Rect, f32, f32, f32, f32)>) {
    const N: usize = 12;
    // Colour of `bg` under the shadow at `p`; the logistic stands in for the Gaussian falloff.
    let shade = |p: egui::Pos2| match lit {
        Some((card, cr, dy, sigma, a)) => {
            let d = rrect_sd(p - egui::vec2(0., dy), card, cr);
            bg.lerp_to_gamma(Color32::BLACK, a / (1. + (1.7 * d / sigma).exp()))
        }
        None => bg,
    };
    let (ey, sy) = if bottom { (rect.max.y, 1.) } else { (rect.min.y, -1.) };
    let mut mesh = egui::Mesh::default();
    for (cx, sx) in [(rect.min.x + r, -1.), (rect.max.x - r, 1.)] {
        let centre = egui::pos2(cx, ey - sy * r);
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(egui::pos2(cx + sx * r, ey), shade(egui::pos2(cx + sx * r, ey)));
        for i in 0..=N {
            let a = std::f32::consts::FRAC_PI_2 * i as f32 / N as f32;
            let at = centre + egui::vec2(sx * r * a.sin(), sy * r * a.cos());
            mesh.colored_vertex(at, shade(at));
        }
        for i in 0..N as u32 {
            mesh.add_triangle(base, base + 1 + i, base + 2 + i);
        }
        // Meshes get no anti-aliasing: fade `bg` out over 1px inside the arc so the curve isn't a staircase.
        let inner = mesh.vertices.len() as u32;
        for i in 0..=N {
            let a = std::f32::consts::FRAC_PI_2 * i as f32 / N as f32;
            mesh.colored_vertex(centre + egui::vec2(sx * (r - 1.) * a.sin(), sy * (r - 1.) * a.cos()), Color32::TRANSPARENT);
        }
        for i in 0..N as u32 {
            let (o, n) = (base + 1 + i, inner + i);
            mesh.add_triangle(o, o + 1, n + 1);
            mesh.add_triangle(o, n + 1, n);
        }
    }
    crate::finish::paint_bg(painter, mesh, bg);
}

/// Dark-theme alphas read as dirty smudges on light surfaces, so they are softened there.
fn shadow_alpha(painter: &Painter, alpha: u8) -> u8 {
    if painter.ctx().global_style().visuals.dark_mode { alpha } else { (alpha as f32 * 0.4) as u8 }
}

/// Space every scrolling page keeps under its last row, so the floating mini player never covers it. Fixed, so pages do not shift when the player collapses.
pub const MINI_GUTTER: f32 = 92.;

pub fn shadow(painter: &Painter, rect: Rect, r: impl Into<CornerRadius>, dy: i8, blur: u8, alpha: u8) {
    painter.add(shadow_shape(painter, rect, r, dy, blur, alpha));
}

pub fn shadow_shape(painter: &Painter, rect: Rect, r: impl Into<CornerRadius>, dy: i8, blur: u8, alpha: u8) -> egui::epaint::RectShape {
    let alpha = shadow_alpha(painter, alpha);
    egui::Shadow { offset: [0, dy], blur, spread: 0, color: Color32::from_black_alpha(alpha) }.as_shape(rect, r)
}

/// Single-line text, left/centre anchored at `pos`, ellipsised at `max_w`.
pub fn trunc(painter: &Painter, pos: Pos2, max_w: f32, text: &str, font: FontId, color: Color32) -> Rect {
    // A column narrower than a glyph would show only the ellipsis.
    if max_w < 8. {
        return Rect::from_min_size(pos, egui::Vec2::ZERO);
    }
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// Who the lyrics are from (`Lyrics::by`) as one line from `pos`, its links opening in the browser. Returns where it ends.
pub fn credit_line(ui: &Ui, key: &str, pos: Pos2, max_w: f32, l: &crate::backend::Lyrics, font: FontId, color: Color32) -> f32 {
    let mut x = pos.x;
    for (i, (text, url)) in l.by().into_iter().enumerate() {
        let r = trunc(ui.painter(), egui::pos2(x, pos.y), pos.x + max_w - x, &text, font.clone(), color);
        x = r.max.x;
        if let Some(url) = url.filter(|_| r.width() > 0.) {
            let hit = press(ui, (key, i), r.expand2(egui::vec2(2., 8.)));
            if hit.hovered() {
                ui.painter().hline(r.x_range(), r.max.y - 1., egui::Stroke::new(1., color));
            }
            if hit.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
    x
}

/// Word-wrapped text ellipsised after `rows` lines; paint with `painter.galley(pos, g, color)`.
pub fn wrapped(painter: &Painter, text: &str, font: FontId, color: Color32, max_w: f32, rows: usize) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = max_w;
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    painter.layout_job(job)
}

/// [`trunc`] for a track title; an explicit track gets the "E" mark right after the text. Returns the text's rect.
pub fn title_trunc(ui: &Ui, painter: &Painter, pos: Pos2, max_w: f32, text: &str, font: FontId, color: Color32, explicit: Option<(f32, Color32)>) -> Rect {
    let Some((size, tint)) = explicit else { return trunc(painter, pos, max_w, text, font, color) };
    let r = trunc(painter, pos, max_w - size - 5., text, font, color);
    icon(ui, icon!("explicit"), egui::pos2(r.max.x + 5. + size / 2., pos.y), size, tint);
    r
}

pub fn text_w(painter: &Painter, text: &str, font: FontId) -> f32 {
    painter.layout_no_wrap(text.to_owned(), font, Color32::WHITE).size().x
}

/// Like [`icon_button`], but hover and press are a translucent wash of the text colour, so what lies beneath shows through.
/// What a button showing only the icon at `uri` does.
#[cfg(any(target_os = "android", test))]
fn icon_label(uri: &str) -> Option<&'static str> {
    Some(match uri.rsplit('/').next()?.strip_suffix(".svg")? {
        "back" => "Back",
        "more" => "More options",
        "search" => "Search",
        "sort" => "Sort",
        "que" | "quef" | "quetile" => "Queue",
        "lyr" | "lyrtile" => "Lyrics",
        "shuf" => "Shuffle",
        "rep" => "Repeat",
        "rep1" => "Repeat one",
        "inf" => "Endless mode",
        "star" => "Add to favourites",
        "starf" => "Remove from favourites",
        "rw" => "Previous",
        "ff" => "Next",
        "fwd" => "Forward",
        "play" => "Play",
        "pause" => "Pause",
        "x" => "Close",
        "speaker" => "Devices",
        "expand" => "Full screen",
        "shrink" => "Exit full screen",
        "viz" | "viztile" => "Visualizer",
        "colr" => "Hide player",
        "col" => "Show player",
        "cdown" => "Collapse",
        "eq" => "Equalizer",
        "gear" => "Settings",
        "menu" => "Menu",
        "plus" => "New playlist",
        "pin" => "Pin",
        "refresh" => "Refresh",
        "msave" => "Save radio",
        "alb" => "Discography",
        "mlink" => "Copy link",
        _ => return None,
    })
}

/// Android's own toast naming an icon-only button that is held. A long touch is not a click, so nothing else happens.
pub fn hold_hint(resp: &Response, uri: &str) {
    #[cfg(target_os = "android")]
    if let Some(label) = resp.menu_hold().then(|| icon_label(uri)).flatten() {
        crate::android::system_toast(label);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (resp, uri);
}

pub fn glass_button(ui: &Ui, t: &Theme, key: impl std::hash::Hash + std::fmt::Debug, center: Pos2, size: f32, uri: &'static str, glyph: f32, color: Color32) -> Response {
    let resp = press(ui, key, Rect::from_center_size(center, egui::vec2(size, size)));
    let a = if resp.is_pointer_button_down_on() { 0.18 } else if resp.hovered() { 0.1 } else { 0. };
    if a > 0. {
        hover_fill(ui, Rect::from_center_size(center, egui::vec2(size, size)), size / 2., t, t.tx.gamma_multiply(a));
    }
    icon_scaled(ui, uri, center, glyph, starred(ui, resp.id, uri), color);
    hold_hint(&resp, uri);
    resp
}

/// Hit-tested tonal button: press shows `s3`, hover `s2`, otherwise `base`; a selected `base` is lifted toward the text colour instead. Commits on release.
pub fn tonal(ui: &Ui, t: &Theme, key: impl std::hash::Hash + std::fmt::Debug, rect: Rect, r: f32, base: Option<Color32>) -> Response {
    let resp = ui.interact(rect, ui.scope_id().with(key), Sense::click());
    let hot = resp.hovered() as u8 as f32;
    let down = held(ui, &resp);
    let fill = match base {
        Some(b) => Some(b.lerp_to_gamma(t.tx, 0.09 * hot + 0.07 * down)),
        None => (hot > 0.005).then(|| t.s2.lerp_to_gamma(t.s3, down).gamma_multiply(hot)),
    };
    let glass = crate::glass::liquid_on() && !crate::phone::is_phone();
    let hover = crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32).gamma_multiply(0.8 * hot + 0.8 * down);
    if let Some(c) = if glass { base.or((hot + down > 0.).then_some(hover)) } else { fill } {
        ui.painter().rect_filled(rect, rad(r), c);
    }
    if glass && base.is_some() && hot + down > 0. {
        ui.painter().rect_filled(rect, rad(r), Color32::from_white_alpha((255. * (0.05 * hot + 0.08 * down)) as u8));
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// What a row or a plain button under the pointer gets: `flat`, or with glass on rust-glass's fill for these, even and
/// see-through. Glass itself does not answer the pointer, only a press.
pub fn hover_fill(ui: &Ui, r: Rect, radius: f32, t: &Theme, flat: Color32) {
    let glass = crate::glass::liquid_on() && !crate::phone::is_phone();
    let fill = if glass { crate::liquid::SurfaceColors::glass_fill(t.dark as u8 as f32).gamma_multiply(0.8) } else { flat };
    ui.painter().rect_filled(r, rad(radius), fill);
}

/// Around a text field that is typed in: a fine line, the same over every ground. Glass has a rim of its own, so nothing there.
pub fn focus_edge(p: &Painter, r: Rect, radius: impl Into<egui::CornerRadius>, t: &Theme) {
    if !crate::glass::liquid_on() {
        p.rect_stroke(r, radius, egui::Stroke::new(1., t.tx.gamma_multiply(0.2)), egui::StrokeKind::Inside);
    }
}

/// Hit area with a pointer cursor and no fill; for controls drawn over the player's artwork.
pub fn press(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, rect: Rect) -> Response {
    let resp = ui.interact(rect, ui.scope_id().with(key), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn holds_key() -> egui::Id {
    egui::Id::NULL.with("holds")
}

/// A hold on `r` does something. Ask through this, not `Response` itself: see [`arm_holds`].
pub trait Hold {
    fn menu_click(&self) -> bool;
    fn menu_hold(&self) -> bool;
}

impl Hold for Response {
    fn menu_click(&self) -> bool {
        listen(self);
        self.secondary_clicked()
    }
    fn menu_hold(&self) -> bool {
        listen(self);
        self.long_touched()
    }
}

fn listen(r: &Response) {
    let (pass, at) = (r.ctx.cumulative_pass_nr(), (r.layer_id, r.interact_rect));
    r.ctx.data_mut(|d| {
        let v = d.get_temp_mut_or_default::<(u64, Vec<(egui::LayerId, Rect)>)>(holds_key());
        if v.0 != pass {
            *v = (pass, Vec::new());
        }
        v.1.push(at);
    });
}

/// egui drops the click of any press that outlasts the long press delay, whether or not anything listens for one. So the
/// delay only applies to a press that began on something that does; anywhere else a finger may rest as long as it likes.
/// Call at the end of each pass; `secs` is the platform's long press delay.
pub fn arm_holds(ctx: &egui::Context, secs: f64) {
    let origin = ctx.input(|i| i.pointer.press_origin());
    let listening = origin.is_none_or(|o| {
        let layer = ctx.layer_id_at(o);
        ctx.data(|d| d.get_temp::<(u64, Vec<(egui::LayerId, Rect)>)>(holds_key())).is_some_and(|v| v.0 == ctx.cumulative_pass_nr() && v.1.iter().any(|(l, r)| Some(*l) == layer && r.contains(o)))
    });
    ctx.options_mut(|o| o.input_options.max_click_duration = if listening { secs } else { f64::INFINITY });
}

/// 0..1, easing in while a finger rests on `resp`; a drag (scroll, swipe) lets go.
pub fn held(ui: &Ui, resp: &Response) -> f32 {
    let (on, secs) = if crate::phone::is_phone() {
        let on = (resp.is_pointer_button_down_on() && !crate::phone::scroll::is_dragging(ui.ctx())) || crate::phone::scroll::touch_hold_tap(ui, resp.rect).0;
        (on, if on { 0.06 } else { 0.12 })
    } else {
        (resp.is_pointer_button_down_on() && !ui.input(|i| i.pointer.is_decidedly_dragging()), 0.1)
    };
    ui.ctx().calm_bool_ease(resp.id.with("held"), on, secs, ease_out)
}

/// Where the next shape goes on `ui`'s layer; take it before painting a control that [`squish`] will scale.
pub fn mark(ui: &Ui) -> egui::layers::ShapeIdx {
    ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx())
}

/// Scales everything painted since `from` by `s` about `center`: a pressed control gives as one piece, and its text is
/// not laid out again.
pub fn squish(ui: &Ui, from: egui::layers::ShapeIdx, center: Pos2, s: f32) {
    if s != 1. {
        let tf = egui::emath::TSTransform::new(center.to_vec2() * (1. - s), s);
        let layer = ui.layer_id();
        let end = ui.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            let end = list.next_idx();
            list.transform_after_rounding_range(from, end, tf);
            end
        });
        crate::glass::transform_want(ui.ctx(), layer, from.0..end.0, tf);
    }
}

/// How big the star button `id` shows its glyph: a star that was just given jumps a little, one taken back does not.
fn starred(ui: &Ui, id: egui::Id, uri: &str) -> f32 {
    let on = uri == icon!("starf");
    if crate::glass::liquid_on() || !on && uri != icon!("star") {
        return 1.;
    }
    let id = id.with("starred");
    let was = ui.data_mut(|d| d.get_temp_mut_or(id, on).to_owned());
    let s = crate::phone::motion::tick(ui.ctx(), id.with("jump"), 1., crate::phone::motion::H);
    if was != on {
        ui.data_mut(|d| d.insert_temp(id, on));
        if on {
            crate::phone::motion::kick(ui.ctx(), id.with("jump"), 7.);
        }
    }
    s
}

/// Back and forward chevron buttons at the two centres; `Some(true)` when the forward one is clicked.
pub fn chevron_pair(ui: &Ui, key: &str, left: Pos2, right: Pos2, size: f32, color: Color32) -> Option<bool> {
    let back = glyph_button(ui, (key, false), left, size * 1.8, icon!("back"), size, color).clicked();
    let fwd = glyph_button(ui, (key, true), right, size * 1.8, icon!("fwd"), size, color).clicked();
    fwd.then_some(true).or(back.then_some(false))
}

/// Icon button without a background: the glyph brightens on hover and shrinks a little while pressed.
pub fn glyph_button(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, center: Pos2, size: f32, uri: &'static str, glyph: f32, color: Color32) -> Response {
    let resp = press(ui, key, Rect::from_center_size(center, egui::vec2(size, size)));
    let perceived = 0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32;
    let col = match (resp.hovered(), perceived < 110.) {
        (false, _) => color,
        (true, true) => color.lerp_to_gamma(Color32::BLACK, 0.45),
        (true, false) => color.lerp_to_gamma(Color32::WHITE, 0.45),
    };
    let down = if crate::phone::is_phone() { 0. } else { held(ui, &resp) };
    icon_scaled(ui, uri, center, glyph, (1. - 0.1 * down) * starred(ui, resp.id, uri), col);
    hold_hint(&resp, uri);
    resp
}

/// The play/pause [`glyph_button`]. On a phone a change shrinks and blurs the old glyph away, then the new one grows into focus.
pub fn play_button(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, center: Pos2, size: f32, glyph: f32, color: Color32, playing: bool) -> Response {
    if !crate::phone::is_phone() {
        return glyph_button(ui, key, center, size, if playing { icon!("pause") } else { icon!("play") }, glyph, color);
    }
    let resp = press(ui, key, Rect::from_center_size(center, egui::vec2(size, size)));
    hold_hint(&resp, if playing { icon!("pause") } else { icon!("play") });
    let k = tween(ui.ctx(), resp.id.with("pp"), playing as u8 as f32, if reduced_motion() { 0. } else { 0.34 }, |t| t);
    let (sharp, soft) = if k < 0.5 { (icon!("play"), icon!("playblur")) } else { (icon!("pause"), icon!("pauseblur")) };
    // 0 = at rest, 1 = gone (the midpoint, where the glyphs swap).
    // Squared, so the old glyph eases away from rest and the new one eases into it, fastest at the swap.
    let out = (1. - (2. * k - 1.).abs()).powi(2);
    let col = if resp.hovered() { color.lerp_to_gamma(Color32::WHITE, 0.45) } else { color };
    let scale = 1. - 0.45 * out;
    for (uri, a) in [(sharp, (1. - out) * (1. - out)), (soft, out * (1. - out) * 2.)] {
        if a > 0. {
            icon_scaled(ui, uri, center, glyph, scale, col.gamma_multiply(a));
        }
    }
    resp
}

/// 32px (default) circular icon button centred on `center`.
pub fn icon_button(ui: &Ui, t: &Theme, key: impl std::hash::Hash + std::fmt::Debug, center: Pos2, size: f32, uri: &'static str, glyph: f32, color: Color32) -> Response {
    let rect = Rect::from_center_size(center, egui::vec2(size, size));
    let resp = tonal(ui, t, key, rect, size / 2., None);
    icon(ui, uri, center, glyph, color);
    hold_hint(&resp, uri);
    resp
}

/// UV window that centre-crops a source of aspect `src` (w/h) to fill a target of aspect `dst`.
pub fn crop_uv(src: f32, dst: f32) -> Rect {
    // Keep the longer side's centre: trim the sides when the source is wider than the target, else the top and bottom.
    let size = if src > dst { egui::vec2(dst / src, 1.) } else { egui::vec2(1., src / dst) };
    Rect::from_center_size(egui::pos2(0.5, 0.5), size)
}

/// egui's image loaders keep bytes, decoded pixels and a GPU texture per URI forever; track last use so `trim_covers` can bound that.
/// Two tiers: the last `COVER_KEEP` drawn keep a texture; `BYTES_PER_TEXTURE` times that keep only their small downloaded file,
/// so scrolling back re-decodes them without a download.
static COVER_KEEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(if cfg!(any(target_os = "android", target_os = "ios")) { 48 } else { 96 });
const BYTES_PER_TEXTURE: usize = if cfg!(any(target_os = "android", target_os = "ios")) { 2 } else { 3 };

/// uri -> (pass it was last drawn in, whether it may hold a texture).
type Covers = HashMap<String, (u64, bool)>;

pub fn set_cover_limit(n: u16) {
    COVER_KEEP.store(n as usize, std::sync::atomic::Ordering::Relaxed);
}

/// Covers held as textures and what the image loaders use in total (icons included, a few KB).
pub fn cover_usage(ctx: &Context) -> (usize, usize) {
    let l = ctx.loaders();
    let bytes = l.bytes.lock().iter().map(|x| x.byte_size()).sum::<usize>() + l.image.lock().iter().map(|x| x.byte_size()).sum::<usize>() + l.texture.lock().iter().map(|x| x.byte_size()).sum::<usize>();
    (ctx.data_mut(|d| d.get_temp_mut_or_default::<Covers>(egui::Id::NULL).values().filter(|v| v.1).count()), bytes)
}

/// Forgets every cover (not the bundled icons); they reload when drawn again.
pub fn clear_covers(ctx: &Context) {
    let all: Vec<String> = ctx.data_mut(|d| d.get_temp_mut_or_default::<Covers>(egui::Id::NULL).drain().map(|(k, _)| k).collect());
    for uri in all {
        ctx.forget_image(&uri);
    }
}

/// Drops cached covers, derived gray/ambient textures, and blurred lyric textures.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn trim_memory(ctx: &Context) {
    clear_covers(ctx);
    ctx.data_mut(|d| {
        d.remove::<GrayCovers>(egui::Id::NULL.with("gray-covers"));
        d.remove::<HashMap<String, (egui::TextureHandle, u64)>>(egui::Id::NULL.with("ambient-covers"));
    });
    let cache = blur_cache(ctx);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.lines.clear();
    cache.pending.clear();
}

pub fn touch_cover(ctx: &Context, uri: &str) {
    let frame = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Covers>(egui::Id::NULL).insert(uri.to_owned(), (frame, true)));
}

/// Frees textures and files beyond their limits; call once per frame.
pub fn trim_covers(ctx: &Context) {
    let keep = COVER_KEEP.load(std::sync::atomic::Ordering::Relaxed);
    let now = ctx.cumulative_pass_nr();
    let (untexture, forget) = ctx.data_mut(|d| evict_covers(d.get_temp_mut_or_default::<Covers>(egui::Id::NULL), keep, now));
    let loaders = ctx.loaders();
    for uri in untexture {
        loaders.texture.lock().iter().for_each(|l| l.forget(&uri));
        loaders.image.lock().iter().for_each(|l| l.forget(&uri));
    }
    for uri in forget {
        ctx.forget_image(&uri);
    }
}

/// The least recently drawn uris to take the texture from, and to forget altogether. Anything drawn in this pass or the last
/// is on screen and stays, even over the limit.
fn evict_covers(m: &mut Covers, keep: usize, now: u64) -> (Vec<String>, Vec<String>) {
    let textured = m.values().filter(|v| v.1).count();
    if textured <= keep && m.len() - textured <= keep * BYTES_PER_TEXTURE {
        return (vec![], vec![]);
    }
    let oldest = |m: &Covers, textured: bool, limit: usize| -> Vec<String> {
        let mut tier: Vec<_> = m.iter().filter(|(_, v)| v.1 == textured).map(|(k, v)| (v.0, k)).collect();
        let over = tier.len().saturating_sub(limit);
        if over == 0 {
            return vec![];
        }
        tier.sort_unstable();
        tier.into_iter().take(over).filter(|(seen, _)| seen + 1 < now).map(|(_, k)| k.clone()).collect()
    };
    let untexture = oldest(m, true, keep);
    for k in &untexture {
        if let Some(v) = m.get_mut(k) {
            v.1 = false;
        }
    }
    let forget = oldest(m, false, keep * BYTES_PER_TEXTURE);
    for k in &forget {
        m.remove(k);
    }
    (untexture, forget)
}

/// The largest side of the cover heading a page.
pub const PAGE_COVER: f32 = 264.;

/// Which size of a picture to load for a slot `side` points across. A card's is the one its page will show, so opening it has
/// nothing to swap; phones are too short of memory for that.
fn copy_px(side: f32, ppp: f32) -> u32 {
    let side = if side >= 100. && !cfg!(target_os = "android") { side.max(PAGE_COVER) } else { side };
    ((side * ppp / 64.).ceil() * 64.).clamp(64., 800.) as u32
}

/// The cover at `url` for a `size` slot, `None` until one has loaded. The CDN bucket is roughly the pixels drawn, in 64px steps,
/// and never below the largest bucket already loaded for this URL, so a resize keeps the sharp image up while a bigger one loads.
pub fn cover_texture(ctx: &Context, url: &str, size: egui::Vec2) -> Option<SizedTexture> {
    cover_loaded(ctx, url, size).map(|(t, _)| t)
}

/// [`cover_texture`] plus the uri that was loaded, so a variant of the same pixels can be derived from its cached bytes.
fn cover_loaded(ctx: &Context, url: &str, size: egui::Vec2) -> Option<(SizedTexture, String)> {
    // Pages ask for the same picture with different size suffixes; whichever copy is loaded serves them all.
    let key = shown_id(url);
    let (shown, shown_uri) = ctx.data(|d| d.get_temp::<(u32, String)>(key)).unwrap_or_default();
    let want = copy_px(size.x.max(size.y), ctx.pixels_per_point());
    let load = |uri: String| {
        touch_cover(ctx, &uri);
        match Image::new(uri.clone()).texture_options(egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR }).load_for_size(ctx, size) {
            Ok(TexturePoll::Ready { texture }) => {
                // The texture is all that's drawn; the loader's decoded copy would only double the memory.
                ctx.loaders().image.lock().iter().for_each(|l| l.forget(&uri));
                Some((texture, uri))
            }
            Err(e) => {
                if !ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(egui::Id::unique(("cover-failed", &uri))), true)) {
                    eprintln!("cover {}: not shown: {e}", uri.split('?').next().unwrap_or_default());
                }
                None
            }
            Ok(TexturePoll::Pending { .. }) => None,
        }
    };
    // Mid-resize, each bucket crossed would refetch every cover on screen; the larger one loads once the size settles.
    let px = if shown > 0 && resizing(ctx) { shown } else { want.max(shown) };
    let uri = if px == shown { shown_uri.clone() } else { sized_url(url, px) };
    if let Some(texture) = load(uri.clone()) {
        if px > shown {
            if let Some((old, _)) = (shown > 0).then(|| load(shown_uri)).flatten() {
                let now = ctx.input(|i| i.time);
                ctx.data_mut(|d| d.insert_temp(swap_id(url), (old, now)));
            }
            ctx.data_mut(|d| d.insert_temp(key, (px, uri)));
        }
        return Some(texture);
    }
    (shown > 0 && px != shown).then(|| load(shown_uri)).flatten()
}

/// Where the copy a better one took over from is noted, with when.
fn swap_id(url: &str) -> egui::Id {
    egui::Id::unique(("cover-swap", picture(url)))
}

/// How many different [`blobs`] there are.
const VARIANTS: u64 = 8;

/// Which of the [`blobs`] stands in for the cover at `url`.
fn blob_variant(ctx: &Context, url: Option<&str>) -> u64 {
    let Some(url) = url else { return 0 };
    let id = egui::Id::unique(("blob-variant", picture(url)));
    ctx.data(|d| d.get_temp(id)).unwrap_or(id.value() % VARIANTS)
}

/// The slot that showed `old` (or a stand-in for no picture at all) shows `url` from now on: a page's own cover after that of the
/// card it was opened from. It goes on from what is there instead of starting over: `old` stays up until `url` has loaded, or
/// the same stand-in does.
pub fn continue_as(ctx: &Context, old: Option<&str>, url: &str) {
    if old.is_some_and(|o| picture(o) == picture(url)) || ctx.data(|d| d.get_temp::<(u32, String)>(shown_id(url))).is_some() {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    let variant = blob_variant(ctx, old);
    ctx.data_mut(|d| {
        let state = match old {
            Some(o) => d.get_temp::<(Arrival, egui::Vec2)>(arrival_id(o)),
            // With nothing to wait for its stand-in was all the way up.
            None => Some((Arrival::Missing(f64::NEG_INFINITY, pass), egui::Vec2::ZERO)),
        };
        if let Some(state) = state {
            d.insert_temp(arrival_id(url), state);
        }
        if let Some((_, uri)) = old.and_then(|o| d.get_temp::<(u32, String)>(shown_id(o))) {
            // As the smallest copy there could be, so any of its own is better.
            d.insert_temp(shown_id(url), (1u32, uri));
        }
        d.insert_temp(egui::Id::unique(("blob-variant", picture(url))), variant);
    });
}

/// Where the largest copy loaded of the picture at `url` is noted, as (px, uri).
fn shown_id(url: &str) -> egui::Id {
    egui::Id::unique(("cover-px", picture(url)))
}

/// What identifies the picture at `url` whatever size it is asked for in: its address in one fixed size, so that another crop or
/// shape of it is a different picture.
fn picture(url: &str) -> String {
    sized_url(url, 64)
}

/// True while the window size changed within the last 0.3 s; then a repaint is due once it has settled.
fn resizing(ctx: &Context) -> bool {
    let (size, now) = (ctx.content_rect().size(), ctx.input(|i| i.time));
    let since = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(egui::Id::NULL.with("screen-size"), || (size, f64::NEG_INFINITY));
        if e.0 != size {
            *e = (size, now);
        }
        now - e.1
    });
    let left = 0.3 - since;
    if left > 0. {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    left > 0.
}

/// True once the cover at `url` has definitely failed to load (a 404, or bytes that are not an image). Only ask while it has not
/// loaded: it requests the same size bucket `cover_texture` would, so asking about a loaded cover could fetch another size.
pub fn cover_broken(ctx: &Context, url: &str, size: egui::Vec2) -> bool {
    let want = copy_px(size.x.max(size.y), ctx.pixels_per_point());
    Image::new(sized_url(url, want)).load_for_size(ctx, size).is_err()
}

/// A slot shows its stand-in from the first frame its picture is missing. One that arrives within this many seconds (on disk
/// or in memory) is then simply there; only one really being fetched comes into focus out of the stand-in.
const GRACE: f64 = 0.15;
/// Seconds a picture takes to come into focus.
const REVEAL: f64 = 0.45;
/// Seconds a better copy of a picture takes to replace the one on show.
const SWAP: f64 = 0.25;

/// Where a picture is between asked for and shown.
#[derive(Clone, Copy, PartialEq)]
enum Arrival {
    /// Since when, and the pass it was last looked for in.
    Missing(f64, u64),
    /// When it came; negative infinity for one nobody had to wait for.
    Here(f64),
}

fn arrival_id(url: &str) -> egui::Id {
    egui::Id::unique(("arrival", picture(url)))
}

fn arrive(was: Option<Arrival>, loaded: bool, now: f64, pass: u64) -> Arrival {
    // One not looked for lately (scrolled away, another page) starts over: nobody was watching it load.
    let since = match was {
        Some(Arrival::Missing(since, seen)) if seen + 2 >= pass => Some(since),
        _ => None,
    };
    match (loaded, was, since) {
        (true, Some(here @ Arrival::Here(..)), _) => here,
        (true, _, Some(since)) if now - since > GRACE => Arrival::Here(now),
        (true, ..) => Arrival::Here(f64::NEG_INFINITY),
        (false, _, since) => Arrival::Missing(since.unwrap_or(now), pass),
    }
}

/// The cover at `url` once it can be shown, how far in it is (0..1) and how far up its stand-in is (1, or 0 once unneeded). This is the only clock a
/// picture has: whatever is drawn from it (its light, a backdrop) goes by it too. One nobody had to wait for is at once 1.
fn progress(ctx: &Context, url: &str, size: egui::Vec2) -> (Option<(SizedTexture, String)>, f32, f32) {
    let (id, now, pass) = (arrival_id(url), ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let was = ctx.data(|d| d.get_temp::<(Arrival, egui::Vec2)>(id)).map(|s| s.0);
    // One that will come into focus is not here until the blurred copy it does that out of is.
    let ready = |c: &(SizedTexture, String)| reduced_motion() || !matches!(arrive(was, true, now, pass), Arrival::Here(at) if at == now) || soft_texture(ctx, &c.1).is_some();
    let cover = cover_loaded(ctx, url, size).filter(ready);
    let is = arrive(was, cover.is_some(), now, pass);
    ctx.data_mut(|d| d.insert_temp(id, (is, size)));
    let k = match is {
        Arrival::Here(..) if reduced_motion() => 1.,
        Arrival::Here(at) => ((now - at) / REVEAL).clamp(0., 1.) as f32,
        Arrival::Missing(..) => 0.,
    };
    // A load asks for its own repaint.
    if cover.is_some() && k < 1. {
        ctx.request_repaint();
    }
    (cover, k, if k >= 1. { 0. } else { 1. })
}

/// How far in the cover at `url` is for a `size` slot, for what is drawn with it: the light it casts, a backdrop made from it.
pub fn cover_shown(ctx: &Context, url: &str, size: egui::Vec2) -> f32 {
    smooth(progress(ctx, url, size).1)
}

pub(crate) fn smooth(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// [`cover_shown`] for colours taken from a cover that some slot on the page draws, as that slot last asked for it: whichever of
/// them comes first in a frame moves the picture on, so they agree. 1 when no slot is waiting for it.
pub fn cover_in(ctx: &Context, url: &str) -> f32 {
    match ctx.data(|d| d.get_temp::<(Arrival, egui::Vec2)>(arrival_id(url))) {
        Some((Arrival::Missing(_, seen), _)) if seen + 2 < ctx.cumulative_pass_nr() => 1.,
        Some((_, size)) => cover_shown(ctx, url, size),
        None => 1.,
    }
}

/// One of several pictures dissolving into each other, each opaque.
#[derive(Clone, Copy)]
pub struct Layer {
    pub tex: TextureId,
    a: f32,
    /// How much of it the ones above hide.
    over: f32,
}

/// Bottom first, each picture with how far it has come in over the ones below. Drops the ones that can't be seen.
pub fn stack(pictures: impl IntoIterator<Item = (TextureId, f32), IntoIter: DoubleEndedIterator>) -> Vec<Layer> {
    let mut over = 0.;
    let mut layers: Vec<_> = pictures.into_iter().rev().map(|(tex, a)| {
        let l = Layer { tex, a, over };
        over += a * (1. - over);
        l
    }).filter(|l| l.a > 0. && l.over < 1.).collect();
    layers.reverse();
    layers
}

/// The shapes painted this pass as part of a [`stack`], as (`Layer::a`, `Layer::over`), so a fade laid over them later can treat
/// them as the one picture they make up.
type Stacked = (u64, HashMap<(egui::LayerId, usize), (f32, f32)>);

/// Paints `layers` over `rect` at `tint`, each with its part of the texture and its colour.
fn paint_stack(ui: &Ui, rect: Rect, corners: CornerRadius, tint: Color32, layers: Vec<Layer>, look: impl Fn(TextureId) -> (Rect, Color32)) {
    let (p, pass) = (ui.painter(), ui.ctx().cumulative_pass_nr());
    for l in layers {
        let (uv, ink) = look(l.tex);
        let color = if ink == Color32::WHITE { tint } else { ink.gamma_multiply(tint.a() as f32 / 255.) }.gamma_multiply(l.share(tint.a() as f32 / 255.));
        let shape = egui::epaint::RectShape::filled(rect, corners, color);
        let at = p.add(if l.tex == TextureId::default() { shape } else { shape.with_texture(l.tex, uv) });
        ui.ctx().data_mut(|d| {
            let s = d.get_temp_mut_or_default::<Stacked>(egui::Id::NULL.with("stacked"));
            if s.0 != pass {
                *s = (pass, HashMap::new());
            }
            s.1.insert((ui.layer_id(), at.0), (l.a, l.over));
        });
    }
}

impl Layer {
    /// What to multiply the alpha `m` the whole stack is drawn at by for this layer. Drawing every layer at `m` itself would cover
    /// more than `m`, by an amount that jumps whenever a layer comes or goes; this way they cover `m` exactly.
    pub fn share(self, m: f32) -> f32 {
        self.a * (1. - self.over) / (1. - m * self.over)
    }

    /// The alpha a vertex of this layer should have once a fade leaves `by` of it, from the `alpha` it has now.
    fn faded(self, alpha: f32, by: f32) -> f32 {
        // How much of the whole stack is left here already, from `alpha = m * share(m)`.
        let r = alpha / self.a;
        let m = by * r / (1. - self.over + r * self.over);
        m * self.share(m)
    }
}

/// Sigma, in texels of a [`SOFT`]-texel copy, of the blur a cover comes into focus out of. Only one: each strength has another
/// brightness at any one spot, so going through several makes the picture waver.
const BLUR: f32 = 4.;
const SOFT: u32 = 64;
type Soft = HashMap<String, (Option<Option<egui::TextureHandle>>, u64)>;

/// A blurred copy of the cover at `uri`, made off the UI thread from its downloaded file; `None` until ready, `Some(None)` if it
/// can't be made.
fn soft_texture(ctx: &Context, uri: &str) -> Option<Option<egui::TextureHandle>> {
    // Kept per picture: a sharper size landing halfway through must not start the blur over.
    let key = picture(uri);
    let cache = egui::Id::NULL.with("soft-covers");
    let now = ctx.cumulative_pass_nr();
    let hit = ctx.data_mut(|d| d.get_temp_mut_or_default::<Soft>(cache).get_mut(&key).map(|e| {
        e.1 = now;
        e.0.clone()
    }));
    if let Some(t) = hit {
        return t;
    }
    let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = ctx.try_load_bytes(uri) else { return None };
    ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_default::<Soft>(cache);
        evict_lru(m, 64, now);
        m.insert(key.clone(), (None, now));
    });
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let soft = image::load_from_memory(&bytes).ok().map(|img| {
            let small = img.thumbnail(SOFT, SOFT).to_rgba8();
            let size = [small.width() as usize, small.height() as usize];
            ctx.load_texture("soft-cover", ColorImage::from_rgba_unmultiplied(size, image::imageops::blur(&small, BLUR).as_raw()), egui::TextureOptions::LINEAR)
        });
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Soft>(cache).get_mut(&key).map(|e| e.0 = Some(soft)));
        ctx.request_repaint();
    });
    None
}

/// What to draw, bottom first, for a cover `k` of the way into focus: its blurred copy, then itself over that.
fn focusing(ctx: &Context, (sharp, uri): &(SizedTexture, String), k: f32) -> Vec<(TextureId, f32)> {
    match if k < 1. { soft_texture(ctx, uri).flatten() } else { None } {
        Some(soft) => vec![(soft.id(), smooth(k / 0.5)), (sharp.id, smooth((k - 0.3) / 0.7))],
        None => vec![(sharp.id, smooth(k))],
    }
}

/// A cover that may still be loading: its texture's aspect and the pictures to [`stack`] to show it, and how far up a stand-in
/// should be beneath them (0 when it is not needed). For slots with a drawing of their own; [`paint_cover`] does the rest.
pub fn cover_layers(ctx: &Context, url: &str, size: egui::Vec2) -> (Option<(f32, Vec<(TextureId, f32)>)>, f32) {
    let (cover, k, stand_in) = progress(ctx, url, size);
    let layers = cover.map(|c| {
        let aspect = c.0.size.x / c.0.size.y;
        let mut layers = focusing(ctx, &c, k);
        // Another copy taking over from the one on show dissolves in over it.
        if let Some((old, at)) = ctx.data(|d| d.get_temp::<(SizedTexture, f64)>(swap_id(url))).filter(|_| k >= 1. && !reduced_motion()) {
            let k = ((ctx.input(|i| i.time) - at) / SWAP) as f32;
            if k < 1. && (old.size.x / old.size.y / aspect - 1.).abs() < 0.02 {
                layers = vec![(old.id, 1.), (c.0.id, smooth(k))];
                ctx.request_repaint();
            }
        }
        (aspect, layers)
    });
    (layers, stand_in)
}

/// [`cover_broken`] for a picture that may well be loaded, or not asked for yet.
pub fn banner_broken(ctx: &Context, url: &str, size: egui::Vec2) -> bool {
    matches!(ctx.data(|d| d.get_temp::<(Arrival, egui::Vec2)>(arrival_id(url))), Some((Arrival::Missing(..), _))) && cover_broken(ctx, url, size)
}

/// Paints the cover at `url` centre-cropped to fill `rect` (never stretched). Nothing paints until a cover for it has loaded;
/// one that kept its slot waiting comes into focus.
/// Paints a crossfading stack of covers (oldest to newest, `(url, alpha)`) and an optional video frame `(tex, aspect, alpha)`
/// into `rect` as a single composited [`stack`]. When `fade` is `Some((depth, strength))` (top, bottom, left, right), the
/// whole stack is faded as one picture toward those edges—no double-alpha bleed or snap during track transitions.
pub fn paint_covers(
    ui: &mut Ui,
    covers: &[(&str, f32)],
    video: Option<(TextureId, f32, f32)>,
    rect: Rect,
    corners: CornerRadius,
    tint: Color32,
    fade: Option<([f32; 4], [f32; 4])>,
) -> f32 {
    let rect_aspect = rect.width() / rect.height().max(1.);
    let mut entries: Vec<(TextureId, f32)> = Vec::new();
    let mut uvs: Vec<(TextureId, Rect)> = Vec::new();
    let mut seen = 0.0f32;
    for &(url, a) in covers {
        if a <= 0. {
            continue;
        }
        let (Some((aspect, layers)), _) = cover_layers(ui.ctx(), url, rect.size()) else { continue };
        let uv = crop_uv(aspect, rect_aspect);
        for (tex, la) in layers {
            let eff = la * a;
            if eff > 0. {
                seen = seen.max(eff);
                entries.push((tex, eff));
                uvs.push((tex, uv));
            }
        }
    }
    if let Some((tex, aspect, vf)) = video.filter(|v| v.2 > 0.) {
        seen = seen.max(vf);
        entries.push((tex, vf));
        uvs.push((tex, crop_uv(aspect, rect_aspect)));
    }
    if entries.is_empty() {
        return 0.;
    }
    let look = |tex: TextureId| {
        let uv = uvs.iter().rfind(|(t, _)| *t == tex).map_or(Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), |(_, u)| *u);
        (uv, Color32::WHITE)
    };
    let stacked = stack(entries);
    if let Some((depth, strength)) = fade.filter(|(_, s)| s.iter().any(|&v| v > 0.01)) {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let start = child.ctx().graphics(|g| g.get(child.layer_id()).map_or(0, |l| l.next_idx().0));
        paint_stack(&child, rect, corners, tint, stacked, look);
        fade_content(&child, start, rect, depth, strength);
    } else {
        paint_stack(ui, rect, corners, tint, stacked, look);
    }
    seen
}

pub fn paint_cover(ui: &Ui, url: &str, rect: Rect, corners: CornerRadius, tint: Color32) {
    let (Some((aspect, layers)), _) = cover_layers(ui.ctx(), url, rect.size()) else { return };
    let uv = crop_uv(aspect, rect.width() / rect.height());
    let seen = layers.iter().map(|l| l.1).fold(0., f32::max);
    paint_stack(ui, rect, corners, tint, stack(layers), |_| (uv, Color32::WHITE));
    glint(ui, rect, corners, tint.gamma_multiply(seen));
}

/// Stand-in pictures: a few soft light and dark blobs on [`stand_in_fill`], which read as a badly out-of-focus photo.
pub fn blobs(ui: &Ui, variant: u64) -> egui::TextureHandle {
    let (ctx, fill) = (ui.ctx(), stand_in_fill(ui));
    let id = egui::Id::unique(("blobs", fill));
    let all = ctx.data(|d| d.get_temp::<std::sync::Arc<[egui::TextureHandle]>>(id)).unwrap_or_else(|| {
        // All at once, so none is made in the middle of use.
        let all: std::sync::Arc<[_]> = (0..VARIANTS).map(|v| blob_texture(ctx, fill, v)).collect();
        ctx.data_mut(|d| d.insert_temp(id, all.clone()));
        all
    });
    all[(variant % VARIANTS) as usize].clone()
}

fn blob_texture(ctx: &Context, fill: Color32, variant: u64) -> egui::TextureHandle {
    // Small on purpose: linear filtering does the blurring.
    const N: usize = 24;
    let mut seed = variant.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 1000) as f32 / 1000.
    };
    let spots: [[f32; 4]; 7] = std::array::from_fn(|i| [random(), random(), 0.16 + 0.22 * random(), if i % 2 == 0 { 0.5 } else { -0.6 }]);
    let pixels = (0..N * N)
        .map(|p| {
            let (x, y) = ((p % N) as f32 / (N - 1) as f32, (p / N) as f32 / (N - 1) as f32);
            let v: f32 = spots.iter().map(|&[sx, sy, r, w]| w * (-((x - sx).powi(2) + (y - sy).powi(2)) / (r * r)).exp()).sum();
            fill.lerp_to_gamma(if v > 0. { Color32::WHITE } else { Color32::BLACK }, v.abs().min(0.6) * 0.45)
        })
        .collect();
    ctx.load_texture(format!("blobs:{variant}"), egui::ColorImage::new([N, N], pixels), egui::TextureOptions::LINEAR)
}

/// A slot for the cover at `url`, in greyscale when `gray`. Blobs until it has one, or if there is none to come.
pub fn paint_slot(ui: &Ui, url: Option<&str>, rect: Rect, corners: CornerRadius, gray: bool) {
    paint_slot_at(ui, url, rect, corners, gray, rect.size());
}

/// Up to three covers fanned out behind each other, grey and faint, in a square of `side` around `c`: things that are there but
/// can't be used now.
pub fn cover_stack(ui: &mut Ui, urls: &[Option<String>], c: Pos2, side: f32) {
    let n = urls.len().min(3);
    let mut u = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(c, egui::vec2(side, side))));
    u.set_opacity(ui.opacity() * 0.5);
    for (i, url) in urls[..n].iter().enumerate().rev() {
        let (s, step) = (side * (0.74 - 0.1 * i as f32), side * 0.15);
        let x = c.x - (n - 1) as f32 * step / 2. + i as f32 * step + (side * 0.74 - s) / 2.;
        let r = Rect::from_center_size(egui::pos2(x, c.y), egui::vec2(s, s));
        paint_slot(&u, url.as_deref(), r, rad(side * 0.14), true);
        u.painter().rect_stroke(r, rad(side * 0.14), egui::Stroke::new(1., Color32::from_black_alpha(120)), egui::StrokeKind::Outside);
    }
}

/// [`paint_slot`] asking for the copy that fits `size`, for a slot whose size changes every frame.
pub fn paint_slot_at(ui: &Ui, url: Option<&str>, rect: Rect, corners: CornerRadius, gray: bool, size: egui::Vec2) {
    let ctx = ui.ctx();
    let (cover, up) = match url {
        Some(u) => match cover_layers(ctx, u, size) {
            (None, _) if cover_broken(ctx, u, size) => (None, 1.),
            c => c,
        },
        None => (None, 1.),
    };
    let (aspect, mut layers) = cover.unwrap_or((1., vec![]));
    if let (true, Some(u), false) = (gray, url, layers.is_empty()) {
        let (cover, k, _) = progress(ctx, u, size);
        layers = cover.map(|(color, uri)| (gray_texture(ctx, &uri).map_or(color.id, |h| h.id()), smooth(k))).into_iter().collect();
    }
    let (fill, blobs) = (TextureId::default(), blobs(ui, blob_variant(ctx, url)).id());
    let uv = crop_uv(aspect, rect.width() / rect.height());
    paint_stack(ui, rect, corners, Color32::WHITE, stack([(fill, 1.), (blobs, up)].into_iter().chain(layers)), |tex| {
        if tex == fill {
            (Rect::ZERO, stand_in_fill(ui))
        } else {
            (if tex == blobs { Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)) } else { uv }, Color32::WHITE)
        }
    });
    glint(ui, rect, corners, Color32::WHITE);
}

pub fn stand_in_fill(ui: &Ui) -> Color32 {
    Color32::from_gray(if ui.visuals().dark_mode { 52 } else { 205 })
}

/// Set around views whose covers go without the edge (the home page's quick tiles).
pub fn no_glint(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(no_glint_id(), on));
}

pub fn glint_off(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(no_glint_id())).unwrap_or(false)
}

fn no_glint_id() -> egui::Id {
    egui::Id::NULL.with("no-glint")
}

/// The hairline edge on every cover, as BitChord's `thumbnailBorder`: 1dp, white at 15% on dark, black on light.
pub fn glint(ui: &Ui, rect: Rect, corners: CornerRadius, tint: Color32) {
    if rect.width().min(rect.height()) >= 20. && !glint_off(ui.ctx()) {
        let ink = if ui.visuals().dark_mode { Color32::WHITE } else { Color32::BLACK };
        ui.painter().rect_stroke(rect, corners, egui::Stroke::new(1., ink.gamma_multiply(0.15 * tint.a() as f32 / 255.)), egui::StrokeKind::Inside);
    }
}

/// uri -> (grey texture, `None` while decoding or if that failed; pass it was last drawn in).
type GrayCovers = HashMap<String, (Option<egui::TextureHandle>, u64)>;

/// Drops the least recently used entries down to below `cap`, but never one used in this pass or the last (it is on screen).
fn evict_lru<V>(m: &mut HashMap<String, (V, u64)>, cap: usize, now: u64) {
    while m.len() >= cap {
        let Some(k) = m.iter().filter(|(_, v)| v.1 + 1 < now).min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone()) else { break };
        m.remove(&k);
    }
}

/// A greyscale copy of the cover at `uri`, decoded once off the UI thread from the bytes the colour version already loaded;
/// `None` until it is ready.
fn gray_texture(ctx: &Context, uri: &str) -> Option<egui::TextureHandle> {
    let cache = egui::Id::NULL.with("gray-covers");
    let now = ctx.cumulative_pass_nr();
    let hit = ctx.data_mut(|d| d.get_temp_mut_or_default::<GrayCovers>(cache).get_mut(uri).map(|e| {
        e.1 = now;
        e.0.clone()
    }));
    if let Some(t) = hit {
        return t;
    }
    let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = ctx.try_load_bytes(uri) else { return None };
    ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_default::<GrayCovers>(cache);
        evict_lru(m, 16, now);
        m.insert(uri.to_owned(), (None, now));
    });
    let (ctx, uri) = (ctx.clone(), uri.to_owned());
    std::thread::spawn(move || {
        let Ok(img) = image::load_from_memory(&bytes) else { return };
        let img = img.grayscale().to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let tex = ctx.load_texture(format!("gray:{uri}"), egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR);
        // Evicted (or trimmed) meanwhile: drop it rather than bring the entry back.
        ctx.data_mut(|d| d.get_temp_mut_or_default::<GrayCovers>(cache).get_mut(&uri).map(|e| e.0 = Some(tex)));
        ctx.request_repaint();
    });
    None
}

/// Fills the union of pills (stadiums) on one row as a single antialiased surface, so translucent pills that overlap or meet
/// read as one shape bridging between them instead of stacking. Every rect must share the first one's height and centre line.
pub fn pill_union(p: &Painter, pills: &[Rect], color: Color32) {
    p.add(pill_union_mesh(pills, color, 1. / p.ctx().pixels_per_point()));
}

/// [`pill_union`]'s mesh, sampled every `px` points.
fn pill_union_mesh(pills: &[Rect], color: Color32, px: f32) -> egui::Mesh {
    let mut m = egui::Mesh::default();
    let Some(first) = pills.first() else { return m };
    let (c, r) = (first.center().y, first.height() / 2.);
    // Half-height of the union at `x`, `None` outside every pill.
    let half = |x: f32| {
        pills.iter().filter(|q| (q.min.x..=q.max.x).contains(&x)).map(|q| {
            let d = (x - x.clamp(q.min.x + r, (q.max.x - r).max(q.min.x + r))).abs();
            (r * r - d * d).max(0.).sqrt()
        }).reduce(f32::max)
    };
    let (lo, hi) = pills.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), q| (a.min(q.min.x), b.max(q.max.x)));
    let mut xs: Vec<f32> = (0..=((hi - lo) / px) as usize).map(|i| lo + i as f32 * px).chain(pills.iter().flat_map(|q| [q.min.x, q.max.x])).collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < px * 0.25);
    // Each run of covered x is one outline: the top edge left to right, then the bottom edge back.
    let mut run: Vec<(f32, f32)> = vec![];
    for x in xs.into_iter().chain([f32::NAN]) {
        match half(x) {
            Some(h) => run.push((x, h)),
            None if run.len() > 1 => {
                let n = run.len();
                let ring: Vec<Pos2> = run.iter().map(|&(x, h)| egui::pos2(x, c - h)).chain(run[1..n - 1].iter().rev().map(|&(x, h)| egui::pos2(x, c + h))).collect();
                let base = m.vertices.len() as u32;
                let k = ring.len();
                for (i, &at) in ring.iter().enumerate() {
                    m.colored_vertex(at, color);
                    // Clockwise on screen, so the outward normal is the tangent turned left.
                    let t = (ring[(i + 1) % k] - ring[(i + k - 1) % k]).normalized();
                    m.colored_vertex(at + egui::vec2(t.y, -t.x) * px, Color32::TRANSPARENT);
                }
                let v = |i: usize| base + 2 * (i % k) as u32;
                // Fill: quads between the top edge and the bottom edge below it.
                let bottom = |i: usize| if i == 0 || i == n - 1 { i } else { k - i };
                for i in 0..n - 1 {
                    m.indices.extend([v(i), v(i + 1), v(bottom(i + 1)), v(i), v(bottom(i + 1)), v(bottom(i))]);
                }
                // Feather: a one-pixel band fading out along the outline.
                for i in 0..k {
                    let (a, b) = (v(i), v(i + 1));
                    m.indices.extend([a, b, b + 1, a, b + 1, a + 1]);
                }
                run.clear();
            }
            None => run.clear(),
        }
    }
    m
}

/// Multiplies the alpha of everything painted on `layer` since shape index `start` by `alpha(pos)` at each vertex: the gradient
/// mask egui lacks. Those shapes are tessellated here, so their own fades and clips stay as drawn.
// ponytail: tessellated with the font atlas size as it is now; a glyph rasterised later this frame that grows the atlas would
// misplace this text for that one frame.
pub fn fade_painted(ctx: &Context, layer: egui::LayerId, start: usize, bends: &[f32], alpha: impl Fn(egui::Pos2) -> f32) {
    let lines: Vec<(usize, f32)> = bends.iter().map(|&y| (1, y)).collect();
    fade_shapes(ctx, layer, start, |_| true, &lines, alpha);
}

/// Fades what was painted on `ui`'s layer since `start`, inside `area`, towards its edges, leaving whatever lies beneath
/// alone. `depth` and `strength` (0..1) go top, bottom, left, right; 0 leaves that side as it is.
pub fn fade_content(ui: &egui::Ui, start: usize, area: Rect, depth: [f32; 4], strength: [f32; 4]) {
    let on: [bool; 4] = std::array::from_fn(|i| depth[i] > 0. && strength[i] > 0.);
    if on == [false; 4] {
        return;
    }
    let inside = area.expand(1.);
    // Runs every frame, so only what reaches into a fading strip is tessellated.
    let wanted = |c: &egui::epaint::ClippedShape| {
        let b = c.shape.visual_bounding_rect().intersect(c.clip_rect);
        inside.contains_rect(c.clip_rect)
            && b.is_positive()
            && (on[0] && b.min.y < area.min.y + depth[0]
                || on[1] && b.max.y > area.max.y - depth[1]
                || on[2] && b.min.x < area.min.x + depth[2]
                || on[3] && b.max.x > area.max.x - depth[3])
    };
    fade_shapes(ui.ctx(), ui.layer_id(), start, wanted, &fade_lines(area, depth, on), |p| fade_alpha(p, area, depth, strength));
}

/// Where the ramps need vertices, as (axis, position).
fn fade_lines(area: Rect, depth: [f32; 4], on: [bool; 4]) -> Vec<(usize, f32)> {
    let edges = [(1, area.min.y, 1.), (1, area.max.y, -1.), (0, area.min.x, 1.), (0, area.max.x, -1.)];
    let mut lines = vec![];
    for (i, (axis, edge, inward)) in edges.into_iter().enumerate() {
        if on[i] {
            // The top ramp stays empty for its first fifth.
            let from = if i == 0 { 0.2 } else { 0. };
            lines.extend((0..=6).map(|k| (axis, edge + inward * depth[i] * egui::lerp(from..=1., k as f32 / 6.))));
        }
    }
    lines
}

fn fade_alpha(p: egui::Pos2, area: Rect, depth: [f32; 4], strength: [f32; 4]) -> f32 {
    let dist = [p.y - area.min.y, area.max.y - p.y, p.x - area.min.x, area.max.x - p.x];
    (0..4).filter(|&i| depth[i] > 0.).fold(1., |a, i| {
        let from = if i == 0 { 0.2 } else { 0. };
        if dist[i] >= depth[i] {
            return a;
        }
        let k = ((dist[i] / depth[i] - from) / (1. - from)).clamp(0., 1.);
        a * (1. - strength[i] * (1. - k * k * (3. - 2. * k)))
    })
}

fn fade_shapes(ctx: &Context, layer: egui::LayerId, start: usize, wanted: impl Fn(&egui::epaint::ClippedShape) -> bool, lines: &[(usize, f32)], alpha: impl Fn(egui::Pos2) -> f32) {
    let opts = ctx.tessellation_options(|o| *o);
    let mut tess = egui::epaint::Tessellator::new(ctx.pixels_per_point(), opts, ctx.fonts(|f| f.font_image_size()), vec![]);
    let (pass, stacked) = ctx.data(|d| d.get_temp::<Stacked>(egui::Id::NULL.with("stacked"))).unwrap_or_default();
    let stacked = if pass == ctx.cumulative_pass_nr() { stacked } else { HashMap::new() };
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for i in start..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |c| {
                // A callback can't be tessellated, and a mixed group may hold several textures; neither is drawn in a list.
                if matches!(c.shape, egui::Shape::Callback(_) | egui::Shape::Vec(_) | egui::Shape::Noop) || !wanted(c) {
                    return;
                }
                let mut m = egui::Mesh { texture_id: c.shape.texture_id(), ..Default::default() };
                tess.set_clip_rect(c.clip_rect);
                tess.tessellate_shape(std::mem::replace(&mut c.shape, egui::Shape::Noop), &mut m);
                let part = stacked.get(&(layer, i)).map(|&(a, over)| Layer { tex: m.texture_id, a, over });
                mask(&mut m, lines, part, &alpha);
                c.shape = egui::Shape::mesh(m);
            });
        }
    });
}

/// Alpha only changes at vertices, so a tall shape needs some wherever the gradient bends. Without them a row cut off by
/// the list's edge stays visible there, ending in a hard line.
/// `part`: what the shape is of a [`stack`], if it is.
fn mask(m: &mut egui::Mesh, lines: &[(usize, f32)], part: Option<Layer>, alpha: impl Fn(egui::Pos2) -> f32) {
    // Most shapes reach only a few of the lines, and cutting never moves these bounds.
    let b = m.calc_bounds();
    let lines: Vec<(usize, f32)> = lines.iter().copied().filter(|&(axis, at)| b.min[axis] < at && at <= b.max[axis]).collect();
    split_at(m, &lines);
    for v in &mut m.vertices {
        let by = alpha(v.pos);
        if by >= 1. && part.is_none() {
            continue;
        }
        let now = v.color.a() as f32 / 255.;
        v.color = v.color.gamma_multiply(match part {
            Some(l) if now > 0. => l.faded(now, by) / now,
            _ => by,
        });
    }
}

/// Cuts every triangle crossing one of `lines` (axis 0: x, 1: y) along it, leaving the picture as it was but with vertices on
/// the lines. Goes over the mesh once however many lines there are: this runs on whole pages every frame.
fn split_at(m: &mut egui::Mesh, lines: &[(usize, f32)]) {
    if lines.is_empty() {
        return;
    }
    let crossed = |v: &[egui::epaint::Vertex], t: &[u32]| {
        let [a, b, c] = [0, 1, 2].map(|k| v[t[k] as usize].pos);
        let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
        lines.iter().any(|&(axis, at)| lo[axis] < at && at <= hi[axis])
    };
    // The triangles before the first one cut stay where they are.
    let Some(first) = m.indices.chunks_exact(3).position(|t| crossed(&m.vertices, t)) else { return };
    let rest = m.indices.split_off(first * 3);
    m.indices.reserve(rest.len() + rest.len() / 2);
    let (mut now, mut next): (Vec<[u32; 3]>, Vec<[u32; 3]>) = (vec![], vec![]);
    // Neighbours in a rounded picture's fan are cut on the edge they share: the latest cuts, as (from, to, line) and the vertex.
    let (mut made, mut at_made) = ([([u32::MAX; 3], 0); 32], 0);
    for t in rest.chunks_exact(3) {
        if !crossed(&m.vertices, t) {
            m.indices.extend_from_slice(t);
            continue;
        }
        now.clear();
        now.push([t[0], t[1], t[2]]);
        for (line, &(axis, at)) in lines.iter().enumerate() {
            next.clear();
            for &t in &now {
                let above = t.map(|i| m.vertices[i as usize].pos[axis] < at);
                if above[0] == above[1] && above[1] == above[2] {
                    next.push(t);
                    continue;
                }
                // `a` is the corner alone on its side of the line.
                let k = (0..3).find(|&k| above[k] != above[(k + 1) % 3] && above[k] != above[(k + 2) % 3]).unwrap_or(0);
                let [a, b, c] = [0, 1, 2].map(|i| t[(k + i) % 3]);
                let mut cut = |to: u32| {
                    let edge = [a.min(to), a.max(to), line as u32];
                    if let Some(&(_, v)) = made.iter().find(|m| m.0 == edge) {
                        return v;
                    }
                    let (p, q) = (m.vertices[edge[0] as usize], m.vertices[edge[1] as usize]);
                    let f = (at - p.pos[axis]) / (q.pos[axis] - p.pos[axis]);
                    // Without `round`, a function call on x86-64, and only for the few edges that change colour.
                    let mix = |i: usize| (egui::lerp(p.color[i] as f32..=q.color[i] as f32, f) + 0.5) as u8;
                    let color = if p.color == q.color { p.color } else { Color32::from_rgba_premultiplied(mix(0), mix(1), mix(2), mix(3)) };
                    m.vertices.push(egui::epaint::Vertex { pos: p.pos.lerp(q.pos, f), uv: p.uv.lerp(q.uv, f), color });
                    let v = m.vertices.len() as u32 - 1;
                    made[at_made % made.len()] = (edge, v);
                    at_made += 1;
                    v
                };
                let (ab, ac) = (cut(b), cut(c));
                next.extend([[a, ab, ac], [ab, b, c], [ab, c, ac]]);
            }
            std::mem::swap(&mut now, &mut next);
        }
        m.indices.extend(now.iter().flatten());
    }
}

/// Texels of transparent margin around the media in an [`ambient_image`]; its blur spills into them.
pub const GLOW_PAD: usize = 16;
/// Texels across the media in an [`ambient_image`].
pub const GLOW_W: usize = 48;

/// A small, saturated, heavily blurred copy of an RGBA image for ambient light, inside a [`GLOW_PAD`] margin its light spills
/// into, so drawn over the media grown by that margin it glows outwards like CSS `blur()` on a copy of the media. Premultiplied.
/// Box-averaged from a sparse grid of samples, so a 1080p frame costs well under a millisecond.
pub fn ambient_image(w: u32, h: u32, rgba: &[u8]) -> Option<ColorImage> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let (cw, ch) = (GLOW_W, ((GLOW_W * h) as f32 / w as f32).round().clamp(8., 96.) as usize);
    let (tw, th) = (cw + 2 * GLOW_PAD, ch + 2 * GLOW_PAD);
    let mut buf = image::RgbaImage::new(tw as u32, th as u32);
    for y in 0..ch {
        let (y0, y1) = (y * h / ch, ((y + 1) * h / ch).max(y * h / ch + 1));
        for x in 0..cw {
            let (x0, x1) = (x * w / cw, ((x + 1) * w / cw).max(x * w / cw + 1));
            let (mut sum, mut n) = ([0u32; 3], 0);
            for sy in (y0..y1).step_by(((y1 - y0) / 4).max(1)) {
                for sx in (x0..x1).step_by(((x1 - x0) / 4).max(1)) {
                    let i = (sy * w + sx) * 4;
                    for c in 0..3 {
                        sum[c] += rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let [r, g, b] = sum.map(|v| v as f32 / n as f32);
            let grey = 0.3 * r + 0.59 * g + 0.11 * b;
            // Saturated and lifted a little, so the light reads as coloured light rather than a dim smear.
            let c = |v: f32| ((grey + (v - grey) * 1.8) * 1.15).clamp(0., 255.) as u8;
            buf.put_pixel((x + GLOW_PAD) as u32, (y + GLOW_PAD) as u32, image::Rgba([c(r), c(g), c(b), 255]));
        }
    }
    // Sigma ~4.5 texels: smooth enough that magnifying it ~20x with bilinear filtering shows no texel structure.
    let soft = image::imageops::blur(&buf, 4.5);
    Some(ColorImage::from_rgba_premultiplied([tw, th], soft.as_raw()))
}

/// Same ambient light image as [`ambient_image`], computed directly from tightly packed YUV420p planes
/// (BT.709 limited range) without materializing an RGBA copy of the frame.
#[cfg_attr(any(target_os = "android", not(feature = "video")), allow(dead_code))]
pub fn ambient_image_yuv420(w: u32, h: u32, yuv: &[u8]) -> Option<ColorImage> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let y_len = w * h;
    let (uv_w, uv_h) = (w.div_ceil(2), h.div_ceil(2));
    let uv_len = uv_w * uv_h;
    if yuv.len() < y_len + 2 * uv_len {
        return None;
    }
    let (y_plane, rest) = yuv.split_at(y_len);
    let (u_plane, v_plane) = rest.split_at(uv_len);
    let (cw, ch) = (GLOW_W, ((GLOW_W * h) as f32 / w as f32).round().clamp(8., 96.) as usize);
    let (tw, th) = (cw + 2 * GLOW_PAD, ch + 2 * GLOW_PAD);
    let mut buf = image::RgbaImage::new(tw as u32, th as u32);
    for y in 0..ch {
        let (y0, y1) = (y * h / ch, ((y + 1) * h / ch).max(y * h / ch + 1));
        for x in 0..cw {
            let (x0, x1) = (x * w / cw, ((x + 1) * w / cw).max(x * w / cw + 1));
            let (mut sy_sum, mut su_sum, mut sv_sum, mut n) = (0u32, 0u32, 0u32, 0u32);
            for sy in (y0..y1).step_by(((y1 - y0) / 4).max(1)) {
                let uy = (sy / 2) * uv_w;
                let yy = sy * w;
                for sx in (x0..x1).step_by(((x1 - x0) / 4).max(1)) {
                    let uv = uy + sx / 2;
                    sy_sum += y_plane[yy + sx] as u32;
                    su_sum += u_plane[uv] as u32;
                    sv_sum += v_plane[uv] as u32;
                    n += 1;
                }
            }
            let nf = n as f32;
            let yc = 298. * (sy_sum as f32 / nf - 16.);
            let d = su_sum as f32 / nf - 128.;
            let e = sv_sum as f32 / nf - 128.;
            let r = ((yc + 459. * e) / 256.).clamp(0., 255.);
            let g = ((yc - 55. * d - 136. * e) / 256.).clamp(0., 255.);
            let b = ((yc + 541. * d) / 256.).clamp(0., 255.);
            let grey = 0.3 * r + 0.59 * g + 0.11 * b;
            let c = |v: f32| ((grey + (v - grey) * 1.8) * 1.15).clamp(0., 255.) as u8;
            buf.put_pixel((x + GLOW_PAD) as u32, (y + GLOW_PAD) as u32, image::Rgba([c(r), c(g), c(b), 255]));
        }
    }
    let soft = image::imageops::blur(&buf, 4.5);
    Some(ColorImage::from_rgba_premultiplied([tw, th], soft.as_raw()))
}

/// [`ambient_image`] of the cover at `url`, decoded once from the bytes of the one loaded for a `size` slot; `None` until it is there.
pub fn ambient_cover(ctx: &Context, url: &str, size: egui::Vec2) -> Option<TextureId> {
    let cache = egui::Id::NULL.with("ambient-covers");
    let now = ctx.cumulative_pass_nr();
    if let Some(t) = ctx.data_mut(|d| d.get_temp_mut_or_default::<HashMap<String, (egui::TextureHandle, u64)>>(cache).get_mut(url).map(|e| {
        e.1 = now;
        e.0.id()
    })) {
        return Some(t);
    }
    let (_, uri) = cover_loaded(ctx, url, size)?;
    let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = ctx.try_load_bytes(&uri) else { return None };
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let tex = ctx.load_texture("ambient", ambient_image(img.width(), img.height(), img.as_raw())?, egui::TextureOptions::LINEAR);
    let id = tex.id();
    ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_default::<HashMap<String, (egui::TextureHandle, u64)>>(cache);
        evict_lru(m, 16, now);
        m.insert(url.to_owned(), (tex, now));
    });
    Some(id)
}

/// [`paint_cover`] in greyscale (the colour cover shows for the frame or two until the grey copy is decoded).
pub fn paint_cover_gray(ui: &Ui, url: &str, rect: Rect, corners: CornerRadius, tint: Color32) {
    let (cover, k, _) = progress(ui.ctx(), url, rect.size());
    let tint = tint.gamma_multiply(smooth(k));
    let Some((color, uri)) = cover else { return };
    let uv = crop_uv(color.size.x / color.size.y, rect.width() / rect.height());
    let texture = gray_texture(ui.ctx(), &uri).map_or(color, |h| SizedTexture::from_handle(&h));
    Image::new(texture).fit_to_exact_size(rect.size()).uv(uv).corner_radius(corners).tint(tint).paint_at(ui, rect);
    glint(ui, rect, corners, tint);
}

/// Width / height of the cover at `url` once it has loaded for a `size` slot (video thumbnails are ~16:9, songs 1:1).
/// Set by the "Square video thumbnails" option.
pub static CROP_VIDEOS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the playing video's real aspect is remembered (its thumbnail's differs), so later plays start at it.
pub fn vratio_id(vid: &str) -> egui::Id {
    egui::Id::NULL.with(("vratio", vid))
}

/// [`cover_aspect`] for slots that show a wide picture whole: `None` when videos are set to be cropped square.
pub fn wide_aspect(ctx: &Context, url: &str, size: egui::Vec2) -> Option<f32> {
    if CROP_VIDEOS.load(std::sync::atomic::Ordering::Relaxed) { None } else { cover_aspect(ctx, url, size) }
}

pub fn cover_aspect(ctx: &Context, url: &str, size: egui::Vec2) -> Option<f32> {
    cover_texture(ctx, url, size).map(|t| t.size.x / t.size.y)
}

/// Starts loading the cover `paint_cover` would draw for a `size` slot, so it is ready when it is shown.
pub fn preload_cover(ctx: &Context, url: &str, size: egui::Vec2) {
    let _ = cover_texture(ctx, url, size);
}

/// Spotify's album covers come in three sizes, told apart by the start of the picture's id.
const SPOTIFY_COVERS: [(u32, &str); 3] = [(64, "/image/ab67616d00004851"), (300, "/image/ab67616d00001e02"), (u32::MAX, "/image/ab67616d0000b273")];

/// Rewrites a YouTube `=wN-hN` or `=sN` size suffix so its longer side is `px`, keeping the aspect ratio (video thumbnails are 16:9),
/// and a Spotify album cover to the smallest that has `px`; other URLs pass through.
pub fn sized_url(url: &str, px: u32) -> String {
    if url.starts_with("https://i.scdn.co/") {
        if let Some((_, now)) = SPOTIFY_COVERS.iter().find(|(_, id)| url.contains(id)) {
            let fit = SPOTIFY_COVERS.iter().find(|(side, _)| px <= *side).unwrap();
            return url.replacen(now, fit.1, 1);
        }
    }
    // Google's other form, for square pictures: `=s576`, perhaps with more behind a dash.
    if let Some((base, rest)) = url.rsplit_once("=s").filter(|_| url.contains("googleusercontent.com/") || url.contains("ggpht.com/")) {
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && (n == rest.len() || rest[n..].starts_with('-')) {
            return format!("{base}=s{px}{}", &rest[n..]);
        }
    }
    let Some(at) = url.find("=w") else { return url.to_string() };
    let rest = &url[at + 2..];
    let w = rest.bytes().take_while(u8::is_ascii_digit).count();
    let Some(h) = rest[w..].strip_prefix("-h") else { return url.to_string() };
    let n = h.bytes().take_while(u8::is_ascii_digit).count();
    if w == 0 || n == 0 {
        return url.to_string();
    }
    let (sw, sh): (f32, f32) = (rest[..w].parse().unwrap_or(1.), h[..n].parse().unwrap_or(1.));
    let k = px as f32 / sw.max(sh);
    format!("{}{}-h{}{}", &url[..at + 2], (sw * k).round() as u32, (sh * k).round() as u32, &h[n..])
}

/// How bright text that has not been sung yet is, as a share of full: upcoming words and the line after the current one alike.
pub const UNSUNG: f32 = 0.5;

/// How long each point of a word takes to light up, at least and at most, and how wide the soft edge is meant to be in points:
/// quick syllables blend into each other, and a held word gets a broad edge rather than a crawling line.
const WIPE_SECS: [f32; 2] = [0.35, 0.7];
const WIPE_PX: f32 = 28.;
/// How far ahead of being sung a point starts to light, so that it is seen to keep time.
const WIPE_LEAD: f32 = 0.12;
/// How long a line goes on being drawn word by word after its last word, while that finishes lighting and the line sinks back.
pub const WORD_TAIL: f32 = 0.9;

/// How lit, how far risen and how glowing (each 0..=1) the point `frac` of the way through a word `width` points wide is at `t`.
fn sweep(w: &crate::backend::Word, frac: f32, width: f32, t: f32) -> (f32, f32, f32) {
    let dur = (w.e - w.s).max(0.);
    let fade = (dur * WIPE_PX / width.max(1.)).clamp(WIPE_SECS[0], WIPE_SECS[1]);
    let since = t - (w.s + dur * frac.clamp(0., 1.)) + WIPE_LEAD;
    let light = smooth(since / fade);
    (light, smooth(since / (fade * 1.2)), light * (1. - smooth(since / (WORD_TAIL + WIPE_LEAD))))
}

/// A word, or the part of one on a single row of a wrapped line: glyphs `from..to`, where the first sits in the line galley,
/// and how much of the word's width lies before it.
struct Chunk {
    word: usize,
    from: usize,
    to: usize,
    at: egui::Vec2,
    before: f32,
    width: f32,
    /// Started on a zero-width ligature continuation glyph (e.g. `lit` + `tle` across a `tt` ligature).
    continuation: bool,
}

fn word_chunks(g: &egui::Galley, chars: &[char], words: &[crate::backend::Word]) -> (Vec<Chunk>, Vec<f32>) {
    let mut owner = vec![usize::MAX; chars.len()];
    for (k, w) in words.iter().enumerate() {
        owner[w.from.min(chars.len())..w.to.min(chars.len())].fill(k);
    }
    let (mut chunks, mut total, mut ci) = (Vec::<Chunk>::new(), vec![0f32; words.len()], 0usize);
    for pr in &g.rows {
        let mut cur: Option<usize> = None;
        for gl in &pr.row.glyphs {
            // Map each laid-out glyph back to its char index in `g.text()`, skipping whitespace/control chars elided at wraps.
            let idx = if ci < chars.len() && chars[ci] == gl.chr {
                ci
            } else if let Some(off) = chars[ci..].iter().position(|&c| c == gl.chr).filter(|&o| chars[ci..ci + o].iter().all(|c| c.is_whitespace() || c.is_control())) {
                ci + off
            } else if ci < chars.len() {
                ci
            } else {
                continue;
            };
            ci = idx + 1;
            let k = owner[idx];
            if k >= words.len() {
                cur = None;
                continue;
            }
            let c = match cur.filter(|&c| chunks[c].word == k && chunks[c].to == idx) {
                Some(c) => c,
                None => {
                    chunks.push(Chunk {
                        word: k,
                        from: idx,
                        to: idx,
                        at: egui::vec2(pr.pos.x + gl.pos.x, pr.pos.y),
                        before: total[k],
                        width: 0.,
                        continuation: gl.advance_width == 0. && !gl.chr.is_whitespace(),
                    });
                    cur = Some(chunks.len() - 1);
                    chunks.len() - 1
                }
            };
            chunks[c].to = idx + 1;
            chunks[c].width += gl.advance_width;
            total[k] += gl.advance_width;
        }
    }
    (chunks, total)
}

/// Builds a `LayoutJob` for a lyric line, putting each timed word/syllable in its own `LayoutSection`.
/// HarfBuzz never forms ligatures across section boundaries, so syllables like `lit` + `tle` never merge into a `tt`
/// ligature in the full line galley and match `word_line`'s per-syllable layout 1:1.
pub fn lyrics_layout_job(text: &str, words: &[crate::backend::Word], fmt: egui::TextFormat, wrap: f32, halign: egui::Align) -> egui::text::LayoutJob {
    use egui::text::ByteIndex;
    let mut j = egui::text::LayoutJob { text: text.to_owned(), wrap: egui::text::TextWrapping { max_width: wrap, ..Default::default() }, halign, ..Default::default() };
    if words.is_empty() || text.is_empty() {
        j.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: ByteIndex(0)..ByteIndex(text.len()), format: fmt });
        return j;
    }
    let byte_of: Vec<usize> = text.char_indices().map(|(b, _)| b).chain(std::iter::once(text.len())).collect();
    let n = byte_of.len() - 1;
    let mut pos = 0usize;
    let mut push = |a: usize, b: usize| {
        if a < b {
            j.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: ByteIndex(byte_of[a])..ByteIndex(byte_of[b]), format: fmt.clone() });
        }
    };
    for w in words {
        let (a, b) = (w.from.min(n), w.to.min(n));
        if a < pos || a >= b {
            continue;
        }
        push(pos, a);
        push(a, b);
        pos = b;
    }
    push(pos, n);
    if j.sections.is_empty() {
        j.sections.push(egui::text::LayoutSection { leading_space: 0., byte_range: ByteIndex(0)..ByteIndex(text.len()), format: fmt });
    }
    j
}

/// A synced line drawn word by word at time `t`, its text going from alpha `dim` to `alpha`. Light runs through the words with a
/// soft edge, and each letter floats up by `lift` as the light reaches it, with a passing glow. Sung words stay up until the line
/// is over, and then sink back together.
pub fn word_line(p: &Painter, g: &std::sync::Arc<egui::Galley>, pos: Pos2, words: &[crate::backend::Word], t: f32, color: Color32, [dim, alpha]: [f32; 2], lift: f32) {
    // The line's own format, so that the words match it.
    let Some(fmt) = g.job.sections.first().map(|s| s.format.clone()) else { return };
    let chars: Vec<char> = g.text().chars().collect();
    let (chunks, total) = word_chunks(g, &chars, words);
    let end = words.iter().map(|w| w.e).fold(f32::NEG_INFINITY, f32::max);
    let lift = lift * (1. - smooth((t - end) / WORD_TAIL));
    let (mut prev_row_y, mut prev_to, mut prev_end_x) = (f32::NAN, usize::MAX, 0.0f32);
    for ch in &chunks {
        let (k, w) = (ch.word, &words[ch.word]);
        let word = p.layout_job(egui::text::LayoutJob::single_section(chars[ch.from..ch.to].iter().collect(), fmt.clone()));
        let word_w = word.size().x;
        let at_x = if ch.continuation && (ch.at.y - prev_row_y).abs() < 0.5 && prev_to == ch.from {
            prev_end_x
        } else {
            ch.at.x
        };
        prev_row_y = ch.at.y;
        prev_to = ch.to;
        prev_end_x = at_x + word_w;
        let word_total = if ch.continuation { total[k].max(ch.before + word_w) } else { total[k] };
        let origin = pos + egui::vec2(at_x, ch.at.y);
        if t <= w.s - WIPE_LEAD {
            p.galley_with_override_text_color(origin, word, color.gamma_multiply(dim));
            continue;
        }
        let at = |x: f32| sweep(w, (ch.before + x) / word_total.max(0.01), word_total, t);
        if t < w.e + WORD_TAIL {
            glow_wiped(p, &word, origin, color.gamma_multiply(alpha * 0.6), |x| at(x).2);
        }
        let mut lit = (*word).clone();
        for pr in &mut lit.rows {
            let row = std::sync::Arc::make_mut(&mut pr.row);
            let range = row.visuals.glyph_vertex_range.clone();
            // Four corners a glyph. Moving those rather than the text keeps the rise off the pixel grid, where it would go in steps.
            for glyph in row.visuals.mesh.vertices[range].chunks_mut(4) {
                let mid = glyph.iter().map(|v| v.pos.x).sum::<f32>() / glyph.len() as f32;
                let up = lift * at(mid).1;
                for v in glyph {
                    v.color = color.gamma_multiply(egui::lerp(dim..=alpha, at(v.pos.x).0));
                    v.pos.y -= up;
                }
            }
        }
        p.galley(origin, std::sync::Arc::new(lit), color);
    }
}

/// A soft light: `c` at the centre falling off smoothly to nothing at `r`, as a fan of gradient-coloured rings.
pub fn glow(painter: &Painter, c: Pos2, r: f32, color: Color32) {
    const RINGS: usize = 6;
    const SEGS: usize = 28;
    let mut m = egui::Mesh::default();
    let v = |pos, color| egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color };
    m.vertices.push(v(c, color));
    for i in 1..=RINGS {
        let t = i as f32 / RINGS as f32;
        // Gaussian-ish falloff, forced to zero at the rim.
        let a = ((-3.2 * t * t).exp() - (-3.2f32).exp()) / (1. - (-3.2f32).exp());
        for k in 0..SEGS {
            let ang = k as f32 / SEGS as f32 * std::f32::consts::TAU;
            m.vertices.push(v(c + egui::vec2(ang.cos(), ang.sin()) * r * t, color.gamma_multiply(a)));
        }
    }
    let at = |ring: usize, k: usize| (1 + (ring - 1) * SEGS + k % SEGS) as u32;
    for k in 0..SEGS {
        m.indices.extend([0, at(1, k), at(1, k + 1)]);
        for ring in 1..RINGS {
            let (a, b, c2, d) = (at(ring, k), at(ring, k + 1), at(ring + 1, k + 1), at(ring + 1, k));
            m.indices.extend([a, b, c2, a, c2, d]);
        }
    }
    painter.add(m);
}

/// Vertical fade from transparent to `to` over `rect` (egui has no gradient fill).
pub fn fade_down(painter: &Painter, rect: Rect, to: Color32) {
    painter.add(fade_v(rect, to.gamma_multiply(0.), to));
}

/// Light spilling from the picture at `art` onto the page around it: its blurred copy, strongest at the edge and gone half a side out.
pub fn cover_glow(painter: &Painter, tex: TextureId, art: Rect, alpha: f32) {
    const N: usize = 16;
    let r = art.expand(art.height() * 0.5).translate(egui::vec2(0., art.height() * 0.05));
    let mut m = egui::Mesh::with_texture(tex);
    for i in 0..=N {
        for j in 0..=N {
            let (u, v) = (j as f32 / N as f32, i as f32 / N as f32);
            let d = egui::vec2(u - 0.5, v - 0.5).length() * 2.;
            let k = ((1. - d) / 0.72).clamp(0., 1.);
            // The backdrop texture holds the cover in its top half and a mirror of it below.
            m.vertices.push(egui::epaint::Vertex { pos: r.lerp_inside(egui::vec2(u, v)), uv: egui::pos2(u, v * 0.5), color: Color32::WHITE.gamma_multiply(k * k * (3. - 2. * k) * alpha) });
            if i < N && j < N {
                let a = (i * (N + 1) + j) as u32;
                let b = a + N as u32 + 1;
                m.indices.extend([a, a + 1, b, b, a + 1, b + 1]);
            }
        }
    }
    painter.add(m);
}

/// `tex` over `rect`, `uv` of it, its opacity easing from `color` at the top to nothing at the foot.
pub fn fading(tex: TextureId, rect: Rect, uv: Rect, color: Color32) -> egui::Mesh {
    faded(tex, rect, uv, |m| color.gamma_multiply(m))
}

/// [`fading`], coloured by `ink` of how much of it is left, 1 at the top to 0.
pub fn faded(tex: TextureId, rect: Rect, uv: Rect, ink: impl Fn(f32) -> Color32) -> egui::Mesh {
    const N: u32 = 16;
    let mut m = egui::Mesh::with_texture(tex);
    for i in 0..=N {
        let f = i as f32 / N as f32;
        let color = ink(1. - f * f * (3. - 2. * f));
        for x in [0., 1.] {
            m.vertices.push(egui::epaint::Vertex { pos: rect.lerp_inside(egui::vec2(x, f)), uv: uv.lerp_inside(egui::vec2(x, f)), color });
        }
        if i > 0 {
            let b = i * 2;
            m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
        }
    }
    m
}

/// Fade from transparent to `to`, down or to the right, easing in and out: over a picture a straight ramp shows where it starts.
pub fn fade_soft(painter: &Painter, rect: Rect, to: Color32, right: bool) {
    const N: u32 = 12;
    let mut m = egui::Mesh::default();
    for i in 0..=N {
        let f = i as f32 / N as f32;
        let c = to.gamma_multiply(f * f * (3. - 2. * f));
        let ends = if right {
            let x = egui::lerp(rect.x_range(), f);
            [egui::pos2(x, rect.min.y), egui::pos2(x, rect.max.y)]
        } else {
            let y = egui::lerp(rect.y_range(), f);
            [egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y)]
        };
        for p in ends {
            m.colored_vertex(p, c);
        }
        if i > 0 {
            let b = i * 2;
            m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
        }
    }
    painter.add(m);
}

/// Vertical fade from `to` at the top to transparent at the bottom.
pub fn fade_up(painter: &Painter, rect: Rect, to: Color32) {
    painter.add(fade_v(rect, to, to.gamma_multiply(0.)));
}

/// A vertical gradient quad from `a` at the top to `b` at the bottom.
pub fn fade_v(rect: Rect, a: Color32, b: Color32) -> egui::Mesh {
    let mut m = egui::Mesh::default();
    for (p, c) in [(rect.left_top(), a), (rect.right_top(), a), (rect.right_bottom(), b), (rect.left_bottom(), b)] {
        m.vertices.push(egui::epaint::Vertex { pos: p, uv: egui::epaint::WHITE_UV, color: c });
    }
    m.indices.extend([0, 1, 2, 0, 2, 3]);
    m
}

/// Fades a scroll area's top and bottom edges into `bg` while more content lies past them. Call right after `show`, with the
/// ui the area was shown in, so the fades land over the content.
pub fn scroll_fades<R>(ui: &egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<R>, bg: Color32) {
    let (r, y) = (out.inner_rect, out.state.clamped_offset().y);
    let ctx = ui.ctx();
    let top = ctx.calm_bool(out.id.with("fade-top"), y > 0.5, 0.15);
    let bottom = ctx.calm_bool(out.id.with("fade-bottom"), y + r.height() < out.content_size.y - 0.5, 0.15);
    let p = ui.painter();
    if top > 0. {
        let strip = Rect::from_min_size(r.min, egui::vec2(r.width(), 32.));
        crate::finish::paint_bg(p, fade_v(strip, bg.gamma_multiply(top), Color32::TRANSPARENT), bg);
    }
    if bottom > 0. {
        let strip = Rect::from_min_max(egui::pos2(r.min.x, r.max.y - 40.), r.max);
        crate::finish::paint_bg(p, fade_v(strip, Color32::TRANSPARENT, bg.gamma_multiply(bottom)), bg);
    }
}

/// Scrollbar for a page whose tall header overlaps the top of the scroll area: the track starts at `top` (the header's
/// bottom) instead of behind it. The area itself must hide its own bar. Hover/drag only; hidden when nothing scrolls.
pub fn page_bar<R>(ui: &egui::Ui, id: egui::Id, out: &egui::scroll_area::ScrollAreaOutput<R>, top: f32, color: Color32) {
    let (r, content) = (out.inner_rect, out.content_size.y);
    let view = r.height();
    if content <= view + 0.5 {
        return;
    }
    let track = Rect::from_min_max(egui::pos2(r.max.x - 10., top.max(r.min.y) + 4.), egui::pos2(r.max.x - 2., r.max.y - 4.));
    let th = (track.height() * view / content).max(28.).min(track.height());
    let off = out.state.clamped_offset().y;
    let free = (track.height() - th).max(1.);
    let y = track.min.y + free * off / (content - view);
    let thumb = Rect::from_min_size(egui::pos2(track.min.x, y), egui::vec2(track.width(), th));
    let resp = ui.interact(thumb.expand2(egui::vec2(4., 0.)), id.with("page-bar"), Sense::drag());
    if resp.dragged() {
        let to = (off + resp.drag_delta().y * (content - view) / free).clamp(0., content - view);
        ui.ctx().data_mut(|d| d.insert_temp(ui.scope_id().with("page-bar-set"), to));
        ui.ctx().request_repaint();
    }
    let a = if resp.hovered() || resp.dragged() { 1. } else { 0.6 };
    ui.painter().rect_filled(thumb, 4., color.gamma_multiply(a));
}

/// Offset a [`page_bar`] drag asked for last frame; apply it with `ScrollArea::vertical_scroll_offset` before `show`.
pub fn page_bar_set(ui: &egui::Ui) -> Option<f32> {
    ui.ctx().data_mut(|d| d.remove_temp(ui.scope_id().with("page-bar-set")))
}

/// Horizontal fade into the background `bg` at `strength`: transparent at one edge, solid at the right edge (`solid_right`) or the left one.
pub fn fade_h(painter: &Painter, rect: Rect, bg: Color32, strength: f32, solid_right: bool) {
    let to = bg.gamma_multiply(strength);
    let mut m = egui::Mesh::default();
    let (a, b) = if solid_right { (to.gamma_multiply(0.), to) } else { (to, to.gamma_multiply(0.)) };
    for (p, c) in [(rect.left_top(), a), (rect.right_top(), b), (rect.right_bottom(), b), (rect.left_bottom(), a)] {
        m.vertices.push(egui::epaint::Vertex { pos: p, uv: egui::epaint::WHITE_UV, color: c });
    }
    m.indices.extend([0, 1, 2, 0, 2, 3]);
    crate::finish::paint_bg(painter, m, bg);
}

/// Backdrop dimming (0..255 grey multiplier), baked into the textures.
const DIM: u8 = 150;
/// Sidebar card, light ink: backdrop luminance is untouched below `KNEE` and compressed to stay under `CEIL`.
const KNEE: f32 = 0.04;
const CEIL: f32 = 0.078;
/// Sidebar card, black ink: a cover whose mean lightness behind the controls tops `LIGHT_AT` is not dimmed; luminance below
/// `HI_KNEE` is lifted to stay over `FLOOR`.
const LIGHT_AT: f32 = 0.65;
const HI_KNEE: f32 = 0.6;
const FLOOR: f32 = 0.36;

/// UVs of `r` when the backdrop is laid over `anchor`, the rect the sharp cover fills. The texture's top half is the cover
/// and its bottom half the reflection, so below `anchor` (v past 0.5) the reflection shows; beyond the texture it clamps.
pub fn backdrop_uv(anchor: Rect, r: Rect) -> Rect {
    let u = |x: f32| (x - anchor.min.x) / anchor.width();
    let v = |y: f32| (y - anchor.min.y) / anchor.height() * 0.5;
    Rect::from_min_max(egui::pos2(u(r.min.x), v(r.min.y)), egui::pos2(u(r.max.x), v(r.max.y)))
}

/// The square `r` centre-crops to: pass it as [`backdrop_uv`]'s `anchor` to fill `r` (`background-size: cover`) instead of
/// stretching the cover to its shape. Fullscreen immersive mode uses this; the card keeps the stretch, which tiles the mirror.
pub fn fill_anchor(r: Rect) -> Rect {
    Rect::from_center_size(r.center(), egui::Vec2::splat(r.width().max(r.height())))
}

/// Paints the composed backdrop `layers` over `y0..y1` of `card` with alpha rising 0 -> `alpha`, matching the exact
/// blended backdrop behind the list during crossfades and blur <-> colour-mesh transitions.
#[allow(clippy::too_many_arguments)]
pub fn fade_blur_stack(painter: &Painter, layers: &[Layer], fallback: Color32, card: Rect, anchor: Rect, y0: f32, y1: f32, alpha: f32) {
    const ROWS: usize = 6;
    let uv = backdrop_uv(anchor, Rect::from_x_y_ranges(card.x_range(), y0.min(y1)..=y0.max(y1)));
    let (vy0, vy1) = if y0 <= y1 { (uv.min.y, uv.max.y) } else { (uv.max.y, uv.min.y) };
    let plain = TextureId::default();
    for &l in layers {
        let is_plain = l.tex == plain;
        let mut m = if is_plain { egui::Mesh::default() } else { egui::Mesh::with_texture(l.tex) };
        for i in 0..ROWS {
            let f = i as f32 / (ROWS - 1) as f32;
            let k = f * f * (3. - 2. * f) * alpha;
            let a = k * l.share(k);
            let y = y0 + (y1 - y0) * f;
            let c = if is_plain { fallback.gamma_multiply(a) } else { Color32::WHITE.gamma_multiply(a) };
            if is_plain {
                for x in [card.min.x, card.max.x] {
                    m.colored_vertex(egui::pos2(x, y), c);
                }
            } else {
                let v = vy0 + (vy1 - vy0) * f;
                for (x, u) in [(card.min.x, uv.min.x), (card.max.x, uv.max.x)] {
                    m.vertices.push(egui::epaint::Vertex { pos: egui::pos2(x, y), uv: egui::pos2(u, v), color: c });
                }
            }
            if i > 0 {
                let b = (i * 2) as u32;
                m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
            }
        }
        painter.add(m);
    }
}

/// [`fade_blur`] for a layer that a second fade of share `over` is painted on top of: its alpha is cut so the two stacked fades
/// cover the cover as strongly as one (`1 - (1 - a1)(1 - a2) = a`) instead of compounding.
/// From `y1` the layer holds its full alpha down to `hold` (pass `y1` for no hold).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn fade_blur_under(painter: &Painter, tex: TextureId, card: Rect, anchor: Rect, y0: f32, y1: f32, hold: f32, alpha: f32, over: f32) {
    const ROWS: usize = 6;
    let uv = backdrop_uv(anchor, Rect::from_x_y_ranges(card.x_range(), y0.min(y1)..=y0.max(y1)));
    let (vy0, vy1) = if y0 <= y1 { (uv.min.y, uv.max.y) } else { (uv.max.y, uv.min.y) };
    let mut m = egui::Mesh::with_texture(tex);
    for i in 0..ROWS + (hold != y1) as usize {
        let held = i == ROWS;
        let f = i.min(ROWS - 1) as f32 / (ROWS - 1) as f32;
        let a = f * f * (3. - 2. * f) * alpha;
        // Nothing of this layer shows under a finished one (and `a == over == 1` would be 0 / 0).
        let a = if over < 1. { a * (1. - over) / (1. - a * over) } else { 0. };
        let y = if held { hold } else { y0 + (y1 - y0) * f };
        let c = Color32::WHITE.gamma_multiply(a);
        let v = if held { backdrop_uv(anchor, Rect::from_min_max(egui::pos2(card.min.x, hold), card.max)).min.y } else { vy0 + (vy1 - vy0) * f };
        for (x, u) in [(card.min.x, uv.min.x), (card.max.x, uv.max.x)] {
            m.vertices.push(egui::epaint::Vertex { pos: egui::pos2(x, y), uv: egui::pos2(u, v), color: c });
        }
        if i > 0 {
            let b = (i * 2) as u32;
            m.indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
        }
    }
    painter.add(m);
}

// ---------- textures ----------

/// A cover fetched for the player: its blurred, dimmed backdrop (`tex`, the fullscreen view), the sidebar card's
/// tone-mapped copy (`card`) and whether that one takes black ink (`light`), the same backdrop mapped for the other ink (`alt`),
/// and its dominant tone (hue degrees, chroma),
/// Small CPU copy of the 96x192 blurred card backdrop (24x48) in OKLab for local ink lifting without FBO readbacks.
pub struct SampleGrid {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl SampleGrid {
    fn from_image(img: &ColorImage) -> Self {
        let [iw, ih] = img.size;
        let (w, h) = ((iw / 4).max(1), (ih / 4).max(1));
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let sy = (y * 4 + 2).min(ih - 1);
            for x in 0..w {
                let sx = (x * 4 + 2).min(iw - 1);
                let c = img.pixels[sy * iw + sx];
                let (l, a, b) = crate::theme::oklab([c.r(), c.g(), c.b()]);
                px.push([l, a, b]);
            }
        }
        Self { w, h, px }
    }

    pub fn sample(&self, uv: Pos2) -> [f32; 3] {
        let mirror = |t: f32| {
            let m = t.rem_euclid(2.0);
            if m <= 1.0 { m } else { 2.0 - m }
        };
        let u = mirror(uv.x) * (self.w - 1) as f32;
        let v = mirror(uv.y) * (self.h - 1) as f32;
        let (x0, y0) = ((u.floor() as usize).min(self.w - 1), (v.floor() as usize).min(self.h - 1));
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let at = |x, y| self.px[y * self.w + x];
        let (c00, c10, c01, c11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let mut out = [0.0; 3];
        for ch in 0..3 {
            let top = c00[ch] * (1.0 - fx) + c10[ch] * fx;
            let bot = c01[ch] * (1.0 - fx) + c11[ch] * fx;
            out[ch] = top * (1.0 - fy) + bot * fy;
        }
        out
    }
}

/// Lifts a sampled OKLab backdrop colour into readable foreground ink without sRGB channel clipping.
pub fn lift_oklab([l, a, b]: [f32; 3], solid: bool) -> Color32 {
    let c = (a * a + b * b).sqrt();
    let (l_out, max_c, boost) = if solid {
        ((0.80 + l * 0.18).clamp(0.80, 0.90), 0.12, 1.35)
    } else {
        ((0.72 + l * 0.24).clamp(0.72, 0.86), 0.14, 1.45)
    };
    let scale = if c > 1e-4 { (c * boost).min(max_c) / c } else { 0.0 };
    crate::theme::oklab_to_srgb(l_out, a * scale, b * scale)
}

/// `None` for a grey cover.
struct Art {
    tex: TextureHandle,
    card: TextureHandle,
    alt: TextureHandle,
    card_px: std::sync::Arc<SampleGrid>,
    alt_px: std::sync::Arc<SampleGrid>,
    /// The [`mesh`] behind the card's queue and lyrics, as `card` and `alt`.
    mesh: [(TextureHandle, std::sync::Arc<SampleGrid>); 2],
    light: bool,
    /// Whether the picture itself is bright along its top, where a player's header sits on it.
    top_light: bool,
    tone: Option<(f32, f32)>,
    /// The [`picture`] it was made from.
    of: String,
    /// When it was made.
    at: f64,
    used: u64,
}

struct Backdrop {
    dim: ColorImage,
    card: ColorImage,
    alt: ColorImage,
    card_px: SampleGrid,
    alt_px: SampleGrid,
    mesh: [ColorImage; 2],
    light: bool,
    top_light: bool,
    tone: Option<(f32, f32)>,
}

const MAX_ARTS: usize = if cfg!(any(target_os = "android", target_os = "ios")) { 12 } else { 24 };

/// Light over a whole page from one cover, easing over when the cover or the colour changes.
struct Ambience {
    /// The cover, whether it is the bright kind, and the colour it was tinted to.
    of: (String, bool, Option<(f32, f32)>),
    now: Vec<[f32; 3]>,
    to: Vec<[f32; 3]>,
    tex: TextureHandle,
}

/// Texels across an [`Ambience`].
const AMBIENT: usize = 48;

pub struct Gfx {
    ambience: Option<Ambience>,
    arts: HashMap<String, Art>,
    /// Covers whose fetch failed, and when; they theme like a grey cover instead of leaving the last song's colours up, until retried.
    failed: HashMap<String, std::time::Instant>,
    /// Backdrops being made on a thread, by the cover's URL: the copy each is made from, and where it will arrive.
    making: HashMap<String, (String, std::sync::mpsc::Receiver<Option<Backdrop>>)>,
    tick: u64,
}

impl Gfx {
    pub fn new() -> Self {
        Gfx { ambience: None, arts: HashMap::new(), failed: HashMap::new(), making: HashMap::new(), tick: 0 }
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub fn trim(&mut self) {
        self.arts.clear();
        self.failed.clear();
        self.making.clear();
    }

    fn touch_art(&mut self, url: &str) {
        if let Some(a) = self.arts.get_mut(url) {
            self.tick += 1;
            a.used = self.tick;
        }
    }

    /// The cover the page light is from now.
    pub fn lit_by(&self) -> Option<String> {
        self.ambience.as_ref().map(|a| a.of.0.clone())
    }

    /// A page's ambient light: the cover at `url` blurred past recognition, in its own colours or in shades of `tone`. Comes up out of
    /// `bg`. `None` until the first cover has loaded; after that the last one stays until the next has.
    pub fn ambience(&mut self, ctx: &Context, url: &str, tone: Option<(f32, f32)>, light: bool, bg: Color32) -> Option<TextureId> {
        self.fetch(ctx, url);
        let rgb = |c: &Color32| [c.r() as f32, c.g() as f32, c.b() as f32];
        let image = |px: &[[f32; 3]]| ColorImage::new([AMBIENT; 2], px.iter().map(|p| Color32::from_rgb(p[0].round() as u8, p[1].round() as u8, p[2].round() as u8)).collect());
        if self.ambience.as_ref().is_none_or(|a| a.of.0 != url || a.of.1 != light || a.of.2 != tone) {
            if let Some(grid) = self.card_samples(url, Some(light)) {
                const N: usize = 24;
                // The upper half is the cover, the lower its mirror image.
                let mut px: Vec<_> = (0..N * N).map(|i| grid.sample(egui::pos2((i % N) as f32 / (N - 1) as f32, (i / N) as f32 / (N - 1) as f32 * 0.5))).collect();
                let mean = |f: fn(&[f32; 3]) -> f32| px.iter().map(f).sum::<f32>() / px.len() as f32;
                let (l, c) = (mean(|p| p[0]), mean(|p| p[1].hypot(p[2])));
                // A dark or muted cover would light nothing, so all are brought to about the same strength; a grey one stays grey.
                let (up, gain) = (((if light { 0.86 } else { 0.36 }) - l).max(0.), if c > 0.008 { (0.07 / c).clamp(1., 4.) } else { 1. });
                for p in &mut px {
                    p[0] = (p[0] + up).min(if light { 0.95 } else { 0.44 });
                    (p[1], p[2]) = match tone {
                        Some((hue, c)) => (0.75 * c * hue.to_radians().cos(), 0.75 * c * hue.to_radians().sin()),
                        None => (p[1] * gain, p[2] * gain),
                    };
                }
                let px = px.iter().map(|p| crate::theme::oklab_to_srgb(p[0], p[1], p[2]));
                let to: Vec<_> = blur(&ColorImage::new([N, N], px.collect()), AMBIENT as u32, AMBIENT as u32, 5.).pixels.iter().map(rgb).collect();
                let of = (url.to_owned(), light, tone);
                match &mut self.ambience {
                    Some(a) => (a.of, a.to) = (of, to),
                    None => {
                        let now = vec![rgb(&bg); to.len()];
                        let tex = ctx.load_texture("ambience", image(&now), TextureOptions::LINEAR);
                        self.ambience = Some(Ambience { of, now, to, tex });
                    }
                }
            }
        }
        let a = self.ambience.as_mut()?;
        if a.now != a.to {
            let k = if reduced_motion() { 1. } else { 1. - (-6. * ctx.input(|i| i.stable_dt).min(0.05)).exp() };
            let mut left = 0f32;
            for (n, t) in a.now.iter_mut().zip(&a.to) {
                for (n, t) in n.iter_mut().zip(t) {
                    *n += (t - *n) * k;
                    left = left.max((t - *n).abs());
                }
            }
            if left < 0.5 {
                a.now.clone_from(&a.to);
            }
            a.tex.set(image(&a.now), TextureOptions::LINEAR);
            ctx.request_repaint();
        }
        Some(a.tex.id())
    }

    /// Makes the blurred backdrop and tone of the cover at `url` as soon as any copy of it is loaded, once per URL. Off the UI
    /// thread, so they come a few frames after the cover (see [`art_in`](Self::art_in)).
    pub fn fetch(&mut self, ctx: &Context, url: &str) {
        self.touch_art(url);
        let shown = ctx.data(|d| d.get_temp::<(u32, String)>(shown_id(url))).map(|s| s.1);
        // Made again if that was from a picture standing in for this one (see `continue_as`).
        if self.arts.get(url).is_some_and(|a| shown.as_ref().is_none_or(|s| picture(s) == a.of)) {
            return;
        }
        let small = sized_url(url, 128);
        // A failure (offline for a moment, a CDN hiccup) must not leave the player without its backdrop for the rest of the session.
        match self.failed.get(url) {
            Some(at) if at.elapsed() < std::time::Duration::from_secs(30) => return,
            Some(_) => {
                self.failed.remove(url);
                ctx.forget_image(&small);
            }
            None => {}
        }
        use std::sync::mpsc::TryRecvError;
        let (uri, made) = if let Some((uri, rx)) = self.making.get(url) {
            let made = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                got => got.ok().flatten(),
            };
            let uri = uri.clone();
            self.making.remove(url);
            (uri, made)
        } else {
            // Whichever copy of the cover is loaded serves. A small one is only fetched for a cover that is not on screen.
            let uri = shown.unwrap_or(small);
            match ctx.try_load_bytes(&uri) {
                Ok(egui::load::BytesPoll::Pending { .. }) => return,
                Ok(egui::load::BytesPoll::Ready { bytes, .. }) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = ctx.clone();
                    // If there is no thread to be had `tx` is dropped, which counts as failed.
                    let _ = std::thread::Builder::new().name("backdrop".into()).spawn(move || {
                        let _ = tx.send(make_backdrop(&bytes));
                        ctx.request_repaint();
                    });
                    self.making.insert(url.to_owned(), (uri, rx));
                    return;
                }
                Err(_) => (uri, None),
            }
        };
        touch_cover(ctx, &uri);
        let Some(b) = made else {
            self.failed.insert(url.to_owned(), std::time::Instant::now());
            return;
        };
        if self.arts.len() >= MAX_ARTS {
            if let Some(oldest) = self.arts.iter().min_by_key(|(_, a)| a.used).map(|(u, _)| u.clone()) {
                self.arts.remove(&oldest);
            }
        }
        self.tick += 1;
        // One made over (from a better picture) takes the place of the last without coming in again.
        let at = self.arts.get(url).map_or(ctx.input(|i| i.time), |a| a.at);
        let load = |name, img| ctx.load_texture(name, img, TextureOptions { wrap_mode: egui::TextureWrapMode::MirroredRepeat, ..TextureOptions::LINEAR });
        let mesh = b.mesh.map(|m| {
            let px = std::sync::Arc::new(SampleGrid::from_image(&m));
            (load("backdrop-mesh", m), px)
        });
        self.arts.insert(url.to_owned(), Art { mesh, tex: load("backdrop", b.dim), card: load("backdrop-card", b.card), alt: load("backdrop-alt", b.alt), card_px: b.card_px.into(), alt_px: b.alt_px.into(), light: b.light, top_light: b.top_light, tone: b.tone, of: picture(&uri), at, used: self.tick });
    }

    /// How far in what is drawn from the backdrop or tone at `url` is, 0..1: they arrive after the cover, and would pop.
    pub fn art_in(&self, ctx: &Context, url: &str) -> f32 {
        let Some(a) = self.arts.get(url) else { return 0. };
        let k = if reduced_motion() { 1. } else { ((ctx.input(|i| i.time) - a.at) / 0.2).clamp(0., 1.) as f32 };
        if k < 1. {
            ctx.request_repaint();
        }
        smooth(k)
    }

    /// Blurred cover for the player backdrop; `None` until it has loaded.
    pub fn backdrop(&mut self, ctx: &Context, url: &str) -> Option<TextureId> {
        self.fetch(ctx, url);
        self.touch_art(url);
        self.arts.get(url).map(|a| a.tex.id())
    }

    /// `None` until the cover has been fetched (or has failed); then its dominant (hue, chroma), `Some(None)` when grey or failed.
    pub fn tone(&self, url: &str) -> Option<Option<(f32, f32)>> {
        if self.failed.contains_key(url) {
            return Some(None);
        }
        self.arts.get(url).map(|a| a.tone)
    }

    /// The sidebar card's backdrop, in the bright or dark kind when `force` says so (else whichever suits the cover); `None` until it has loaded.
    pub fn card_backdrop(&mut self, ctx: &Context, url: &str, force: Option<bool>) -> Option<TextureId> {
        self.fetch(ctx, url);
        self.touch_art(url);
        self.arts.get(url).map(|a| if force.is_some_and(|l| l != a.light) { a.alt.id() } else { a.card.id() })
    }

    /// [`Gfx::card_backdrop`]'s colour-field sibling, with its sample grid; `None` until the cover has loaded.
    pub fn card_mesh(&mut self, url: &str, force: Option<bool>) -> Option<(TextureId, std::sync::Arc<SampleGrid>)> {
        self.touch_art(url);
        self.arts.get(url).map(|a| {
            let (tex, px) = &a.mesh[force.is_some_and(|l| l != a.light) as usize];
            (tex.id(), px.clone())
        })
    }

    /// CPU sample grid matching what `card_backdrop` draws for `url` and `force`.
    pub fn card_samples(&self, url: &str, force: Option<bool>) -> Option<std::sync::Arc<SampleGrid>> {
        self.arts.get(url).map(|a| if force.is_some_and(|l| l != a.light) { a.alt_px.clone() } else { a.card_px.clone() })
    }

    /// Whether the card's backdrop at `url` is the bright kind that takes black ink, given the same `force`.
    pub fn card_light(&self, url: &str, force: Option<bool>) -> bool {
        self.arts.get(url).is_some_and(|a| force.unwrap_or(a.light))
    }

    /// Whether the cover is bright along its top edge.
    pub fn top_light(&self, url: &str) -> bool {
        self.arts.get(url).is_some_and(|a| a.top_light)
    }

    /// Whether the cover's own backdrop is the bright kind (stats hero).
    pub fn light(&self, url: &str) -> bool {
        self.arts.get(url).is_some_and(|a| a.light)
    }
}

/// The cover in `bytes`, centre-cropped square, with its vertical flip below it, blurred as one 96x192 backdrop, plus its tone.
/// Blurring across the seam hides the crease a mirrored wrap used to show.
fn make_backdrop(bytes: &[u8]) -> Option<Backdrop> {
    let img = image::load_from_memory(bytes).ok()?;
    // Everything below is a blur or an average, so a small copy gives the same for much less work.
    let k = 128. / img.width().min(img.height()).max(1) as f32;
    let img = if k < 1. { img.thumbnail_exact((img.width() as f32 * k).ceil() as u32, (img.height() as f32 * k).ceil() as u32) } else { img }.to_rgba8();
    let side = img.width().min(img.height());
    let sq = image::imageops::crop_imm(&img, (img.width() - side) / 2, (img.height() - side) / 2, side, side).to_image();
    let tone = tone(sq.pixels().map(|p| [p[0], p[1], p[2]]));
    let strip = side as usize * (side as usize * 3 / 10).max(1);
    let top_light = sq.pixels().take(strip).map(|p| oklab([p[0], p[1], p[2]]).0).sum::<f32>() / strip as f32 > LIGHT_AT;
    let row = side as usize * 4;
    let mut both = sq.as_raw().clone();
    both.extend(sq.as_raw().chunks_exact(row).rev().flatten());
    // 96px with a sigma of 4 keeps the cover's shapes readable; 48px at sigma 6 smeared it into grey clouds once scaled up 7x.
    let out = blur(&ColorImage::from_rgba_unmultiplied([side as usize, 2 * side as usize], &both), 96, 192, 4.);
    let light = is_light(&out);
    let [card, alt] = [light, !light].map(|l| map_pixels(&out, |p| card_pixel(p, l)));
    let field = mesh(&sq);
    let mesh = [light, !light].map(|l| map_pixels(&field, |p| card_pixel(p, l)));
    Some(Backdrop { mesh, dim: map_pixels(&out, dim), card_px: SampleGrid::from_image(&card), alt_px: SampleGrid::from_image(&alt), card, alt, light, top_light, tone })
}

/// The cover as a soft colour field (after BitChord's artwork mesh): the average colour of each cell of a coarse grid,
/// eased between, at the backdrop's size. Flipped so it starts in the colours the cover ends in, and every row under the
/// first is slid round sideways so it doesn't read as a reflection.
fn mesh(sq: &image::RgbaImage) -> ColorImage {
    // Half as many columns as rows: the card is about twice as tall as it is wide, so the cells come out square on it.
    const COLS: usize = 3;
    const ROWS: usize = 6;
    let (w, h) = (96, 192);
    let cells = image::imageops::thumbnail(sq, COLS as u32, ROWS as u32);
    // Seeded by the cover itself, so it lands the same way every time.
    let seed = cells.as_raw().iter().map(|&v| v as usize).sum::<usize>();
    let cell = |x: usize, y: usize| {
        let x = if y == 0 { x } else if seed & 8 == 0 { (x + seed) % COLS } else { (COLS - 1 - x + seed) % COLS };
        let p = cells.get_pixel(x as u32, (ROWS - 1 - y) as u32);
        [p[0], p[1], p[2]].map(f32::from)
    };
    // The cell before `i` of `len` pixels, the one after, and how far between them, eased so cell edges don't crease.
    let at = |i: usize, len: usize, n: usize| {
        let f = ((i as f32 + 0.5) / len as f32 * n as f32 - 0.5).clamp(0., (n - 1) as f32);
        (f as usize, (f as usize + 1).min(n - 1), smooth(f.fract()))
    };
    let px = (0..w * h).map(|i| {
        let ((x0, x1, tx), (y0, y1, ty)) = (at(i % w, w, COLS), at(i / w, h, ROWS));
        let (a, b, c, d) = (cell(x0, y0), cell(x1, y0), cell(x0, y1), cell(x1, y1));
        let [r, g, b] = std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            (top + (c[k] + (d[k] - c[k]) * tx - top) * ty).round() as u8
        });
        Color32::from_rgb(r, g, b)
    });
    blur(&ColorImage::new([w, h], px.collect()), w as u32, h as u32, 4.)
}

fn map_pixels(img: &ColorImage, f: impl Fn([u8; 3]) -> [u8; 3]) -> ColorImage {
    let px = img.pixels.iter().map(|p| {
        let [r, g, b] = f([p.r(), p.g(), p.b()]);
        Color32::from_rgb(r, g, b)
    });
    ColorImage::new(img.size, px.collect())
}

fn dim(p: [u8; 3]) -> [u8; 3] {
    p.map(|v| (v as u32 * DIM as u32 / 255) as u8)
}

/// Whether the undimmed backdrop is bright where the card's text and controls sit (the middle of its height).
fn is_light(img: &ColorImage) -> bool {
    let [w, h] = img.size;
    let band = &img.pixels[w * (h * 5 / 12)..w * (h * 11 / 12)];
    band.iter().map(|p| oklab([p.r(), p.g(), p.b()]).0).sum::<f32>() / band.len() as f32 > LIGHT_AT
}

/// Saturation gain of the dark card backdrop.
const VIBRANCE: f32 = 1.3;
/// One backdrop pixel for the sidebar card, kept far enough from its ink for 4.5:1 whatever the cover: under a luminance
/// ceiling for light ink, over a floor for black.
fn card_pixel(p: [u8; 3], light: bool) -> [u8; 3] {
    let p = if light { p } else { dim(p) };
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut lin = p.map(linear);
    if !light {
        // The player's ink is added onto this, so its colour is the backdrop's: richer, while the ceiling below still
        // holds the brightness down for contrast.
        let y = luma(lin);
        lin = lin.map(|v| (y + (v - y) * VIBRANCE).clamp(0., 1.));
    }
    let y = luma(lin);
    // Approaches `limit` without crossing it, starting with slope 1 at `knee`, so detail survives.
    let soft = |knee: f32, limit: f32| limit - (limit - knee) * (-(y - knee) / (limit - knee)).exp();
    if light && y < HI_KNEE {
        // Towards white rather than scaling up, which would clip saturated colours and cannot lift black.
        let t = (soft(HI_KNEE, FLOOR) - y) / (1. - y);
        lin.map(|v| from_linear(v + (1. - v) * t))
    } else if !light && y > KNEE {
        let k = soft(KNEE, CEIL) / y;
        lin.map(|v| from_linear(v * k))
    } else {
        lin.map(from_linear)
    }
}

/// Dominant hue of the pixels in OKLab, weighted by chroma so vivid pixels win: a mostly grey cover with one red stripe reads red.
/// Averaging a/b over the whole cover would let opposite hues (red and teal) cancel to grey, so the winning 90° sector of the hue wheel is
/// averaged alone. `None` when the result is too grey to theme around.
pub(crate) fn tone(px: impl Iterator<Item = [u8; 3]>) -> Option<(f32, f32)> {
    const BINS: usize = 12;
    let (mut w, mut sums) = ([0f32; BINS], [(0f32, 0f32, 0f32); BINS]);
    for p in px {
        let (_, a, b) = oklab(p);
        let c = (a * a + b * b).sqrt();
        let bin = ((b.atan2(a).to_degrees().rem_euclid(360.) / 360. * BINS as f32) as usize).min(BINS - 1);
        w[bin] += c;
        let s = &mut sums[bin];
        (s.0, s.1, s.2) = (s.0 + a * c, s.1 + b * c, s.2 + c * c);
    }
    // A sector is its bin plus both neighbours, so a hue straddling a bin edge is not split in half.
    let best = (0..BINS).max_by(|&i, &j| {
        let sum = |k: usize| w[(k + BINS - 1) % BINS] + w[k] + w[(k + 1) % BINS];
        sum(i).total_cmp(&sum(j))
    })?;
    let (mut a, mut b, mut cc, mut weight) = (0., 0., 0., 0.);
    for k in [(best + BINS - 1) % BINS, best, (best + 1) % BINS] {
        a += sums[k].0;
        b += sums[k].1;
        cc += sums[k].2;
        weight += w[k];
    }
    let weight = weight.max(1e-6);
    // Chroma-weighted mean chroma of the sector (sum c² / sum c), the same quantity the old vector mean gave for a single hue.
    let c = cc / weight;
    (c > 0.025).then(|| ((b / weight).atan2(a / weight).to_degrees().rem_euclid(360.), c))
}

pub fn sized(id: TextureId, size: f32) -> SizedTexture {
    SizedTexture::new(id, egui::vec2(size, size))
}

/// Mark the playlists whose placeholder cover is drawn by [`list_cover`] rather than loaded from an image URL.
pub const OFFLINE_COVER: &str = "offline-cover";
pub const LIKED_COVER: &str = "liked-cover";

/// The accent of `t` and it lit and shaded, for [`paint_list_cover`]. The art is shaded so the text drawn over it (the theme's
/// on_ax) contrasts: dark edges for light text, light edges for dark text.
fn list_colours(t: &Theme) -> [Color32; 3] {
    let light_text = t.on_ax.r() as u32 + t.on_ax.g() as u32 + t.on_ax.b() as u32 > 382;
    let (hi, lo) = if light_text { (mix(t.ax, Color32::WHITE, 0.2), mix(t.ax, Color32::BLACK, 0.62)) } else { (mix(t.ax, Color32::BLACK, 0.12), mix(t.ax, Color32::WHITE, 0.6)) };
    [t.ax, hi, lo]
}

/// White whose alpha is the weight of the covers' radial light: centred on the bottom edge, gone 260/256 of the side away.
fn glow_image() -> ColorImage {
    const N: usize = 128;
    let pixels = (0..N * N)
        .map(|p| {
            let (x, y) = (((p % N) as f32 + 0.5) / N as f32 - 0.5, ((p / N) as f32 + 0.5) / N as f32 - 1.);
            Color32::from_white_alpha(((1. - x.hypot(y) * 256. / 260.).clamp(0., 1.) * 255.).round() as u8)
        })
        .collect();
    ColorImage::new([N, N], pixels)
}

/// Paints the Offline listening cover or the Liked songs one (just the light) in the accent and light or dark of a theme blend
/// `k` of the way from `from` to `to`. The textures carry no colour, so nothing is made again when the theme changes.
pub fn paint_list_cover(ui: &Ui, from: &Theme, to: &Theme, k: f32, cover: &str, rect: Rect, corners: CornerRadius) {
    let (ctx, p) = (ui.ctx(), ui.painter());
    let (a, b) = (list_colours(from), list_colours(to));
    let [ax, hi, lo] = std::array::from_fn(|i| mix(a[i], b[i], k));
    let id = egui::Id::NULL.with("list-glow");
    let glow = ctx.data(|d| d.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let glow = ctx.load_texture("list-glow", glow_image(), TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, glow.clone()));
        glow
    });
    let picture = |tex: TextureId, tint| p.add(egui::epaint::RectShape::filled(rect, corners, tint).with_texture(tex, Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.))));
    p.rect_filled(rect, corners, lo);
    picture(glow.id(), hi);
    if cover != OFFLINE_COVER {
        return;
    }
    // The train, behind and in front of its accent stripe. One size for every slot: `svg` draws a quick small one on the spot, so it
    // is there from the first frame, and this one is sharp by the time a small cover grows into its page.
    let side = egui::Vec2::splat(1024. / ctx.pixels_per_point());
    let train = |uri: &'static str| {
        if let Ok(TexturePoll::Ready { texture }) = Image::new(uri).load_for_size(ctx, side) {
            picture(texture.id, Color32::WHITE);
        }
    };
    train(icon!("offcover"));
    let at = |x: f32, y: f32| rect.min + rect.size() * egui::vec2(x, y) / 256.;
    p.rect_filled(Rect::from_min_max(at(30., 174.), at(256., 186.)), 0., ax);
    train(icon!("offcover-front"));
}

fn blur(src: &ColorImage, w: u32, h: u32, sigma: f32) -> ColorImage {
    let raw: Vec<u8> = src.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b(), 255]).collect();
    let img = image::RgbaImage::from_raw(src.width() as u32, src.height() as u32, raw).expect("size matches");
    let small = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    let out = image::imageops::blur(&small, sigma);
    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], out.as_raw())
}

#[cfg(test)]
mod tests {
    #[test]
    fn covers_lose_texture_then_file() {
        let mut m: super::Covers = (0..20).map(|i| (i.to_string(), (i, true))).collect();
        let (untexture, forget) = super::evict_covers(&mut m, 2, 100);
        assert_eq!(untexture.len(), 18);
        let expected_forget: Vec<String> = (0..(18 - 2 * super::BYTES_PER_TEXTURE)).map(|i| i.to_string()).collect();
        assert_eq!(forget, expected_forget);
        assert!(m["19"].1 && m["18"].1 && !m["17"].1);
        // Covers on screen are never evicted.
        let mut m: super::Covers = (0..20).map(|i| (i.to_string(), (100, true))).collect();
        assert!(super::evict_covers(&mut m, 2, 100).0.is_empty());
    }

    use super::*;

    #[test]
    fn only_a_picture_someone_waited_for_is_revealed() {
        let at_once = Arrival::Here(f64::NEG_INFINITY);
        // Already loaded, or there within the grace: no transition.
        assert!(arrive(None, true, 5., 1) == at_once);
        let asked = arrive(None, false, 5., 1);
        assert!(arrive(Some(asked), true, 5.1, 2) == at_once);
        // Really fetched: comes in from when it arrived, and stays in.
        let came = arrive(Some(arrive(Some(asked), false, 5.5, 2)), true, 6., 3);
        assert!(came == Arrival::Here(6.));
        assert!(arrive(Some(came), true, 9., 9) == came);
        // Loaded while it was off screen: nobody waited.
        assert!(arrive(Some(asked), true, 60., 500) == at_once);
    }

    #[test]
    fn a_crossfade_covers_exactly_its_mask() {
        let covers = |ks: [f32; 4], m: f32| super::stack(ks.map(|k| (egui::TextureId::default(), k))).iter().fold(0., |c, l| c + m * l.share(m) * (1. - c));
        for m in [0.1, 0.5, 0.9, 1.] {
            // Whatever is part way in, and as the layers below one are dropped when it finishes.
            for ks in [[1., 0., 0., 0.], [1., 0.4, 0., 0.], [1., 1., 0.3, 0.], [1., 1., 0.999, 0.], [1., 1., 1., 0.], [1., 1., 1., 1.]] {
                assert!((covers(ks, m) - m).abs() < 1e-4, "{ks:?} at {m}: {}", covers(ks, m));
            }
        }
    }

    #[test]
    fn a_page_cover_goes_on_from_the_card_it_was_opened_from() {
        let (card, page, size) = ("https://x.test/card", "https://x.test/page", egui::Vec2::splat(64.));
        let state = |ctx: &Context, url| ctx.data(|d| d.get_temp::<(Arrival, egui::Vec2)>(arrival_id(url))).map(|s| s.0);
        // The card's cover was up: it stays, until any copy of the page's own.
        let ctx = Context::default();
        ctx.data_mut(|d| {
            d.insert_temp(shown_id(card), (192u32, card.to_owned()));
            d.insert_temp(arrival_id(card), (Arrival::Here(f64::NEG_INFINITY), size));
        });
        continue_as(&ctx, Some(card), page);
        assert_eq!(ctx.data(|d| d.get_temp::<(u32, String)>(shown_id(page))), Some((1, card.to_owned())));
        assert!(state(&ctx, page) == Some(Arrival::Here(f64::NEG_INFINITY)));
        // It was still being waited for: the wait goes on, so the page's cover comes into focus however fast it loads.
        let ctx = Context::default();
        ctx.data_mut(|d| d.insert_temp(arrival_id(card), (Arrival::Missing(-1., 0), size)));
        continue_as(&ctx, Some(card), page);
        assert!(matches!(arrive(state(&ctx, page), true, 0.01, 1), Arrival::Here(at) if at == 0.01));
        assert_eq!(blob_variant(&ctx, Some(page)), blob_variant(&ctx, Some(card)));
        // The card had none to show.
        let ctx = Context::default();
        continue_as(&ctx, None, page);
        assert!(matches!(arrive(state(&ctx, page), true, 0.01, 1), Arrival::Here(at) if at == 0.01));
    }

    #[test]
    fn a_card_loads_the_copy_its_page_shows() {
        for ppp in [1., 1.25, 2.] {
            assert_eq!(super::copy_px(144., ppp), super::copy_px(super::PAGE_COVER, ppp));
        }
        assert_eq!(super::copy_px(42., 1.), 64);
    }

    #[test]
    fn a_fade_over_a_stack_leaves_no_more_than_it_says() {
        for ks in [[1., 0.4, 0., 0.], [1., 1., 0.3, 0.], [1., 1., 1., 0.6], [1., 1., 1., 0.999], [1., 1., 1., 1.]] {
            // One fade after another, as on a carousel at the foot of a page.
            for (first, second) in [(0.5, 1.), (0.2, 0.7), (0.9, 0.9)] {
                let left = super::stack(ks.map(|k| (egui::TextureId::default(), k))).iter().fold(0., |c, l| c + l.faded(l.faded(l.a, first), second) * (1. - c));
                assert!((left - first * second).abs() < 1e-3, "{ks:?} faded to {first} * {second}: {left}");
            }
        }
    }

    #[test]
    fn a_picture_is_the_same_in_every_size() {
        assert_eq!(picture("https://lh3.googleusercontent.com/abc=w60-h60-l90-rj"), picture("https://lh3.googleusercontent.com/abc=w544-h544-l90-rj"));
        assert_ne!(picture("https://lh3.googleusercontent.com/abc=w60-h60-l90-rj"), picture("https://lh3.googleusercontent.com/abc=w1440-h600-p-l90-rj"));
        assert_eq!(picture("https://yt3.googleusercontent.com/abc=s576"), picture("https://yt3.googleusercontent.com/abc=s1200"));
        assert_eq!(sized_url("https://yt3.ggpht.com/abc=s48-c-k", 128), "https://yt3.ggpht.com/abc=s128-c-k");
        assert_eq!(picture("https://i.scdn.co/image/abc"), "https://i.scdn.co/image/abc");
        let spotify = |id: &str| format!("https://i.scdn.co/image/ab67616d{id}f00d");
        assert_eq!([64, 128, 300, 320, 544].map(|px| sized_url(&spotify("0000b273"), px)), ["00004851", "00001e02", "00001e02", "0000b273", "0000b273"].map(spotify));
        assert_eq!(picture(&spotify("0000b273")), picture(&spotify("00001e02")));
    }

    #[test]
    fn list_covers_are_whole_on_the_first_frame() {
        let t = Theme::preset(1, true);
        for (cover, pictures) in [(LIKED_COVER, 1), (OFFLINE_COVER, 3)] {
            let ctx = Context::default();
            install(&ctx);
            let mut out = ctx.run_ui(Default::default(), |ui| paint_list_cover(ui, &t, &t, 1., cover, Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(300.)), rad(8.)));
            let drawn = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.brush.is_some())).count();
            out.textures_delta.clear();
            assert_eq!(drawn, pictures, "{cover}");
        }
    }

    #[test]
    fn split_puts_vertices_on_the_line() {
        let mut m = egui::Mesh::default();
        m.add_colored_rect(Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(10., 100.)), Color32::WHITE);
        let area = |m: &egui::Mesh| m.indices.chunks_exact(3).map(|t| {
            let [a, b, c] = [0, 1, 2].map(|k| m.vertices[t[k] as usize].pos);
            ((b - a).x * (c - a).y - (b - a).y * (c - a).x).abs() / 2.
        }).sum::<f32>();
        split_at(&mut m, &[(1, 25.)]);
        assert!((area(&m) - 1000.).abs() < 0.01);
        // No triangle straddles the line any more.
        assert!(m.indices.chunks_exact(3).all(|t| {
            let ys = [0, 1, 2].map(|k| m.vertices[t[k] as usize].pos.y);
            ys.iter().all(|y| *y <= 25.) || ys.iter().all(|y| *y >= 25.)
        }));
    }

    #[test]
    fn splitting_along_many_lines_at_once_gives_the_same_picture() {
        let mut m = pill_union_mesh(&[Rect::from_min_size(egui::pos2(3., 2.), egui::vec2(90., 40.))], Color32::from_rgb(200, 90, 30), 0.5);
        m.add_colored_rect(Rect::from_min_size(egui::pos2(0., 60.), egui::vec2(10., 9.)), Color32::WHITE);
        let lines = fade_lines(Rect::from_min_size(Pos2::ZERO, egui::vec2(100., 70.)), [44., 0., 48., 20.], [true, false, true, true]);
        let mut each = m.clone();
        lines.iter().for_each(|&l| split_at(&mut each, &[l]));
        split_at(&mut m, &lines);
        let drawn = |m: &egui::Mesh| m.indices.iter().map(|&i| m.vertices[i as usize]).collect::<Vec<_>>();
        assert!(drawn(&m).len() > 1000);
        // Neighbours share the vertex of a cut, so an edge may be cut from its other end: the same but for float rounding.
        assert_eq!(drawn(&m).len(), drawn(&each).len());
        for (a, b) in drawn(&m).iter().zip(drawn(&each)) {
            assert!(a.pos.distance(b.pos) < 1e-3 && a.uv.distance(b.uv) < 1e-5, "{a:?} {b:?}");
            assert!((0..4).all(|i| a.color[i].abs_diff(b.color[i]) <= 1), "{a:?} {b:?}");
        }
    }

    #[test]
    fn pills_merge_into_one_surface() {
        let a = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(100., 40.));
        let solid = |m: &egui::Mesh| m.vertices.iter().filter(|v| v.color == Color32::WHITE).map(|v| v.pos).collect::<Vec<_>>();
        // Overlapping: the outline runs flat across the seam, with no dip where the two caps meet.
        let m = pill_union_mesh(&[a, a.translate(egui::vec2(60., 0.))], Color32::WHITE, 0.5);
        let seam: Vec<_> = solid(&m).into_iter().filter(|p| (80. ..=100.).contains(&p.x) && p.y < 20.).collect();
        assert!(!seam.is_empty() && seam.iter().all(|p| p.y.abs() < 1e-3), "{seam:?}");
        // Apart: two outlines, nothing drawn in the gap, every vertex within the row.
        let m = pill_union_mesh(&[a, a.translate(egui::vec2(140., 0.))], Color32::WHITE, 0.5);
        assert!(solid(&m).iter().all(|p| !(100.5..139.5).contains(&p.x) && (0. ..=40.).contains(&p.y)));
        assert!(m.indices.iter().all(|i| (*i as usize) < m.vertices.len()));
    }

    #[test]
    fn ambient_light_spills_softly_past_the_media() {
        let (w, h) = (1920usize, 1080usize);
        let rgba: Vec<u8> = (0..w * h).flat_map(|_| [200, 40, 40, 255]).collect();
        let t = std::time::Instant::now();
        let img = ambient_image(w as u32, h as u32, &rgba).unwrap();
        assert!(t.elapsed().as_millis() < 50, "{:?}", t.elapsed());
        let [tw, th] = img.size;
        assert_eq!((tw, th), (GLOW_W + 2 * GLOW_PAD, 27 + 2 * GLOW_PAD));
        let a = |x: usize, y: usize| img.pixels[y * tw + x].a();
        // Opaque in the middle, transparent in the far corners, and falling off smoothly between.
        assert_eq!(a(tw / 2, th / 2), 255);
        assert!(a(0, 0) < 4);
        let row: Vec<u8> = (0..tw / 2).map(|x| a(x, th / 2)).collect();
        assert!(row.windows(2).all(|p| p[0] <= p[1]), "{row:?}");
    }

    /// WCAG contrast between two colours.
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
        let y = |p: [u8; 3]| 0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2]) + 0.05;
        (y(a) / y(b)).max(y(b) / y(a))
    }

    #[test]
    fn card_backdrop_contrasts_with_its_ink_for_any_pixel() {
        for hue in [0., 60., 120., 180., 240., 300.] {
            // Primary and muted inks on dark (see `card_ink`), and faintest ink on light.
            let (on_dark, on_light) = (crate::theme::oklch(0.82, 0.02, hue), crate::theme::oklch(0.32, 0.02, hue));
            for r in (0..=255).step_by(15) {
                for g in (0..=255).step_by(15) {
                    for b in (0..=255).step_by(15) {
                        let p = [r as u8, g as u8, b as u8];
                        let (d, l) = (card_pixel(p, false), card_pixel(p, true));
                        assert!(contrast(d, [on_dark.r(), on_dark.g(), on_dark.b()]) >= 4.5, "{p:?} -> {d:?}");
                        assert!(contrast(l, [on_light.r(), on_light.g(), on_light.b()]) >= 4.5, "{p:?} -> {l:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn tone_keeps_a_hue_when_opposite_hues_would_cancel() {
        let red = [220, 40, 40];
        let teal = [40, 200, 200];
        let (hue, c) = tone(std::iter::repeat(red).take(60).chain(std::iter::repeat(teal).take(40))).expect("two vivid hues still theme");
        assert!(c > 0.1 && !(60. ..300.).contains(&hue), "hue {hue} should be the red side, not the cancelled mean");
        assert!(tone(std::iter::repeat([120, 120, 120]).take(100)).is_none());
    }

    #[test]
    fn backdrop_uv_top_half_is_cover_bottom_half_reflection() {
        let anchor = Rect::from_min_size(egui::pos2(10., 20.), egui::vec2(100., 100.));
        let cover = backdrop_uv(anchor, anchor);
        assert!(cover.min.y.abs() < 1e-6 && (cover.max.y - 0.5).abs() < 1e-6);
        let below = backdrop_uv(anchor, anchor.translate(egui::vec2(0., 100.)));
        assert!((below.min.y - 0.5).abs() < 1e-6 && (below.max.y - 1.).abs() < 1e-6);
    }

    #[test]
    fn fill_anchor_makes_the_cover_crop_instead_of_stretching() {
        // A tall rect filled: the cover keeps its proportions, so u shrinks and the whole cover height shows.
        let r = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(50., 200.));
        let uv = backdrop_uv(fill_anchor(r), r);
        assert!((uv.height() - 0.5).abs() < 1e-6, "the cover's full height, no reflection");
        assert!((uv.width() - 0.25).abs() < 1e-6, "sides cropped: 50 of the 200 square");
        assert!((uv.center().y - 0.25).abs() < 1e-6);
        // Square: identical to anchoring on the rect itself.
        let sq = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(80., 80.));
        assert_eq!(backdrop_uv(fill_anchor(sq), sq), backdrop_uv(sq, sq));
    }
}

/// egui's `animate_*` with the duration forced to zero under "Reduce motion", so every transition snaps.
/// The eased one is a [`tween`]: `animate_bool_with_time_and_easing` jumps when an ease-out is reversed midway.
pub trait Calm {
    fn calm_bool(&self, id: egui::Id, on: bool, secs: f32) -> f32;
    fn calm_bool_ease(&self, id: egui::Id, on: bool, secs: f32, ease: fn(f32) -> f32) -> f32;
    fn calm_value(&self, id: egui::Id, to: f32, secs: f32) -> f32;
}

impl Calm for egui::Context {
    fn calm_bool(&self, id: egui::Id, on: bool, secs: f32) -> f32 {
        self.animate_bool_with_time(id, on, if reduced_motion() { 0. } else { secs })
    }
    fn calm_bool_ease(&self, id: egui::Id, on: bool, secs: f32, ease: fn(f32) -> f32) -> f32 {
        tween(self, id, on as u8 as f32, if reduced_motion() { 0. } else { secs }, ease)
    }
    fn calm_value(&self, id: egui::Id, to: f32, secs: f32) -> f32 {
        self.animate_value_with_time(id, to, if reduced_motion() { 0. } else { secs })
    }
}

#[cfg(test)]
mod blur_tests {
    use super::*;

    #[test]
    fn atlas_patches_land_where_egui_says() {
        let mut atlas = None;
        apply_delta(&mut atlas, None, [4, 3], vec![0; 12]);
        apply_delta(&mut atlas, Some([1, 1]), [2, 2], vec![255; 4]);
        let lit: Vec<usize> = (0..12).filter(|&i| atlas.as_ref().unwrap().alpha[i] == 255).collect();
        assert_eq!(lit, [5, 6, 9, 10]);
    }

    #[test]
    fn blurred_text_keeps_its_ink_and_place() {
        let ctx = Context::default();
        let mut out = None;
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            let g = ui.painter().layout_no_wrap("Blurred lyrics".into(), FontId::proportional(30.), Color32::WHITE);
            let atlas = AlphaAtlas::from_color(&ui.ctx().fonts(|f| f.image()));
            // Barely any blur against a strong, half-size one.
            out = Some([0.2, 4.8].map(|s| blur_image(&g, &atlas, 1., s).unwrap()));
        });
        frame.textures_delta.clear();
        // Total coverage, and its centre of mass relative to the text position.
        let [a, b] = out.unwrap().map(|(img, at, size)| {
            let [w, h] = img.size;
            let cell = egui::vec2(size.x / w as f32, size.y / h as f32);
            let (mut ink, mut mid) = (0., egui::Vec2::ZERO);
            for (i, c) in img.pixels.iter().enumerate() {
                let v = c.a() as f32 / 255. * cell.x * cell.y;
                ink += v;
                mid += (at + egui::vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) * cell) * v;
            }
            (ink, mid / ink)
        });
        assert!(a.0 > 100., "no glyphs drawn: {a:?}");
        // 8-bit rounding eats a little of the faint tails.
        assert!((b.0 / a.0 - 1.).abs() < 0.1, "{a:?} {b:?}");
        assert!((a.1 - b.1).length() < 1., "{a:?} {b:?}");
    }

    #[test]
    fn words_light_and_rise_smoothly_from_left_to_right() {
        // A quick syllable, an ordinary word and a held one.
        for (dur, width) in [(0.05, 20.), (0.4, 80.), (4., 120.)] {
            let w = crate::backend::Word { s: 1., e: 1. + dur, from: 0, to: 1 };
            let at = |frac: f32, frame: i32| sweep(&w, frac, width, frame as f32 / 60.);
            let last = ((w.e + WORD_TAIL) * 60.).ceil() as i32;
            for frac in [0., 0.5, 1.] {
                assert_eq!(at(frac, 0), (0., 0., 0.));
                assert_eq!(at(frac, last).0, 1.);
                assert!(at(frac, last).2 < 0.01);
                for f in 0..last {
                    let (a, b) = (at(frac, f), at(frac, f + 1));
                    assert!(b.0 >= a.0 && b.0 - a.0 < 0.08, "light jumps from {} to {}", a.0, b.0);
                    assert!(b.1 >= a.1 && b.1 - a.1 < 0.065, "rise jumps from {} to {}", a.1, b.1);
                    assert!((b.2 - a.2).abs() < 0.08, "glow jumps from {} to {}", a.2, b.2);
                }
            }
            for f in 0..last {
                assert!(at(0., f).0 >= at(1., f).0 && at(0., f).1 >= at(1., f).1);
            }
        }
    }

    #[test]
    fn syllable_splits_never_form_ligatures_or_overlap() {
        let ctx = Context::default();
        set_fonts(&ctx, "");
        let text = "Standing in the rain, my little girl";
        let words = [
            crate::backend::Word { s: 0., e: 1., from: 0, to: 8 },
            crate::backend::Word { s: 1., e: 1.5, from: 9, to: 11 },
            crate::backend::Word { s: 1.5, e: 2., from: 12, to: 15 },
            crate::backend::Word { s: 2., e: 2.5, from: 16, to: 21 },
            crate::backend::Word { s: 2.5, e: 3., from: 22, to: 24 },
            crate::backend::Word { s: 3., e: 3.3, from: 25, to: 28 }, // "lit"
            crate::backend::Word { s: 3.3, e: 3.7, from: 28, to: 31 }, // "tle"
            crate::backend::Word { s: 3.7, e: 4.5, from: 32, to: 36 }, // "girl"
        ];
        let chars: Vec<char> = text.chars().collect();
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            let fmt = egui::TextFormat::simple(font_w(30., Weight::Extra), Color32::WHITE);
            for wrap in [f32::INFINITY, 260.] {
                let g = ui.painter().layout_job(lyrics_layout_job(text, &words, fmt.clone(), wrap, egui::Align::Min));
                let (chunks, _) = word_chunks(&g, &chars, &words);
                let lit = chunks.iter().find(|c| c.word == 5).expect("lit");
                let tle = chunks.iter().find(|c| c.word == 6).expect("tle");
                let girl = chunks.iter().find(|c| c.word == 7).expect("girl");
                assert!(!tle.continuation, "tt ligature should not form across lit|tle");
                assert!((lit.at.y - tle.at.y).abs() < 0.5, "lit and tle wrapped apart");
                let lit_end = lit.at.x + lit.width;
                let tle_end = tle.at.x + tle.width;
                assert!((tle.at.x - lit_end).abs() < 1.5, "tle detached from lit: lit_end={lit_end} tle_x={}", tle.at.x);
                if (tle.at.y - girl.at.y).abs() < 0.5 {
                    assert!(tle_end < girl.at.x, "tle overlaps girl: tle_end={tle_end} girl_x={}", girl.at.x);
                }
            }
        });
        frame.textures_delta.clear();
    }
}

#[cfg(test)]
mod motion_tests {
    #[test]
    fn a_blur_under_a_finished_layer_is_clear_not_nan() {
        let ctx = eframe::egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let r = eframe::egui::Rect::from_min_size(Default::default(), eframe::egui::vec2(10., 10.));
            super::fade_blur_under(ui.painter(), Default::default(), r, r, 0., 5., 10., 1., 1.);
        })
        .textures_delta
        .clear();
    }

    use super::*;

    fn at(ctx: &Context, time: f64, mut f: impl FnMut(&Context) -> f32) -> f32 {
        let mut v = 0.;
        ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| v = f(ui.ctx())).textures_delta.clear();
        v
    }

    #[test]
    fn a_reversed_ease_out_carries_on_from_what_is_on_screen() {
        let (ctx, id) = (Context::default(), egui::Id::unique("reverse"));
        let quart: fn(f32) -> f32 = |t| 1. - (1. - t).powi(4);
        at(&ctx, 0., |c| c.calm_bool_ease(id, false, 1., quart));
        at(&ctx, 1., |c| c.calm_bool_ease(id, true, 1., quart));
        let shown = at(&ctx, 1.3, |c| c.calm_bool_ease(id, true, 1., quart));
        // Turned round, with a duration of its own: the same value on the frame it turns.
        let turned = at(&ctx, 1.3, |c| c.calm_bool_ease(id, false, 0.2, quart));
        assert!((shown - turned).abs() < 1e-5, "{shown} -> {turned}");
        assert_eq!(at(&ctx, 1.6, |c| c.calm_bool_ease(id, false, 0.2, quart)), 0.);
    }

    #[test]
    fn a_third_picture_mid_fade_leaves_the_first_two_as_they_were() {
        let ctx = Context::default();
        let mut d = Dissolve::default();
        let layers = |d: &mut Dissolve, time| {
            let mut out = vec![];
            at(&ctx, time, |c| {
                out = d.layers(c, 1.);
                0.
            });
            out.into_iter().map(|(u, k)| (u.unwrap(), k)).collect::<Vec<_>>()
        };
        d.snap(Some("a".into()));
        d.show(Some("b".into()), 10.);
        assert_eq!(layers(&mut d, 10.5), [("a".into(), 1.), ("b".into(), 0.5)]);
        d.show(Some("c".into()), 10.5);
        assert_eq!(layers(&mut d, 10.5), [("a".into(), 1.), ("b".into(), 0.5), ("c".into(), 0.)]);
        assert_eq!(layers(&mut d, 11.5), [("c".into(), 1.)]);
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    #[test]
    fn a_long_press_is_only_a_hold_where_something_listens() {
        let rect = Rect::from_min_size(pos2(0., 0.), vec2(100., 100.));
        for listens in [false, true] {
            let ctx = egui::Context::default();
            let mut clicked = false;
            let at = pos2(50., 50.);
            let button = |down| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() };
            let frames = [(0.0, vec![egui::Event::PointerMoved(at)]), (0.1, vec![button(true)]), (0.2, vec![]), (2.0, vec![]), (2.1, vec![button(false)])];
            for (time, events) in frames {
                let input = egui::RawInput { time: Some(time), events, screen_rect: Some(rect), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let r = press(ui, "b", rect);
                    if listens {
                        r.menu_hold();
                    }
                    clicked |= r.clicked();
                    arm_holds(ui.ctx(), 0.5);
                });
                out.textures_delta.clear();
            }
            assert_eq!(clicked, !listens);
        }
    }
}
