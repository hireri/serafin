//! The covers of Wrapped's playlists (`serafin_engine::wrapped`): the covers of their own songs in flat
//! shapes, a different picture for each. Drawn once and kept as a JPEG in the cache.

use resvg::{tiny_skia, usvg};
use skrifa::{instance::Size, outline::DrawSettings, outline::OutlinePen, FontRef, MetadataProvider};
use std::fmt::Write;
use std::sync::Arc;

/// The balloon logo as the banner has it.
const SILVER: &[u8] = include_bytes!("../assets/wrapped/logo-silver.png");
/// Goes into the file name: bump it when the drawing changes.
const LOOK: u32 = 3;
const SIDE: u32 = 640;
const INK: &str = "#160427";

const PURPLE: &str = "#A24BFF";
const ORANGE: &str = "#FF5B2E";
const PINK: &str = "#FFC4EC";
const LIME: &str = "#B6F23C";
const BLUE: &str = "#5A72FF";

/// Everything below is in hundredths of the side.
type At = (f32, f32);

fn dot(svg: &mut String, colour: &str, c: At, r: f32) {
    let _ = write!(svg, r#"<circle cx="{}" cy="{}" r="{r}" fill="{colour}"/>"#, c.0, c.1);
}

/// A round-ended bar from `a` to `b`, `w` wide.
fn bar(svg: &mut String, colour: &str, a: At, b: At, w: f32) {
    let _ = write!(svg, r#"<path d="M{} {} L{} {}" stroke="{colour}" stroke-width="{w}" stroke-linecap="round"/>"#, a.0, a.1, b.0, b.1);
}

/// A sun around `c`: `n` spokes turned by `turn` degrees, reaching `tip`, `w` half wide.
fn sun(svg: &mut String, colour: &str, c: At, n: usize, turn: f32, tip: f32, w: f32) {
    let step = std::f32::consts::TAU / n as f32;
    // The point `along` a ray at angle `a` and `off` it.
    let at = |a: f32, along: f32, off: f32| format!("{:.2} {:.2}", c.0 + along * a.cos() - off * a.sin(), c.1 + along * a.sin() + off * a.cos());
    // Where the edges of two neighbours cross, and how far out of it the curve between them starts.
    let (meet, bend) = (w / (step / 2.).tan(), w * 1.3);
    for i in 0..n {
        let a = turn.to_radians() + i as f32 * step;
        let b = a + step;
        let _ = write!(svg, r#"<path d="M{} L{}" stroke="{colour}" stroke-width="{}" stroke-linecap="round" fill="none"/>"#, at(a, 0., 0.), at(a, tip - w, 0.), 2. * w);
        let _ = write!(svg, r#"<path d="M{} L{} Q{} {} Z" fill="{colour}"/>"#, at(a, 0., 0.), at(a, meet + bend, w), at(a, meet, w), at(b, meet + bend, -w));
    }
}

/// The logo balloon around `c`, turned by `turn` degrees.
fn logo(svg: &mut String, c: At, side: f32, turn: f32) {
    let _ = write!(svg, r#"<image href="silver" x="{}" y="{}" width="{side}" height="{side}" transform="rotate({turn} {} {})"/>"#, c.0 - side / 2., c.1 - side / 2., c.0, c.1);
}

/// Cover `i` (a plain colour while it is missing) in the square of `side` around `c`, showing where `shape` is.
fn art(svg: &mut String, i: usize, have: usize, c: At, side: f32, shape: impl Fn(&mut String, &str)) {
    let _ = write!(svg, r#"<mask id="m{i}" maskUnits="userSpaceOnUse" x="-20" y="-20" width="140" height="140">"#);
    shape(svg, "#fff");
    *svg += "</mask>";
    let at = format!(r#"x="{}" y="{}" width="{side}" height="{side}" mask="url(#m{i})""#, c.0 - side / 2., c.1 - side / 2.);
    let _ = if i < have { write!(svg, r#"<image href="{i}" {at}/>"#) } else { write!(svg, r#"<rect {at} fill="{BLUE}"/>"#) };
}

/// A square around `c` with round corners.
fn tile(svg: &mut String, colour: &str, c: At, side: f32, round: f32) {
    let _ = write!(svg, r#"<rect x="{}" y="{}" width="{side}" height="{side}" rx="{round}" fill="{colour}"/>"#, c.0 - side / 2., c.1 - side / 2.);
}

/// `text` with its middle at `x`, standing on `y`.
fn say(svg: &mut String, text: &str, colour: &str, size: f32, x: f32, y: f32) -> Option<()> {
    let (_, w) = lettering(text, size, 0., 0.)?;
    let _ = write!(svg, r#"<path d="{}" fill="{colour}"/>"#, lettering(text, size, x - w / 2., y)?.0);
    Some(())
}

/// `text` as path data in the app's font at its heaviest, `size` tall in em, starting at `x` on the baseline `y`, and its width.
fn lettering(text: &str, size: f32, x: f32, y: f32) -> Option<(String, f32)> {
    struct Pen(String, f32, f32);
    impl Pen {
        fn to(&mut self, c: char, at: &[f32]) {
            self.0.push(c);
            for p in at.chunks(2) {
                let _ = write!(self.0, "{:.2} {:.2} ", self.1 + p[0], self.2 - p[1]);
            }
        }
    }
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) { self.to('M', &[x, y]) }
        fn line_to(&mut self, x: f32, y: f32) { self.to('L', &[x, y]) }
        fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.to('Q', &[a, b, x, y]) }
        fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.to('C', &[a, b, c, d, x, y]) }
        fn close(&mut self) { self.0.push('Z') }
    }
    let font = FontRef::new(include_bytes!("../assets/fonts/AlloVariable-Round60.ttf")).ok()?;
    let place = font.axes().location([("wght", 900.)]);
    let metrics = font.glyph_metrics(Size::new(size), &place);
    let mut pen = Pen(String::new(), x, y);
    for c in text.chars() {
        let glyph = font.charmap().map(c)?;
        font.outline_glyphs().get(glyph)?.draw(DrawSettings::unhinted(Size::new(size), &place), &mut pen).ok()?;
        pen.1 += metrics.advance_width(glyph)? - 0.045 * size;
    }
    Some((pen.0, pen.1 + 0.045 * size - x))
}

type Draw = fn(&mut String, &str, usize) -> Option<()>;

/// The kinds as their playlists' ids have them, how many covers each shows, and what draws it.
const KINDS: [(&str, usize, Draw); 5] = [("top", 3, top), ("party", 3, party), ("night", 1, night), ("once", 12, once), ("artist", 1, artist)];

/// The first three on a podium.
fn top(svg: &mut String, year: &str, have: usize) -> Option<()> {
    dot(svg, PURPLE, (50., 50.), 80.);
    for (i, (colour, x, y)) in [(ORANGE, 50., 21.), (PINK, 18.5, 36.), (LIME, 81.5, 47.)].into_iter().enumerate() {
        let _ = write!(svg, r#"<rect x="{}" y="{}" width="28.5" height="100" rx="5" fill="{colour}"/>"#, x - 14.25, y - 14.25);
        art(svg, i, have, (x, y), 28.5, |s, w| tile(s, w, (x, y), 28.5, 5.));
    }
    say(svg, year, INK, 36., 50., 94.)
}

/// Balloons, the logo among them.
fn party(svg: &mut String, year: &str, have: usize) -> Option<()> {
    dot(svg, PINK, (50., 50.), 80.);
    for (i, (colour, x, y, r)) in [(ORANGE, 30., 30., 25.), (PURPLE, 76., 24., 18.), (LIME, 73., 58., 16.)].into_iter().enumerate() {
        let _ = write!(svg, r#"<path d="M{x} {} q-7 14 2 26 t-2 40" stroke="{INK}" stroke-width="1" fill="none"/>"#, y + r);
        let _ = write!(svg, r#"<path d="M{x} {} l-4 7 h8 Z" fill="{colour}" stroke="{colour}" stroke-width="1.5" stroke-linejoin="round"/>"#, y + r * 1.04);
        let oval = move |s: &mut String, c: &str, k: f32| { let _ = write!(s, r#"<ellipse cx="{x}" cy="{y}" rx="{}" ry="{}" fill="{c}"/>"#, r * k, r * 1.1 * k); };
        oval(svg, colour, 1.);
        art(svg, i, have, (x, y), r * 2.2, |s, w| oval(s, w, 0.93));
        let _ = write!(svg, r##"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="#fff" opacity=".55" transform="rotate(35 {0} {1})"/>"##, x - r * 0.5, y - r * 0.6, r * 0.1, r * 0.24);
    }
    logo(svg, (25., 72.), 36., -8.);
    say(svg, year, INK, 20., 72., 96.)
}

/// The song of the night as its moon.
fn night(svg: &mut String, year: &str, have: usize) -> Option<()> {
    dot(svg, INK, (50., 50.), 80.);
    for (r, a) in [(54., 0.25), (45., 0.5)] {
        let _ = write!(svg, r#"<circle cx="58" cy="42" r="{r}" fill="{BLUE}" opacity="{a}"/>"#);
    }
    art(svg, 0, have, (58., 42.), 72., |s, w| dot(s, w, (58., 42.), 36.));
    for (colour, c, r) in [(LIME, (12., 15.), 8.), (ORANGE, (90., 88.), 7.), (PINK, (9., 52.), 4.5)] {
        sun(svg, colour, c, 8, 11., r, r * 0.16);
    }
    say(svg, year, PINK, 24., 33., 94.)
}

/// A dozen of them, each in a shape of its own.
fn once(svg: &mut String, year: &str, have: usize) -> Option<()> {
    dot(svg, LIME, (50., 50.), 80.);
    for i in 0..12 {
        let c = (14. + 24. * (i % 4) as f32, 14. + 24. * (i / 4) as f32);
        art(svg, i, have, c, 23., |s, w| match i {
            0 | 7 | 9 => dot(s, w, c, 11.),
            1 => sun(s, w, c, 8, 22.5, 11.5, 2.9),
            2 | 11 => tile(s, w, c, 21., 5.),
            3 => sun(s, w, c, 4, 45., 12.5, 3.7),
            4 | 10 => bar(s, w, (c.0 - 4., c.1 + 4.), (c.0 + 4., c.1 - 4.), 14.),
            5 => tile(s, w, c, 21., 1.5),
            6 => sun(s, w, c, 5, -90., 12., 3.2),
            _ => sun(s, w, c, 12, 0., 11.5, 2.1),
        });
    }
    for (i, c) in year.chars().enumerate() {
        say(svg, &c.to_string(), INK, 26., 14. + 24. * i as f32, 95.)?;
    }
    Some(())
}

/// Their cover as the star, everything else its rays.
fn artist(svg: &mut String, year: &str, have: usize) -> Option<()> {
    dot(svg, ORANGE, (50., 50.), 80.);
    sun(svg, PINK, (50., 44.), 14, 0., 95., 5.);
    sun(svg, INK, (50., 44.), 14, 0., 43., 6.3);
    art(svg, 0, have, (50., 44.), 80., |s, w| sun(s, w, (50., 44.), 14, 0., 40., 5.8));
    bar(svg, INK, (33., 88.), (67., 88.), 19.);
    say(svg, year, PINK, 19., 50., 94.6)
}

fn paint(kind: usize, year: i32, covers: &[Option<Vec<u8>>]) -> Option<tiny_skia::Pixmap> {
    // Shrunk to about their size in the picture first, or they alias.
    let side = if KINDS[kind].1 > 4 { 160 } else { 480 };
    let jpeg = |b: &Vec<u8>| {
        let img = crate::radio_cover::square(&crate::radio_cover::unbarred(image::load_from_memory(b).ok()?.into_rgb8()), side);
        let mut out = vec![];
        img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)).ok()?;
        Some(Arc::new(out))
    };
    let covers: Vec<_> = covers.iter().flatten().filter_map(jpeg).collect();
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SIDE}" height="{SIDE}" viewBox="0 0 100 100">"#);
    KINDS[kind].2(&mut svg, &year.to_string(), covers.len())?;
    svg += "</svg>";
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(move |href, _| match href {
        "silver" => Some(usvg::ImageKind::PNG(Arc::new(SILVER.to_vec()))),
        i => covers.get(i.parse::<usize>().ok()?).cloned().map(usvg::ImageKind::JPEG),
    });
    let tree = usvg::Tree::from_str(&svg, &options).ok()?;
    let mut pix = tiny_skia::Pixmap::new(SIDE, SIDE)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pix.as_mut());
    Some(pix)
}

/// The picture without its alpha: the ground fills it.
fn rgb(pix: &tiny_skia::Pixmap) -> Option<image::RgbImage> {
    image::RgbImage::from_raw(pix.width(), pix.height(), pix.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect())
}

/// Its place in [`KINDS`], and its year.
fn parse(id: &str) -> Option<(usize, i32)> {
    let (kind, year) = id.strip_prefix("wrapped:")?.split_once(':')?;
    Some((KINDS.iter().position(|k| k.0 == kind)?, year.parse().ok()?))
}

/// How many different covers playlist `id` takes for its own; `None` for any playlist that is not Wrapped's.
pub fn needs(id: &str) -> Option<usize> {
    Some(KINDS[parse(id)?.0].1)
}

/// The `file://` address of playlist `id`'s cover, made of the pictures at `urls` the first time.
pub fn url(id: &str, urls: &[String], fetch: impl Fn(&[String]) -> Vec<Option<Vec<u8>>>) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let (kind, year) = parse(id)?;
    let dir = crate::backend::data_dir().join("cache").join("wrapped");
    let mut of = std::hash::DefaultHasher::new();
    (urls, SILVER.len()).hash(&mut of);
    let file = |tail: &str| dir.join(format!("{}-{year}-{LOOK}-{:x}{tail}.jpg", KINDS[kind].0, of.finish()));
    let mut path = file("");
    if !path.is_file() {
        let covers = fetch(urls);
        if covers.iter().any(Option::is_none) {
            // Offline: good enough for now, and drawn again the next time. A new name, as textures go by it.
            path = file(&format!("-{}", chrono::Utc::now().timestamp_millis()));
        }
        std::fs::create_dir_all(&dir).ok()?;
        rgb(&paint(kind, year, &covers)?)?.save_with_format(&path, image::ImageFormat::Jpeg).ok()?;
    }
    Some(format!("file://{}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With every picture, with none, and with one that is no picture.
    #[test]
    fn every_kind_can_be_drawn() {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(8, 8, image::Rgb([0, 200, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        for (kind, (name, n, _)) in KINDS.iter().enumerate() {
            assert_eq!(needs(&format!("wrapped:{name}:2026")), Some(*n));
            let green = |covers: &[Option<Vec<u8>>]| rgb(&paint(kind, 2026, covers).unwrap()).unwrap().pixels().filter(|p| p[0] < 20 && p[1] > 180 && p[2] < 20).count();
            assert!(green(&vec![Some(png.get_ref().clone()); *n]) > 40_000, "{name}");
            assert_eq!(green(&[None, Some(vec![1, 2, 3])]), 0, "{name}");
        }
    }
}
