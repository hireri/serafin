//! The identity shown in parties: a name and a small picture chosen once and kept on this device.

use crate::backend::data_dir;
use eframe::egui;
use image::{imageops::FilterType, ImageFormat};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const SIDE: u32 = 128;

#[derive(Clone, Default)]
pub struct Profile {
    pub name: String,
    /// PNG, square, at most 128x128.
    pub avatar: Option<Vec<u8>>,
}

/// What `load` last read or what was saved since, with the picture's uri, so the UI does not hit the disk every frame.
static CURRENT: Mutex<Option<(String, Option<(String, Arc<[u8]>)>)>> = Mutex::new(None);

pub fn load() -> Profile {
    Profile {
        name: std::fs::read_to_string(data_dir().join("profile.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        avatar: std::fs::read(data_dir().join("profile.png")).ok(),
    }
}

fn current<R>(f: impl FnOnce(&mut (String, Option<(String, Arc<[u8]>)>)) -> R) -> R {
    let mut g = CURRENT.lock().unwrap();
    f(g.get_or_insert_with(|| {
        let p = load();
        (p.name, p.avatar.map(|b| (avatar_uri(&b), b.into())))
    }))
}

/// When the profile last changed on any device (epoch ms), 0 if it never did. Of two edits the later one wins.
static AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

pub fn stamp() -> i64 {
    use std::sync::atomic::Ordering::Relaxed;
    if AT.load(Relaxed) < 0 {
        // A profile saved before syncing existed counts from when its file was written.
        let saved = std::fs::read_to_string(data_dir().join("profile.at")).ok().and_then(|s| s.trim().parse().ok());
        let old = || std::fs::metadata(data_dir().join("profile.json")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
        AT.store(saved.unwrap_or_else(old), Relaxed);
    }
    AT.load(Relaxed)
}

/// Writes a file of the profile, making the folder first: on a fresh install nothing has created it yet and the write
/// would fail silently, leaving a profile that never persists.
fn save(path: &std::path::Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes)
}

fn set_stamp(at: i64) {
    AT.store(at, std::sync::atomic::Ordering::Relaxed);
    let _ = save(&data_dir().join("profile.at"), at.to_string());
}

/// A local edit: stamps it and sends the profile to the other devices.
fn edited() {
    set_stamp(crate::sync::epoch_ms().max(stamp() + 1));
    crate::sync::send_profile();
}

/// Name, picture and stamp as sent to the other devices.
pub fn shared() -> (String, Option<Vec<u8>>, i64) {
    (name(), current(|c| c.1.as_ref().map(|p| p.1.to_vec())), stamp())
}

/// A profile from another device: taken if it is newer than this one. True if it was.
pub fn apply(name: &str, png: Option<Vec<u8>>, at: i64) -> bool {
    // Pictures are always small (see `SIDE`); anything else is not one of ours.
    if at <= stamp() || png.as_ref().is_some_and(|p| p.len() > 512 * 1024 || image::load_from_memory(p).is_err()) {
        return false;
    }
    set_stamp(at);
    save_name_quiet(name);
    match png {
        Some(png) => {
            let _ = save(&data_dir().join("profile.png"), &png);
            current(|c| c.1 = Some((avatar_uri(&png), png.into())));
        }
        None => remove_avatar(),
    }
    true
}

pub fn name() -> String {
    current(|c| c.0.clone())
}

/// The registered picture's uri, once `keep` has run on the egui context.
pub fn picture_uri() -> Option<String> {
    current(|c| c.1.as_ref().map(|p| p.0.clone()))
}

fn save_name_quiet(name: &str) {
    let name = name.trim();
    current(|c| c.0 = name.to_owned());
    let _ = save(&data_dir().join("profile.json"), serde_json::to_vec(name).unwrap_or_default());
}

pub fn save_name(name: &str) {
    if name.trim() != self::name() {
        save_name_quiet(name);
        edited();
    }
}

pub fn set_avatar_from_file(path: impl AsRef<std::path::Path>) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    WANTED.fetch_add(1, Ordering::Relaxed);
    set_avatar_from_bytes(&bytes)?;
    keep_own();
    OWN_AGAIN.store(true, Ordering::Relaxed);
    Ok(())
}

/// Counts the pictures asked for, so an account's that arrives late does not replace a newer choice.
static WANTED: AtomicU64 = AtomicU64::new(0);
/// An account's picture is no longer the choice: the user picked a file, or the picture could not be fetched.
static OWN_AGAIN: AtomicBool = AtomicBool::new(false);

pub fn take_own_again() -> bool {
    OWN_AGAIN.swap(false, Ordering::Relaxed)
}

/// The last picture of the user's own with its uri, kept while an account's is worn instead so it can be gone back to.
static OWN: Mutex<Option<Option<(String, Arc<[u8]>)>>> = Mutex::new(None);

fn own<R>(f: impl FnOnce(&mut Option<(String, Arc<[u8]>)>) -> R) -> R {
    f(OWN.lock().unwrap().get_or_insert_with(|| std::fs::read(data_dir().join("profile-own.png")).ok().map(|b| (avatar_uri(&b), b.into()))))
}

pub fn own_uri() -> Option<String> {
    own(|o| o.as_ref().map(|p| p.0.clone()))
}

/// Makes the present picture the user's own one.
pub fn keep_own() {
    if let Some(png) = current(|c| c.1.clone()) {
        let _ = save(&data_dir().join("profile-own.png"), &png.1);
        own(|o| *o = Some(png));
    }
}

/// Back to the user's own picture.
pub fn wear_own() {
    WANTED.fetch_add(1, Ordering::Relaxed);
    if let Some(Err(e)) = own(|o| o.clone()).map(|(_, png)| set_avatar_from_bytes(&png)) {
        crate::toast::error(e);
    }
}

pub fn set_avatar_from_bytes(bytes: &[u8]) -> Result<(), String> {
    let png = square_png(bytes)?;
    save(&data_dir().join("profile.png"), &png).map_err(|e| e.to_string())?;
    current(|c| c.1 = Some((avatar_uri(&png), png.into())));
    edited();
    Ok(())
}

/// Asks for a picture file and makes it the profile's.
pub fn pick(ctx: &egui::Context) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    use crate::rfd;
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let file = rfd::FileDialog::new().set_title("Choose a picture").add_filter("Image", &["jpg", "jpeg", "png", "webp"]).pick_file();
        if let Some(Err(e)) = file.map(set_avatar_from_file) {
            crate::toast::error(e);
        }
        ctx.request_repaint();
    });
}

/// Fetches the picture at `url` (an account's) and makes it the profile's.
pub fn copy_from(ctx: &egui::Context, url: String) {
    let ctx = ctx.clone();
    let n = WANTED.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        let mut b = vec![];
        let got = ureq::get(&url).call().map_err(|e| e.to_string()).and_then(|r| std::io::Read::read_to_end(&mut std::io::Read::take(r.into_reader(), 8 << 20), &mut b).map_err(|e| e.to_string()));
        if WANTED.load(Ordering::Relaxed) != n {
            return;
        }
        if let Err(e) = got.and_then(|_| set_avatar_from_bytes(&b)) {
            OWN_AGAIN.store(true, Ordering::Relaxed);
            crate::toast::error(e);
        }
        ctx.request_repaint();
    });
}

fn remove_avatar() {
    let _ = std::fs::remove_file(data_dir().join("profile.png"));
    current(|c| c.1 = None);
}

pub fn clear_avatar() {
    remove_avatar();
    edited();
}

/// Any common image as a centre-cropped square PNG, at most 128px a side.
fn square_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes).map_err(|_| "That is not an image Serafin can read".to_string())?.to_rgba8();
    let side = img.width().min(img.height());
    let sq = image::imageops::crop_imm(&img, (img.width() - side) / 2, (img.height() - side) / 2, side, side).to_image();
    let out = if side > SIDE { image::imageops::resize(&sq, SIDE, SIDE, FilterType::Lanczos3) } else { sq };
    let mut png = std::io::Cursor::new(vec![]);
    out.write_to(&mut png, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(png.into_inner())
}

/// The uri a picture is registered under: the same bytes always map to the same one.
pub fn avatar_uri(png: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(png)[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("bytes://avatar/{hex}.png")
}

/// Pictures other party members sent, by uri.
static REMOTE: Mutex<Vec<(String, Arc<[u8]>)>> = Mutex::new(Vec::new());

/// Keeps a member's picture for `keep` to register; the newest 32 stay.
pub fn remember(png: Vec<u8>) {
    let uri = avatar_uri(&png);
    let mut r = REMOTE.lock().unwrap();
    if !r.iter().any(|p| p.0 == uri) {
        if r.len() >= 32 {
            r.remove(0);
        }
        r.push((uri, png.into()));
    }
}

/// The picture registered under `uri`, to pass on to another device.
pub fn picture(uri: &str) -> Option<Vec<u8>> {
    current(|c| c.1.clone()).filter(|p| p.0 == uri).or_else(|| REMOTE.lock().unwrap().iter().find(|p| p.0 == uri).cloned()).map(|p| p.1.to_vec())
}

/// Once per frame: egui forgets bytes along with an evicted cover, so put our own picture and the party's back (cheap when they are there).
pub fn keep(ctx: &egui::Context) {
    for (uri, png) in [current(|c| c.1.clone()), own(|o| o.clone())].into_iter().flatten() {
        ctx.include_bytes(uri, png);
    }
    for (uri, png) in REMOTE.lock().unwrap().iter() {
        ctx.include_bytes(uri.clone(), png.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_makes_the_data_folder_first() {
        // The folder is missing on a fresh install, and the pictures and the stamp are the first files written there.
        let dir = std::env::temp_dir().join(format!("serafin-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let png = dir.join("nested/data/profile.png");
        save(&png, b"bytes").unwrap();
        assert_eq!(std::fs::read(&png).unwrap(), b"bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crops_to_a_square_and_shrinks() {
        let wide = image::RgbaImage::from_fn(400, 200, |x, _| if x < 100 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        let mut src = std::io::Cursor::new(vec![]);
        wide.write_to(&mut src, ImageFormat::Png).unwrap();
        let png = square_png(src.get_ref()).unwrap();
        let out = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (128, 128));
        // The red left strip lies outside the centred 200x200 crop.
        assert_eq!(out.get_pixel(2, 64).0, [0, 0, 255, 255]);
        assert!(square_png(b"nope").is_err());
        assert!(avatar_uri(&png).starts_with("bytes://avatar/") && avatar_uri(&png).ends_with(".png"));
    }
}
