//! Looks for a newer release of the project on GitHub; one request on a worker thread, never on the UI thread.

use crate::data::Remote;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::time::Duration;

const API: &str = "https://api.github.com/repos/hireri/serafin/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Release {
    pub tag_name: String,
    pub body: String,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    /// `sha256:<hex>`, set by GitHub for the file it stored.
    pub digest: String,
}

impl Release {
    /// The Windows installer attached to the release, if the build produced one.
    pub fn setup(&self) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name.starts_with("Serafin-Setup-") && a.name.ends_with(".exe") && a.browser_download_url.starts_with(DOWNLOADS) && a.digest.starts_with("sha256:"))
    }
}

const DOWNLOADS: &str = "https://github.com/hireri/serafin/releases/download/";

/// True for a copy put in place by the installer (it leaves its uninstaller beside the executable); a portable zip updates by hand.
pub fn installed() -> bool {
    cfg!(windows) && std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("unins000.exe").exists())).unwrap_or(false)
}

static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn installing() -> bool {
    BUSY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Downloads the release's setup and runs it silently; it closes Serafin, replaces the files and starts the new one.
pub fn install(ctx: &eframe::egui::Context, asset: Asset) {
    if BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    crate::toast::info("Downloading the update…");
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        match download_and_run(&asset) {
            Ok(()) => crate::tray::quit(),
            Err(e) => {
                BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
                crate::toast::error(format!("Update failed: {e}"));
            }
        }
        ctx.request_repaint();
    });
}

fn matches_digest(digest: &str, sum: &[u8]) -> bool {
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    digest.strip_prefix("sha256:").is_some_and(|d| d.eq_ignore_ascii_case(&hex))
}

fn download_and_run(asset: &Asset) -> Result<(), String> {
    // A fixed name inside our own folder; GitHub names are not trusted as path components.
    let dir = std::env::temp_dir().join("serafin-update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("Serafin-Setup.exe");
    let resp = ureq::get(&asset.browser_download_url).set("User-Agent", "serafin").timeout(Duration::from_secs(600)).call().map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut src = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut src, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
    }
    drop(file);
    if !matches_digest(&asset.digest, hash.finalize().as_slice()) {
        let _ = std::fs::remove_file(&path);
        return Err("the download doesn't match its checksum".into());
    }
    // /CLOSEAPPLICATIONS is the installer's own Restart Manager close; its postinstall entry relaunches Serafin when silent.
    std::process::Command::new(&path).args(["/SILENT", "/CLOSEAPPLICATIONS", "/NOCANCEL"]).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

static LATEST: LazyLock<Remote<Release>> = LazyLock::new(Remote::new);

pub fn latest() -> &'static Remote<Release> {
    &LATEST
}

fn parts(v: &str) -> Vec<u32> {
    v.trim_start_matches('v').split(|c: char| !c.is_ascii_digit()).map_while(|p| p.parse().ok()).collect()
}

pub fn newer(tag: &str) -> bool {
    parts(tag) > parts(VERSION)
}

/// Fetches the latest release once per session (a no-op while loaded); `force` fetches again. A newer one raises a toast.
pub fn check(ctx: &eframe::egui::Context, force: bool) {
    if force {
        LATEST.reset();
    }
    LATEST.ensure(ctx, || {
        let r: Release = match ureq::get(API).set("User-Agent", "serafin").set("Accept", "application/vnd.github+json").timeout(Duration::from_secs(10)).call() {
            Ok(r) => r.into_json().map_err(|e| e.to_string())?,
            Err(ureq::Error::Status(404, _)) => return Err("No releases published yet".into()),
            Err(e) => return Err(e.to_string()),
        };
        if newer(&r.tag_name) {
            crate::toast::info(format!("Serafin {} is available", r.tag_name));
        }
        Ok(r)
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn compares_versions() {
        assert!(super::parts("v1.10.0") > super::parts("1.9.3"));
        assert_eq!(super::parts("v2.0.1-beta"), [2, 0, 1]);
        assert!(!super::newer(super::VERSION));
        assert!(super::matches_digest("sha256:00ff", &[0, 255]));
        assert!(!super::matches_digest("sha256:00fe", &[0, 255]));
        assert!(!super::matches_digest("00ff", &[0, 255]));
    }
}
