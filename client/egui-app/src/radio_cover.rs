//! The cover drawn for a radio: a leaning pile of its first covers on a speaker grille.

use crate::theme::{mix, oklab, oklch};
use eframe::egui::Color32;
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, RgbImage};
use resvg::{tiny_skia, usvg};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicU64, Ordering}, Arc, Once, OnceLock};

/// A drawn cover, both as JPEG. `small` has fewer holes and covers, for list-sized slots.
pub struct Art {
    pub large: Vec<u8>,
    pub small: Vec<u8>,
}

const LARGE: &str = include_str!("../assets/icons/radiocover.svg");
const SMALL: &str = include_str!("../assets/icons/radiocover-small.svg");

/// `covers` are image files, the starting song's first; missing ones leave plain sleeves, or ones that look loading when the rest are
/// still `coming`. `key` decides which way the pile leans.
pub fn draw(covers: &[Vec<u8>], key: &str, coming: bool) -> Result<Art, String> {
    let mut images: Vec<Option<RgbImage>> = covers.iter().map(|b| image::load_from_memory(b).ok().map(|img| unbarred(img.into_rgb8()))).collect();
    let (bg, dot) = colours(&images);
    // Only after the colours: those are the real covers' alone.
    if coming {
        images.resize(3, None);
        for (turns, slot) in images.iter_mut().skip(1).enumerate() {
            slot.get_or_insert_with(|| blobs(turns == 1));
        }
    }
    // FNV-1a: the lean has to be the same in every run.
    let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let lean = if hash >> 32 & 1 == 0 { "1" } else { "-1" };
    let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let fill = |template: &str| {
        // The covers go by name, not as data URIs: the resolver in `render` hands their bytes to resvg.
        [("{bg}", hex(bg).as_str()), ("{dot}", &hex(dot)), ("{m}", lean), ("{c0}", "c0"), ("{c1}", "c1"), ("{c2}", "c2")]
            .iter()
            .fold(template.to_owned(), |s, (token, value)| s.replace(token, value))
    };
    // The second number is the side the covers are shrunk to first, near their size in the picture, or they alias.
    Ok(Art { large: render(&fill(LARGE), 640, &images, 340)?, small: render(&fill(SMALL), 160, &images, 96)? })
}

/// A sleeve still waiting for its cover: soft light and dark spots on grey, after [`crate::gfx::blobs`].
fn blobs(turned: bool) -> RgbImage {
    const N: u32 = 24;
    const SPOTS: [[f32; 4]; 5] = [[0.2, 0.25, 0.3, 0.5], [0.75, 0.15, 0.25, -0.6], [0.65, 0.6, 0.35, 0.5], [0.15, 0.8, 0.3, -0.6], [0.95, 0.9, 0.25, 0.5]];
    let small = RgbImage::from_fn(N, N, |x, y| {
        let (x, y) = (x as f32 / (N - 1) as f32, y as f32 / (N - 1) as f32);
        let v: f32 = SPOTS.iter().map(|&[sx, sy, r, w]| w * (-((x - sx).powi(2) + (y - sy).powi(2)) / (r * r)).exp()).sum();
        image::Rgb([(84. + v.clamp(-0.6, 0.6) * 70.) as u8; 3])
    });
    let small = if turned { image::imageops::rotate90(&small) } else { small };
    image::imageops::resize(&small, 340, 340, FilterType::CatmullRom)
}

/// YouTube's 4:3 video stills are 16:9 pictures with black bars above and below.
pub(crate) fn unbarred(img: RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let inner = w * 9 / 16;
    // Two rows more off each side: compression smears the bar's edge.
    let bar = (h.saturating_sub(inner)) / 2 + 2;
    let black = |y: u32| (0..w).all(|x| img.get_pixel(x, y).0.iter().all(|&c| c < 24));
    if w * 3 != h * 4 || bar * 2 >= h || ![0, bar / 2, h - 1 - bar / 2, h - 1].into_iter().all(black) {
        return img;
    }
    image::imageops::crop_imm(&img, 0, bar, w, h - 2 * bar).to_image()
}

/// A picture picked for a playlist as a small JPEG: it is sent to every linked device.
pub fn shrunk(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("couldn't read the image: {e}"))?.into_rgb8();
    let side = img.width().min(img.height()).min(640);
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&square(&img, side)).map_err(|e| e.to_string())?;
    Ok(out)
}

pub(crate) fn square(img: &RgbImage, side: u32) -> RgbImage {
    let edge = img.width().min(img.height());
    let crop = image::imageops::crop_imm(img, (img.width() - edge) / 2, (img.height() - edge) / 2, edge, edge);
    image::imageops::resize(&*crop, side, side, FilterType::Lanczos3)
}

/// The ground and the holes. The colours come from the whole picture, as in the design script, not just the square shown.
fn colours(images: &[Option<RgbImage>]) -> (Color32, Color32) {
    let shrunk = |img: &RgbImage, side| image::imageops::resize(img, side, side, FilterType::Triangle);
    let tone = images.iter().flatten().find_map(|img| crate::gfx::tone(shrunk(img, 48).pixels().map(|p| p.0)));
    let light = images.iter().flatten().next().map_or(0.5, |img| shrunk(img, 32).pixels().map(|p| oklab(p.0).0).sum::<f32>() / 1024.);
    // With no hue anywhere every chroma is capped low, for a quiet slate.
    let (h, c, cap) = tone.map_or((265., 0.03, 0.03), |(h, c)| (h, (c * 1.15).clamp(0.11, 0.19), 1f32));
    let ink = |l: f32, c: f32, h: f32| fitted(l, c.min(cap), h);
    let (bg, hi) = if light > 0.72 {
        (ink(0.91, 0.05, h), ink(0.27, 0.07, h))
    } else if light < 0.42 {
        (ink(0.26, 0.09, h), ink(0.90, 0.06, h))
    } else {
        (ink(0.70, c, amber(0.70, h)), ink(0.27, 0.08, amber(0.27, h)))
    };
    (bg, mix(bg, hi, 0.3))
}

/// A darkened yellow is olive, so it leans to amber the darker it gets.
fn amber(l: f32, h: f32) -> f32 {
    if h > 58. && h < 125. && l < 0.8 { 58. + (h - 58.) * ((l - 0.6) / 0.2).max(0.) * 0.6 } else { h }
}

/// [`oklch`], but a colour outside sRGB gives up chroma instead of being clipped channel by channel.
fn fitted(l: f32, mut c: f32, h: f32) -> Color32 {
    loop {
        let col = oklch(l, c, h);
        let (got_l, a, b) = oklab([col.r(), col.g(), col.b()]);
        let (want_a, want_b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
        // The slack covers rounding to 8 bits; a clipped colour lands further off.
        if c < 0.005 || (got_l - l).abs().max((a - want_a).abs()).max((b - want_b).abs()) < 0.006 {
            return col;
        }
        c *= 0.96;
    }
}

fn render(svg: &str, side: u32, images: &[Option<RgbImage>], cover_side: u32) -> Result<Vec<u8>, String> {
    let jpeg = |img: &RgbImage| {
        let mut out = Vec::new();
        img.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 88)).map_err(|e| e.to_string())?;
        Ok::<_, String>(out)
    };
    let covers = images.iter().take(3).map(|i| i.as_ref().map(|img| jpeg(&square(img, cover_side))).transpose().map(|j| j.map(Arc::new))).collect::<Result<Vec<_>, _>>()?;
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(move |href, _| {
        let i: usize = href.strip_prefix('c')?.parse().ok()?;
        covers.get(i)?.clone().map(usvg::ImageKind::JPEG)
    });
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new(side, side).ok_or("no room for the cover")?;
    let scale = side as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    // The ground fills the picture, so premultiplied and straight colour are the same.
    let rgb = pixmap.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    jpeg(&RgbImage::from_raw(side, side, rgb).ok_or("short pixmap")?)
}

/// Where unsaved and saved radios' covers live. Looked up once: [`small_of`] runs every frame and `data_dir` touches the disk.
fn dirs() -> &'static [PathBuf; 2] {
    static DIRS: OnceLock<[PathBuf; 2]> = OnceLock::new();
    DIRS.get_or_init(|| {
        let data = crate::backend::data_dir();
        [data.join("cache").join("radio"), data.join("radio-covers")]
    })
}

/// Writes an unsaved radio's cover to a new file and returns its `file://` address. These don't outlive the run.
pub fn store(art: &Art) -> Result<String, String> {
    static CLEARED: Once = Once::new();
    let dir = &dirs()[0];
    CLEARED.call_once(|| drop(std::fs::remove_dir_all(dir)));
    write(dir, "", art)
}

/// The list-sized version of a cover written by [`store`] or [`keep`]; `None` for any other address.
pub fn small_of(url: &str) -> Option<String> {
    small_in(dirs(), url)
}

/// Keeps the cover at `url` (from [`store`]) for a saved playlist whose service would not take it. Returns its new address.
pub fn keep(url: &str, playlist: &str) -> Result<String, String> {
    keep_in(&dirs()[1], url, playlist)
}

/// The cover kept for a playlist, if any.
pub fn kept(playlist: &str) -> Option<String> {
    kept_in(&dirs()[1], playlist)
}

/// Drops the cover kept for a playlist that got another one or was deleted.
pub fn forget(playlist: &str) {
    forget_in(&dirs()[1], playlist)
}

fn address(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn sibling(large: &Path) -> Option<PathBuf> {
    let stem = large.file_name()?.to_str()?.strip_suffix(".jpg")?;
    (!stem.ends_with("-small")).then(|| large.with_file_name(format!("{stem}-small.jpg")))
}

/// Writes both sizes as `<prefix><stamp>.jpg` and `…-small.jpg`: textures are cached by address, so every name is new.
fn write(dir: &Path, prefix: &str, art: &Art) -> Result<String, String> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let large = dir.join(format!("{prefix}{nanos}{}.jpg", COUNT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(&large, &art.large).map_err(|e| e.to_string())?;
    std::fs::write(sibling(&large).ok_or("bad cover name")?, &art.small).map_err(|e| e.to_string())?;
    Ok(address(&large))
}

fn small_in(dirs: &[PathBuf], url: &str) -> Option<String> {
    let path = Path::new(url.strip_prefix("file://")?);
    dirs.iter().any(|d| path.parent() == Some(d)).then(|| sibling(path))?.map(|p| address(&p))
}

/// `@` never comes out of `enc`, so one playlist's prefix cannot match another's files.
fn prefix(playlist: &str) -> String {
    format!("{}@", crate::backend::enc(playlist))
}

fn files_of(dir: &Path, playlist: &str) -> impl Iterator<Item = PathBuf> {
    let prefix = prefix(playlist);
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(move |e| e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix))).map(|e| e.path())
}

fn keep_in(dir: &Path, url: &str, playlist: &str) -> Result<String, String> {
    let large = Path::new(url.strip_prefix("file://").ok_or("not a cover file")?);
    // Read before forgetting: `url` may be the cover this playlist already has.
    let read = |p: &Path| std::fs::read(p).map_err(|e| e.to_string());
    let art = Art { large: read(large)?, small: read(&sibling(large).ok_or("not a cover file")?)? };
    forget_in(dir, playlist);
    write(dir, &prefix(playlist), &art)
}

fn kept_in(dir: &Path, playlist: &str) -> Option<String> {
    files_of(dir, playlist).find(|p| sibling(p).is_some()).map(|p| address(&p))
}

fn forget_in(dir: &Path, playlist: &str) {
    for path in files_of(dir, playlist) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        RgbImage::from_pixel(64, 64, image::Rgb(rgb)).write_with_encoder(JpegEncoder::new(&mut out)).unwrap();
        out
    }

    #[test]
    fn draws_the_first_cover_in_front() {
        let red = [200, 30, 40];
        let art = draw(&[solid(red), solid([30, 180, 60]), solid([30, 60, 200])], "key", false).unwrap();
        let img = image::load_from_memory(&art.large).unwrap().into_rgb8();
        assert_eq!(img.dimensions(), (640, 640));
        let near = |p: &image::Rgb<u8>| p.0.iter().zip(red).all(|(&a, b)| a.abs_diff(b) < 12);
        // The front cover's middle is at (104, 152) of 256, mirrored when the pile leans the other way.
        assert!(near(img.get_pixel(260, 380)) || near(img.get_pixel(380, 380)));
        assert!(!near(img.get_pixel(2, 2)));
        assert!(draw(&[], "key", false).is_ok());
        // Sleeves still to come differ from missing ones, on the same ground.
        let shown = |coming| image::load_from_memory(&draw(&[solid(red)], "key", coming).unwrap().large).unwrap().into_rgb8();
        let (first, last) = (shown(true), shown(false));
        assert_ne!(first, last);
        assert_eq!(first.get_pixel(2, 2), last.get_pixel(2, 2));
    }

    #[test]
    fn a_video_still_loses_its_bars() {
        let barred = RgbImage::from_fn(480, 360, |_, y| image::Rgb(if (45..315).contains(&y) { [200, 30, 40] } else { [0; 3] }));
        assert_eq!(unbarred(barred).dimensions(), (480, 266));
        assert_eq!(unbarred(RgbImage::from_pixel(480, 360, image::Rgb([200, 30, 40]))).dimensions(), (480, 360));
    }

    #[test]
    fn keeps_and_forgets_a_cover() {
        let root = std::env::temp_dir().join(format!("serafin-radio-{}", std::process::id()));
        let dirs = [root.join("cache"), root.join("kept")];
        let url = write(&dirs[0], "", &Art { large: vec![1], small: vec![2] }).unwrap();
        assert!(small_in(&dirs, &url).unwrap().ends_with("-small.jpg"));
        assert_eq!(small_in(&dirs, "file:///elsewhere/a.jpg"), None);
        let kept = keep_in(&dirs[1], &url, "PL/ab").unwrap();
        assert_eq!(kept_in(&dirs[1], "PL/ab"), Some(kept.clone()));
        assert_eq!(kept_in(&dirs[1], "PL/a"), None);
        let small = small_in(&dirs, &kept).unwrap();
        assert_eq!(std::fs::read(small.strip_prefix("file://").unwrap()).unwrap(), [2]);
        let again = keep_in(&dirs[1], &kept, "PL/ab").unwrap();
        assert_eq!(std::fs::read_dir(&dirs[1]).unwrap().count(), 2);
        assert_ne!(again, kept);
        forget_in(&dirs[1], "PL/ab");
        assert_eq!(kept_in(&dirs[1], "PL/ab"), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
