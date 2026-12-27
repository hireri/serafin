//! The UI prefs on Android and iPhone.

use std::sync::Mutex;

/// Where the UI prefs live. eframe finds no data directory on a phone (`storage_dir` is `None` there), so they sit next to
/// the daemon's own files: prefs.json instead of eframe's app.ron.
fn file() -> std::path::PathBuf {
    crate::backend::data_dir().join("prefs.json")
}

pub fn load() -> Option<crate::app::Prefs> {
    let path = file();
    let json = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&json).map_err(|e| eprintln!("prefs: {}: {e}", path.display())).ok()
}

/// Writes what the next start restores, and only when it changed.
pub fn save(a: &crate::app::App) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let Ok(json) = serde_json::to_string(&a.prefs()) else { return };
    let mut last = LAST.lock().unwrap();
    if *last == json {
        return;
    }
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &json).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
        *last = json;
    }
}
