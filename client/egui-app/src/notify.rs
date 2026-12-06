//! Desktop notifications, sent from a thread so a slow notification service never stalls the UI.

pub fn send(title: &str, body: &str) {
    #[cfg(target_os = "android")]
    return crate::android::notify(title, body);
    #[cfg(not(target_os = "android"))]
    send_desktop(title, body);
}

#[cfg(not(target_os = "android"))]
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
    #[cfg(not(target_os = "android"))]
    {
        let (title, body) = (title.to_owned(), body.to_owned());
        std::thread::spawn(move || {
            use notify_rust::{Hint, Notification, Urgency};
            if let Err(e) = Notification::new().appname("Serafin").summary(&title).body(&body).urgency(Urgency::Low).hint(Hint::SuppressSound(true)).show() {
                eprintln!("notify: {e}");
            }
        });
    }
}
