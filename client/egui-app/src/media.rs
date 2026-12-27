#![allow(dead_code)]
// OS media controls (MPRIS on Linux, SMTC on Windows, Now Playing on macOS) via souvlaki.

#[cfg(not(target_os = "android"))]
use std::sync::mpsc::{self, Receiver};
#[cfg(any(not(target_os = "android"), test))]
use std::time::Duration;
use std::time::Instant;

#[cfg(not(target_os = "android"))]
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

/// Used when the OS asks for a seek without saying how far.
const DEFAULT_SEEK_SECS: f32 = 5.0;
/// Drift beyond this (vs. extrapolated position) counts as a seek. MPRIS clients extrapolate
/// position themselves, so smaller drift is not pushed.
const JUMP_TOLERANCE_SECS: f32 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek(f32),
    SeekBy(f32),
    SetVolume(f32),
    /// Raise (1) or lower (-1) the volume by the volume step setting.
    VolumeStep(i8),
    Like,
    /// The output device went away (Android).
    Noisy,
}

#[derive(Debug, Clone, PartialEq)]
struct Meta {
    title: String,
    artist: String,
    album: String,
    cover_url: Option<String>,
    duration_secs: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
struct Progress {
    playing: bool,
    pos_secs: f32,
    at: Instant,
}

#[cfg(not(target_os = "android"))]
pub struct Media {
    controls: MediaControls,
    rx: Receiver<Cmd>,
    meta: Option<Meta>,
    /// Last state pushed to the OS. `None` means stopped (or never set).
    progress: Option<Progress>,
    /// Last volume pushed; MPRIS clients step from the published value, so it must match the app's.
    volume: Option<f32>,
}

#[cfg(not(target_os = "android"))]
impl Media {
    /// `wake` is called from souvlaki's thread when a command arrives.
    /// `hwnd` is required on Windows and ignored elsewhere.
    pub fn new(wake: impl Fn() + Send + Sync + 'static, hwnd: Option<*mut std::ffi::c_void>) -> Option<Media> {
        let config = PlatformConfig { dbus_name: "serafin", display_name: "Serafin", hwnd };
        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("media: OS controls unavailable: {e:?}");
                return None;
            }
        };
        let (tx, rx) = mpsc::channel();
        let attached = controls.attach(move |ev| {
            if let Some(cmd) = map_event(ev) {
                if tx.send(cmd).is_ok() {
                    wake();
                }
            }
        });
        if let Err(e) = attached {
            eprintln!("media: failed to attach OS controls: {e:?}");
            return None;
        }
        Some(Media { controls, rx, meta: None, progress: None, volume: None })
    }

    pub fn set_metadata(&mut self, title: &str, artist: &str, album: &str, cover_url: Option<&str>, duration_secs: Option<f32>) {
        // iOS takes artwork only from a file, so the cover is pushed once it is on disk.
        #[cfg(target_os = "ios")]
        let kept = cover_url.and_then(artwork);
        #[cfg(target_os = "ios")]
        let cover_url = kept.as_deref();
        let unchanged = self.meta.as_ref().is_some_and(|m| {
            m.title == title
                && m.artist == artist
                && m.album == album
                && m.cover_url.as_deref() == cover_url
                && m.duration_secs == duration_secs
        });
        if unchanged {
            return;
        }
        let duration = duration_secs.map(|d| Duration::from_secs_f32(d.max(0.0)));
        let meta = MediaMetadata {
            title: Some(title),
            artist: Some(artist),
            album: Some(album),
            cover_url,
            duration,
        };
        if let Err(e) = self.controls.set_metadata(meta) {
            eprintln!("media: set_metadata failed: {e:?}");
        }
        self.meta = Some(Meta {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            cover_url: cover_url.map(str::to_owned),
            duration_secs,
        });
        // The new dictionary has no position in it yet.
        #[cfg(target_os = "ios")]
        {
            self.progress = None;
        }
    }

    pub fn set_playback(&mut self, playing: bool, position_secs: f32) {
        let now = Instant::now();
        let pos = position_secs.max(0.0);
        let expected = match self.progress {
            Some(p) if p.playing => p.pos_secs + (now - p.at).as_secs_f32(),
            Some(p) => p.pos_secs,
            None => pos,
        };
        let state_changed = self.progress.is_none_or(|p| p.playing != playing);
        let jumped = (pos - expected).abs() > JUMP_TOLERANCE_SECS;
        if !state_changed && !jumped {
            return;
        }
        let progress = Some(MediaPosition(Duration::from_secs_f32(pos)));
        let playback = if playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        };
        if let Err(e) = self.controls.set_playback(playback) {
            eprintln!("media: set_playback failed: {e:?}");
        }
        self.progress = Some(Progress { playing, pos_secs: pos, at: now });
        #[cfg(target_os = "ios")]
        crate::ios::set_playing(playing);
    }

    /// Publishes the volume (0..1). Only MPRIS exposes one; elsewhere this is a no-op.
    pub fn set_volume(&mut self, v: f32) {
        if self.volume == Some(v) {
            return;
        }
        self.volume = Some(v);
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
        if let Err(e) = self.controls.set_volume(v as f64) {
            eprintln!("media: set_volume failed: {e:?}");
        }
    }

    pub fn set_stopped(&mut self) {
        if self.progress.take().is_some() {
            #[cfg(target_os = "ios")]
            crate::ios::set_playing(false);
            if let Err(e) = self.controls.set_playback(MediaPlayback::Stopped) {
                eprintln!("media: set_playback(stopped) failed: {e:?}");
            }
        }
    }

    /// Drains commands received from the OS since the last call.
    pub fn poll(&self) -> Vec<Cmd> {
        #[allow(unused_mut)]
        let mut cmds: Vec<Cmd> = self.rx.try_iter().collect();
        #[cfg(target_os = "ios")]
        cmds.extend(crate::ios::take_cmds());
        cmds
    }
}

/// The `file://` address of the cover at `url`, fetching it first if needed.
#[cfg(target_os = "ios")]
fn artwork(url: &str) -> Option<String> {
    /// The picture asked for last, and its file once there is one.
    static NOW: std::sync::Mutex<(String, Option<std::path::PathBuf>)> = std::sync::Mutex::new((String::new(), None));
    if url.starts_with("file://") {
        return Some(url.to_owned());
    }
    let address = |f: &std::path::Path| format!("file://{}", f.display());
    if let Some(f) = crate::covers::file(url).filter(|f| f.exists()) {
        return Some(address(&f));
    }
    let mut now = NOW.lock().unwrap();
    if now.0 == url {
        return now.1.as_deref().map(address);
    }
    *now = (url.to_owned(), None);
    let url = url.to_owned();
    std::thread::spawn(move || {
        let Ok(bytes) = crate::covers::fetch(&url) else { return };
        // A server's own picture isn't kept by `covers`, so the one playing gets a file of its own.
        let file = crate::covers::file(&url).filter(|f| f.exists()).or_else(|| {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let dir = crate::backend::data_dir().join("cache").join("now-playing");
            let _ = std::fs::remove_dir_all(&dir);
            // A new name each time: iOS may go by the name and keep the old picture.
            let f = dir.join(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
            std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&f, bytes)).ok().map(|()| f)
        });
        let mut now = NOW.lock().unwrap();
        if now.0 == url {
            now.1 = file;
            crate::ios::wake_ui();
        }
    });
    None
}

#[cfg(not(target_os = "android"))]
fn map_event(ev: MediaControlEvent) -> Option<Cmd> {
    use MediaControlEvent as E;
    Some(match ev {
        E::Play => Cmd::Play,
        E::Pause | E::Stop => Cmd::Pause,
        E::Toggle => Cmd::Toggle,
        E::Next => Cmd::Next,
        E::Previous => Cmd::Prev,
        E::Seek(dir) => Cmd::SeekBy(sign(dir) * DEFAULT_SEEK_SECS),
        E::SeekBy(dir, by) => Cmd::SeekBy(sign(dir) * by.as_secs_f32()),
        E::SetPosition(MediaPosition(at)) => Cmd::Seek(at.as_secs_f32()),
        E::SetVolume(v) => Cmd::SetVolume(v as f32),
        _ => return None,
    })
}

#[cfg(not(target_os = "android"))]
fn sign(dir: SeekDirection) -> f32 {
    match dir {
        SeekDirection::Forward => 1.0,
        SeekDirection::Backward => -1.0,
    }
}

/// Android has no souvlaki backend: the same API drives a MediaSession in Kotlin (Host.kt) through JNI.
#[cfg(target_os = "android")]
pub struct Media {
    meta: Option<Meta>,
    progress: Option<Progress>,
}

#[cfg(target_os = "android")]
impl Media {
    pub fn new(wake: impl Fn() + Send + Sync + 'static, _hwnd: Option<*mut std::ffi::c_void>) -> Option<Media> {
        crate::android::set_wake(wake);
        Some(Media { meta: None, progress: None })
    }

    pub fn set_metadata(&mut self, title: &str, artist: &str, album: &str, cover_url: Option<&str>, duration_secs: Option<f32>) {
        let meta = Meta { title: title.into(), artist: artist.into(), album: album.into(), cover_url: cover_url.map(Into::into), duration_secs };
        if self.meta.as_ref() == Some(&meta) {
            return;
        }
        crate::android::set_metadata(title, artist, album, cover_url.unwrap_or(""), (duration_secs.unwrap_or(0.) * 1000.) as i64);
        self.meta = Some(meta);
    }

    pub fn set_playback(&mut self, playing: bool, position_secs: f32) {
        let now = Instant::now();
        let pos = position_secs.max(0.0);
        let expected = match self.progress {
            Some(p) if p.playing => p.pos_secs + (now - p.at).as_secs_f32(),
            Some(p) => p.pos_secs,
            None => pos,
        };
        if self.progress.is_some_and(|p| p.playing == playing) && (pos - expected).abs() <= JUMP_TOLERANCE_SECS {
            return;
        }
        crate::android::set_playback(if playing { 2 } else { 1 }, (pos * 1000.) as i64);
        self.progress = Some(Progress { playing, pos_secs: pos, at: now });
    }

    pub fn set_volume(&mut self, _v: f32) {}

    pub fn set_stopped(&mut self) {
        self.meta = None;
        if self.progress.take().is_some() {
            crate::android::set_playback(0, 0);
        }
    }

    pub fn poll(&self) -> Vec<Cmd> {
        crate::android::take_cmds()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a session D-Bus; run with --ignored"]
    fn mpris_publishes_metadata() {
        let mut m = Media::new(|| {}, None).expect("MPRIS backend failed to start");
        m.set_metadata("Test", "Artist", "Album", None, Some(200.0));
        m.set_playback(true, 10.0);
        std::thread::sleep(Duration::from_secs(1));
        let out = std::process::Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.mpris.MediaPlayer2.serafin",
                "/org/mpris/MediaPlayer2",
                "org.freedesktop.DBus.Properties.Get",
                "string:org.mpris.MediaPlayer2.Player",
                "string:Metadata",
            ])
            .output()
            .expect("dbus-send not available");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("\"Test\""), "title not found in Metadata:\n{text}");
    }
}
