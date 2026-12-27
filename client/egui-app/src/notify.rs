//! Desktop notifications, sent from a thread so a slow notification service never stalls the UI.

pub fn send(title: &str, body: &str) {
    #[cfg(target_os = "android")]
    return crate::android::notify(title, body);
    #[cfg(target_os = "ios")]
    return crate::ios::notify(title, body, true);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    send_desktop(title, body);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn send_desktop(title: &str, body: &str) {
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        if let Err(e) = notify_rust::Notification::new().appname("Serafin").summary(&title).body(&body).show() {
            eprintln!("notify: {e}");
        }
    });
}

/// Like `send`, but low urgency and without a sound where the desktop supports it; for things that can wait.
pub fn send_quiet(title: &str, body: &str) {
    #[cfg(target_os = "android")]
    return crate::android::notify_quiet(title, body);
    #[cfg(target_os = "ios")]
    return crate::ios::notify(title, body, false);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let (title, body) = (title.to_owned(), body.to_owned());
        std::thread::spawn(move || {
            use notify_rust::{Notification, Urgency};
            #[allow(unused_mut)] // only the XDG backend below has a `hint` to call
            let mut n = Notification::new();
            n.appname("Serafin").summary(&title).body(&body).urgency(Urgency::Low);
            // Hints are XDG-only in notify-rust; a WinRT toast has no quiet switch.
            #[cfg(all(unix, not(target_os = "macos")))]
            n.hint(notify_rust::Hint::SuppressSound(true));
            if let Err(e) = n.show() {
                eprintln!("notify: {e}");
            }
        });
    }
}
