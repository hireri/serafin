//! Whether the system is light or dark, on the platforms where winit doesn't say: Linux, Android and iOS.

use eframe::egui::{Context, RawInput, Theme};

/// Call for every frame's input.
pub fn fill(ctx: &Context, raw: &mut RawInput) {
    if let Some(dark) = dark(ctx) {
        raw.system_theme = Some(if dark { Theme::Dark } else { Theme::Light });
    }
}

#[cfg(target_os = "android")]
fn dark(_: &Context) -> Option<bool> {
    crate::android::night()
}

#[cfg(target_os = "ios")]
fn dark(_: &Context) -> Option<bool> {
    crate::ios::night()
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "ios")))]
fn dark(_: &Context) -> Option<bool> {
    None
}

/// The desktop portal's colour scheme, followed on a thread of its own from the first call.
#[cfg(target_os = "linux")]
fn dark(ctx: &Context) -> Option<bool> {
    use std::sync::{atomic::{AtomicU8, Ordering::Relaxed}, Once};
    /// 0 until the portal answers, 1 light, 2 dark.
    static NOW: AtomicU8 = AtomicU8::new(0);
    static START: Once = Once::new();
    START.call_once(|| {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let set = |scheme: u32| {
                NOW.store(if is_dark(scheme) { 2 } else { 1 }, Relaxed);
                ctx.request_repaint();
            };
            if let Err(e) = follow(set) {
                eprintln!("system theme: {e}");
            }
        });
    });
    match NOW.load(Relaxed) {
        0 => None,
        n => Some(n == 2),
    }
}

/// 1 prefers dark, 2 prefers light. 0 is no preference, which is what GNOME answers in light mode.
#[cfg(target_os = "linux")]
fn is_dark(scheme: u32) -> bool {
    scheme == 1
}

#[cfg(target_os = "linux")]
fn follow(set: impl Fn(u32)) -> zbus::Result<()> {
    use zbus::zvariant::{OwnedValue, Value};
    const NS: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    /// Older portals wrap the value in a second variant.
    fn number(v: &Value) -> Option<u32> {
        match v {
            Value::U32(n) => Some(*n),
            Value::Value(v) => number(v),
            _ => None,
        }
    }
    let bus = zbus::blocking::Connection::session()?;
    let portal = zbus::blocking::Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings")?;
    // Before the first read, so no change falls between the two.
    let changes = portal.receive_signal("SettingChanged")?;
    let now: OwnedValue = portal.call("Read", &(NS, KEY))?;
    number(&now).map(&set);
    for m in changes {
        let body = m.body();
        let (ns, key, v): (String, String, Value) = body.deserialize()?;
        if ns == NS && key == KEY {
            number(&v).map(&set);
        }
    }
    Ok(())
}
