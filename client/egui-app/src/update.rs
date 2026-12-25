//! Looks for a newer release of the project on GitHub; one request on a worker thread, never on the UI thread.

use crate::data::Remote;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicU32, Ordering}, LazyLock};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/hireri/serafin/releases";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Release {
    pub tag_name: String,
    pub draft: bool,
    pub body: String,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
    /// `sha256:<hex>`, set by GitHub for the file it stored.
    pub digest: String,
}

impl Release {
    /// What this copy can update itself with: the APK on Android, the installer for an installed Windows copy, else nothing.
    pub fn file(&self) -> Option<&Asset> {
        let (start, end) = if cfg!(target_os = "android") { ("Serafin-", "-arm64.apk") } else { ("Serafin-Setup-", ".exe") };
        if !cfg!(target_os = "android") && !installed() {
            return None;
        }
        self.assets.iter().find(|a| a.name.starts_with(start) && a.name.ends_with(end) && a.browser_download_url.starts_with(DOWNLOADS) && a.digest.starts_with("sha256:"))
    }

    /// The release notes as plain text, without what GitHub puts around them; empty when nothing else was written.
    pub fn notes(&self) -> String {
        let lines = self.body.lines().map(str::trim).filter(|l| !l.starts_with("**Full Changelog**") && !l.starts_with("<!--") && !l.ends_with("What's Changed"));
        let plain = |l: &str| {
            let l = l.split(" by @").next().unwrap_or(l).trim_start_matches('#').trim_start().replace("**", "").replace('`', "");
            match l.strip_prefix("* ").or(l.strip_prefix("- ")) {
                Some(l) => format!("• {l}"),
                None => l,
            }
        };
        lines.map(plain).collect::<Vec<_>>().join("\n").trim().to_string()
    }
}

const DOWNLOADS: &str = "https://github.com/hireri/serafin/releases/download/";

/// True for a copy put in place by the installer (it leaves its uninstaller beside the executable); a portable zip updates by hand.
pub fn installed() -> bool {
    cfg!(windows) && std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("unins000.exe").exists())).unwrap_or(false)
}

/// How far the download is in thousandths, or `IDLE`.
static PROGRESS: AtomicU32 = AtomicU32::new(IDLE);
const IDLE: u32 = u32::MAX;

/// 0..1 while an update is being fetched and handed over.
pub fn progress() -> Option<f32> {
    Some(PROGRESS.load(Ordering::Relaxed)).filter(|p| *p != IDLE).map(|p| p as f32 / 1000.)
}

/// Downloads the update and starts it. Windows: the setup runs silently, closes Serafin and starts the new one.
/// Android: the system's installer asks, and backing out of it leaves the file there for the next try.
pub fn install(ctx: &eframe::egui::Context, asset: Asset) {
    if PROGRESS.compare_exchange(IDLE, 0, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    if !cfg!(target_os = "android") {
        crate::toast::info("Downloading the update…");
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        match download(&ctx, &asset).and_then(|p| run(&p)) {
            Ok(()) if !cfg!(target_os = "android") => crate::tray::quit(),
            r => {
                PROGRESS.store(IDLE, Ordering::Relaxed);
                if let Err(e) = r {
                    crate::toast::error(format!("Update failed: {e}"));
                }
            }
        }
        ctx.request_repaint();
    });
}

/// A folder of our own; on Android the one `ImageProvider` (Host.kt) serves to the installer.
fn dir() -> PathBuf {
    if cfg!(target_os = "android") { crate::backend::data_dir().join("cache").join("update") } else { std::env::temp_dir().join("serafin-update") }
}

fn matches_digest(digest: &str, sum: &[u8]) -> bool {
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    digest.strip_prefix("sha256:").is_some_and(|d| d.eq_ignore_ascii_case(&hex))
}

fn is_whole(path: &Path, digest: &str) -> bool {
    let mut hash = Sha256::new();
    std::fs::File::open(path).and_then(|mut f| std::io::copy(&mut f, &mut hash)).is_ok() && matches_digest(digest, hash.finalize().as_slice())
}

/// The update's file, checked against GitHub's checksum; fetched only if a whole one isn't there already.
fn download(ctx: &eframe::egui::Context, asset: &Asset) -> Result<PathBuf, String> {
    // A fixed name inside our own folder; GitHub names are not trusted as path components.
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let path = dir().join(if cfg!(target_os = "android") { "Serafin.apk" } else { "Serafin-Setup.exe" });
    if is_whole(&path, &asset.digest) {
        return Ok(path);
    }
    let resp = ureq::get(&asset.browser_download_url).set("User-Agent", "serafin").timeout(Duration::from_secs(1800)).call().map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut src = resp.into_reader();
    let (mut buf, mut got) = ([0u8; 64 * 1024], 0u64);
    loop {
        let n = std::io::Read::read(&mut src, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        let p = (got * 1000 / asset.size.max(1)).min(1000) as u32;
        if PROGRESS.swap(p, Ordering::Relaxed) != p {
            ctx.request_repaint();
        }
    }
    drop(file);
    if !is_whole(&path, &asset.digest) {
        let _ = std::fs::remove_file(&path);
        return Err("the download doesn't match its checksum".into());
    }
    Ok(path)
}

#[cfg(target_os = "android")]
fn run(_: &Path) -> Result<(), String> {
    // Android lets only an app on screen open the installer.
    if !crate::android::install_update() {
        crate::android::notify_quiet("Update downloaded", "Open About & updates in Serafin to install it");
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn run(path: &Path) -> Result<(), String> {
    // /CLOSEAPPLICATIONS is the installer's own Restart Manager close; its postinstall entry relaunches Serafin when silent.
    std::process::Command::new(path).args(["/SILENT", "/CLOSEAPPLICATIONS", "/NOCANCEL"]).spawn().map(drop).map_err(|e| e.to_string())
}

static LATEST: LazyLock<Remote<Release>> = LazyLock::new(Remote::new);

pub fn latest() -> &'static Remote<Release> {
    &LATEST
}

/// Orders versions: the numbers, then a release above its own candidates (`0.2.1-rc3` < `0.2.1`), then the candidate's number.
fn key(v: &str) -> (Vec<u32>, u32) {
    let (nums, pre) = v.trim_start_matches('v').split_once('-').map_or((v.trim_start_matches('v'), None), |(n, p)| (n, Some(p)));
    let pre = pre.map_or(u32::MAX, |p| p.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0));
    (nums.split('.').map_while(|p| p.parse().ok()).collect(), pre)
}

pub fn newer(tag: &str) -> bool {
    key(tag) > key(VERSION)
}

/// Built by hand: only the release workflow stamps a version.
pub fn dev() -> bool {
    VERSION == "0.0.0"
}

/// A newer release is known and worth pointing at.
pub fn available() -> bool {
    !dev() && matches!(&*LATEST.lock(), crate::data::State::Ready(r) if newer(&r.tag_name))
}

/// Candidates are offered only to someone already on one (or on a development build).
fn follows_candidates() -> bool {
    dev() || VERSION.contains('-')
}

/// Fetches the latest release once per session (a no-op while loaded); `force` fetches again. A newer one raises a toast.
pub fn check(ctx: &eframe::egui::Context, force: bool) {
    if force {
        LATEST.reset();
    }
    LATEST.ensure(ctx, || {
        let get = |url: String| ureq::get(&url).set("User-Agent", "serafin").set("Accept", "application/vnd.github+json").timeout(Duration::from_secs(10)).call();
        let none = || "No releases published yet".to_string();
        let resp = get(if follows_candidates() { format!("{API}?per_page=30") } else { format!("{API}/latest") }).map_err(|e| match e {
            ureq::Error::Status(404, _) => none(),
            e => e.to_string(),
        })?;
        let r = if follows_candidates() {
            let all: Vec<Release> = resp.into_json().map_err(|e| e.to_string())?;
            all.into_iter().filter(|r| !r.draft && (!cfg!(target_os = "android") || r.file().is_some())).max_by_key(|r| key(&r.tag_name)).ok_or_else(none)?
        } else {
            resp.into_json::<Release>().map_err(|e| e.to_string())?
        };
        if cfg!(target_os = "android") && !newer(&r.tag_name) {
            // What the last update was installed from.
            let _ = std::fs::remove_dir_all(dir());
        }
        if newer(&r.tag_name) && !dev() {
            crate::toast::info(format!("Serafin {} is available", r.tag_name));
        }
        Ok(r)
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn compares_versions() {
        let order = ["v0.1.1", "0.2.0-rc9", "v0.2.0-rc10", "v0.2.0", "v0.2.1-rc1", "0.2.1", "v0.10.0"];
        assert!(order.windows(2).all(|w| super::key(w[0]) < super::key(w[1])));
        assert_eq!(super::key("v0.2.1-rc3"), super::key("0.2.1-rc3"));
        assert!(!super::newer(super::VERSION));
        assert!(super::matches_digest("sha256:00ff", &[0, 255]));
        assert!(!super::matches_digest("sha256:00fe", &[0, 255]));
        assert!(!super::matches_digest("00ff", &[0, 255]));
    }

    #[test]
    fn notes_drop_what_github_adds() {
        let r = |body: &str| super::Release { body: body.into(), ..Default::default() };
        assert_eq!(r("**Full Changelog**: https://github.com/a/b/compare/v1...v2").notes(), "");
        assert_eq!(r("## What's Changed\r\n* feat: `x` by @me in https://e.x/1\r\n\r\n## Fixes\n- **One** thing\n\n**Full Changelog**: https://e.x").notes(), "• feat: x\n\nFixes\n• One thing");
    }
}
