//! Single instance (a localhost lock) and the system tray. While a tray icon exists, closing the window hides it
//! and playback continues; "Quit" in the tray menu is the way out. Where windows can't be hidden (Wayland) the
//! window is destroyed instead and `main` recreates it on "show".

use eframe::egui::{Context, ViewportCommand};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::media::Cmd;

// ponytail: fixed port; swap for a per-user socket path if collisions with other software show up.
const LOCK_ADDR: &str = "127.0.0.1:47613";

static HAS_TRAY: AtomicBool = AtomicBool::new(false);
static DARK: AtomicBool = AtomicBool::new(true);
static MINI: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);
/// The window was closed to the tray and no longer exists; `main` keeps the player running until `show`.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// A show request that arrived while there was no window.
static WANT_SHOW: AtomicBool = AtomicBool::new(false);
/// The live window's context, `None` while hidden.
static CTX: Mutex<Option<Context>> = Mutex::new(None);
static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());

/// Playback commands clicked in the tray menu, drained by the app each frame.
pub fn take_cmds() -> Vec<Cmd> {
    std::mem::take(&mut *CMDS.lock().unwrap())
}

pub fn set_ctx(ctx: Option<Context>) {
    *CTX.lock().unwrap() = ctx;
}

/// Wakes the window's UI thread, if there is a window.
pub fn wake() {
    if let Some(c) = &*CTX.lock().unwrap() {
        c.request_repaint();
    }
}

fn send(c: Cmd) {
    CMDS.lock().unwrap().push(c);
    wake();
}

pub fn quitting() -> bool {
    QUITTING.load(Ordering::Relaxed)
}

/// True after the window was closed to the tray.
pub fn hidden() -> bool {
    HIDDEN.swap(false, Ordering::Relaxed)
}

/// True once if a show was requested while hidden.
pub fn take_show() -> bool {
    WANT_SHOW.swap(false, Ordering::Relaxed)
}

/// Commands `serafin --cmd <name>` can send to the running instance (for a compositor or desktop shortcut to call).
fn parse_cmd(name: &str) -> Option<Cmd> {
    Some(match name {
        "toggle" => Cmd::Toggle,
        "play" => Cmd::Play,
        "pause" => Cmd::Pause,
        "next" => Cmd::Next,
        "prev" => Cmd::Prev,
        "like" => Cmd::Like,
        "volup" => Cmd::VolumeStep(1),
        "voldown" => Cmd::VolumeStep(-1),
        _ => return None,
    })
}

fn is_app_uri(s: &str) -> bool {
    s.starts_with("serafin://") || s.starts_with("https://party.aveline.fish/join#") || s.starts_with("https://party.aveline.fish/pair#")
}

fn dispatch_uri(uri: &str) {
    let uri = uri.trim();
    if uri.starts_with("serafin://join") || uri.contains("/join#") || uri.contains("/join/") {
        crate::party::set_pending_invite(uri);
    } else if uri.starts_with("serafin://pair") || uri.contains("/pair#") || uri.contains("/pair/") {
        crate::sync::set_pending_link(uri);
    }
}

/// Takes the instance lock. If another instance holds it, asks that one to show its window (or, with `--cmd <name>` or a
/// `serafin://` link, forwards that to it) and exits.
pub fn acquire() -> Option<TcpListener> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let uri_arg = args.iter().find(|a| is_app_uri(a)).map(String::as_str);
    let (msg, require_running) = match args.as_slice() {
        [flag, name] if flag == "--cmd" => {
            if parse_cmd(name).is_none() {
                eprintln!("unknown command {name:?}; try toggle, play, pause, next, prev, like, volup, voldown");
                std::process::exit(2);
            }
            (name.as_str(), true)
        }
        _ => (uri_arg.unwrap_or("show"), false),
    };
    match TcpListener::bind(LOCK_ADDR) {
        Ok(l) if require_running => {
            drop(l);
            eprintln!("Serafin isn't running");
            std::process::exit(1);
        }
        Ok(l) => {
            if let Some(u) = uri_arg {
                dispatch_uri(u);
            }
            Some(l)
        }
        Err(_) => {
            if let Ok(mut s) = TcpStream::connect(LOCK_ADDR) {
                let _ = s.write_all(msg.as_bytes());
                std::process::exit(0);
            }
            None // something else owns the port: run anyway rather than refuse to start
        }
    }
}

/// Handles one connection to the lock port: a command name, a `serafin://` URI, or anything else to show the window.
fn handle(mut s: TcpStream) {
    let mut buf = String::new();
    let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(200)));
    let _ = std::io::Read::take(&mut s, 256).read_to_string(&mut buf);
    let msg = buf.trim();
    if is_app_uri(msg) {
        dispatch_uri(msg);
        show();
    } else if let Some(c) = parse_cmd(msg) {
        send(c);
    } else {
        show();
    }
}

/// True when the close button should hide to the tray instead of quitting.
pub fn hide_on_close() -> bool {
    HAS_TRAY.load(Ordering::Relaxed) && !quitting()
}

/// Adds or removes the XDG autostart entry (the packaged .desktop with `Exec` pointing at this binary); a no-op elsewhere.
pub fn set_autostart(on: bool) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let Some(file) = base.map(|b| b.join("autostart/serafin.desktop")) else { return };
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exec = format!("Exec=\"{}\"", exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
    let entry: String = include_str!("../packaging/serafin.desktop").lines().map(|l| if l.starts_with("Exec=") { exec.clone() } else { l.to_string() } + "\n").collect();
    if std::fs::create_dir_all(file.parent().unwrap()).and_then(|_| std::fs::write(&file, entry)).is_err() {
        eprintln!("couldn't write the autostart entry");
    }
}

/// Closes the window and has `main` keep the player running without it (headless, or in the mini player).
pub fn destroy(ctx: &Context) {
    HIDDEN.store(true, Ordering::Relaxed);
    ctx.send_viewport_cmd(ViewportCommand::Close); // already closing when called from the close button; needed at startup
}

/// Set while the mini player is the only window: a show request then goes to `main` instead of focusing it.
pub fn set_mini(on: bool) {
    MINI.store(on, Ordering::Relaxed);
}

/// Hides the window. Wayland can't hide one (winit ignores `Visible(false)`), so there the close goes through and the
/// window is destroyed; `main` notices `hidden()` and recreates it on `show`.
pub fn hide(ctx: &Context) {
    if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        destroy(ctx);
        return;
    }
    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
}

pub(crate) fn show() {
    let ctx = CTX.lock().unwrap().clone();
    let Some(ctx) = ctx.filter(|_| !MINI.load(Ordering::Relaxed)) else {
        WANT_SHOW.store(true, Ordering::Relaxed);
        wake();
        return;
    };
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

pub fn quit() {
    QUITTING.store(true, Ordering::Relaxed);
    if let Some(c) = &*CTX.lock().unwrap() {
        c.send_viewport_cmd(ViewportCommand::Close);
        c.request_repaint();
    }
}

/// The logo's small cut cropped to the glyph at 16/24/32/48 px, as (size, RGBA); the tray host picks the closest.
/// Monochrome: the logo's alpha filled white (dark panel) or black (light panel).
#[cfg(not(target_os = "android"))]
fn tray_icons(dark: bool) -> Vec<(u32, Vec<u8>)> {
    [&include_bytes!("../assets/logo/tray-16.png")[..], &include_bytes!("../assets/logo/tray-24.png")[..], &include_bytes!("../assets/logo/tray-32.png")[..], &include_bytes!("../assets/logo/tray-48.png")[..]]
        .map(|b| {
            let mut i = image::load_from_memory(b).expect("bundled tray icon").into_rgba8();
            let v = if dark { 255 } else { 0 };
            i.pixels_mut().for_each(|p| p.0[..3].fill(v));
            (i.width(), i.into_raw())
        })
        .into()
}

/// Repaints the tray icon for the panel's light/dark theme; cheap no-op when unchanged.
pub fn set_dark(dark: bool) {
    if HAS_TRAY.load(Ordering::Relaxed) && DARK.swap(dark, Ordering::Relaxed) != dark {
        platform::update(dark);
    }
}

pub fn start(lock: Option<TcpListener>) {
    if let Some(l) = lock {
        std::thread::spawn(move || l.incoming().flatten().for_each(handle));
    }
    platform::tray();
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ksni::{blocking::TrayMethods, menu::StandardItem, MenuItem};

    struct Tray {
        dark: bool,
    }

    static HANDLE: Mutex<Option<ksni::blocking::Handle<Tray>>> = Mutex::new(None);

    pub fn update(dark: bool) {
        if let Some(h) = &*HANDLE.lock().unwrap() {
            h.update(|t| t.dark = dark);
        }
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "serafin".into()
        }
        fn title(&self) -> String {
            "Serafin".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            tray_icons(self.dark)
                .into_iter()
                .map(|(n, mut d)| {
                    d.chunks_exact_mut(4).for_each(|p| p.rotate_right(1)); // RGBA -> ARGB
                    ksni::Icon { width: n as i32, height: n as i32, data: d }
                })
                .collect()
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            show();
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                StandardItem { label: "Play / Pause".into(), activate: Box::new(|_: &mut Self| send(Cmd::Toggle)), ..Default::default() }.into(),
                StandardItem { label: "Next".into(), activate: Box::new(|_: &mut Self| send(Cmd::Next)), ..Default::default() }.into(),
                StandardItem { label: "Previous".into(), activate: Box::new(|_: &mut Self| send(Cmd::Prev)), ..Default::default() }.into(),
                MenuItem::Separator,
                StandardItem { label: "Show Serafin".into(), activate: Box::new(|_: &mut Self| show()), ..Default::default() }.into(),
                StandardItem { label: "Quit".into(), activate: Box::new(|_: &mut Self| quit()), ..Default::default() }.into(),
            ]
        }
    }

    pub fn tray() {
        // Err means no StatusNotifier host (e.g. bare WM): leave HAS_TRAY false so the close button still quits.
        match (Tray { dark: DARK.load(Ordering::Relaxed) }).spawn() {
            Ok(h) => {
                HAS_TRAY.store(true, Ordering::Relaxed);
                *HANDLE.lock().unwrap() = Some(h); // static, so it is never dropped (a drop would remove the icon)
            }
            Err(e) => eprintln!("no system tray: {e}"),
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    thread_local!(static ICON: std::cell::RefCell<Option<tray_icon::TrayIcon>> = const { std::cell::RefCell::new(None) });

    // Tray and UI both live on the main thread.
    pub fn update(dark: bool) {
        ICON.with(|t| {
            if let (Some(t), Ok(i)) = (&*t.borrow(), Icon::from_rgba(tray_icons(dark).swap_remove(2).1, 32, 32)) {
                let _ = t.set_icon(Some(i));
            }
        });
    }

    pub fn tray() {
        let menu = Menu::new();
        let [play_i, next_i, prev_i, show_i, quit_i] = ["Play / Pause", "Next", "Previous", "Show Serafin", "Quit"].map(|l| MenuItem::new(l, true, None));
        let _ = menu.append_items(&[&play_i, &next_i, &prev_i, &PredefinedMenuItem::separator(), &show_i, &quit_i]);
        let Ok(icon) = Icon::from_rgba(tray_icons(true).swap_remove(2).1, 32, 32) else { return };
        let Ok(t) = TrayIconBuilder::new().with_icon(icon).with_tooltip("Serafin").with_menu(Box::new(menu)).with_menu_on_left_click(false).build() else { return };
        let (quit_id, play_id, next_id, prev_id) = (quit_i.id().clone(), play_i.id().clone(), next_i.id().clone(), prev_i.id().clone());
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| match e.id {
            id if id == quit_id => quit(),
            id if id == play_id => send(Cmd::Toggle),
            id if id == next_id => send(Cmd::Next),
            id if id == prev_id => send(Cmd::Prev),
            _ => show(),
        }));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show();
            }
        }));
        HAS_TRAY.store(true, Ordering::Relaxed);
        ICON.with(|i| *i.borrow_mut() = Some(t));
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    pub fn tray() {}
    pub fn update(_: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_names_map_to_commands() {
        assert_eq!(parse_cmd("like"), Some(Cmd::Like));
        assert_eq!(parse_cmd("voldown"), Some(Cmd::VolumeStep(-1)));
        assert_eq!(parse_cmd("show"), None);
    }
}
