//! Pictures, folders, links and notifications: what the app asks of the rest of the phone.

use super::Obj;
use objc2::{class, define_class, msg_send, rc::Retained, runtime::{AnyObject, Bool, NSObject}, ClassType};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use std::{ffi::c_void, path::{Path, PathBuf}, sync::{mpsc, Mutex, Once}};

#[link(name = "UserNotifications", kind = "framework")]
extern "C" {
    fn UIImageJPEGRepresentation(image: *const AnyObject, quality: CGFloat) -> *mut AnyObject;
    fn UIGraphicsBeginImageContextWithOptions(size: CGSize, opaque: Bool, scale: CGFloat);
    fn UIGraphicsGetImageFromCurrentImageContext() -> *mut AnyObject;
    fn UIGraphicsEndImageContext();
}

fn on_main(f: impl Fn() + 'static) {
    unsafe {
        let main: Obj = msg_send![class!(NSOperationQueue), mainQueue];
        let _: () = msg_send![&*main, addOperationWithBlock: &*block2::RcBlock::new(f)];
    }
}

/// Who waits for the picture being picked.
static PICKED: Mutex<Option<mpsc::Sender<Vec<u8>>>> = Mutex::new(None);

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SerafinPicker"]
    struct Picker;

    impl Picker {
        #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
        fn picked(&self, picker: &AnyObject, info: &AnyObject) {
            let to = PICKED.lock().unwrap().take();
            unsafe {
                let image: Option<Obj> = msg_send![info, objectForKey: &*NSString::from_str("UIImagePickerControllerOriginalImage")];
                if let (Some(to), Some(bytes)) = (to, image.and_then(|i| jpeg(&i))) {
                    let _ = to.send(bytes);
                }
                close(picker);
            }
        }

        #[unsafe(method(imagePickerControllerDidCancel:))]
        fn cancelled(&self, picker: &AnyObject) {
            // Dropping the sender ends the wait.
            PICKED.lock().unwrap().take();
            unsafe { close(picker) }
        }
    }
);

unsafe fn close(picker: &AnyObject) {
    let none: Option<&block2::Block<dyn Fn()>> = None;
    let _: () = msg_send![picker, dismissViewControllerAnimated: Bool::YES, completion: none];
}

/// `image` as a JPEG at most 1200 pixels a side. Drawn anew, because photos are stored lying on their side with a note of
/// which way is up, which the app's own decoder doesn't read.
unsafe fn jpeg(image: &AnyObject) -> Option<Vec<u8>> {
    let size: CGSize = msg_send![image, size];
    let scale: CGFloat = msg_send![image, scale];
    let (w, h) = (size.width * scale, size.height * scale);
    let k = (1200. / w.max(h).max(1.)).min(1.);
    let size = CGSize { width: (w * k).round().max(1.), height: (h * k).round().max(1.) };
    UIGraphicsBeginImageContextWithOptions(size, Bool::YES, 1.);
    let _: () = msg_send![image, drawInRect: CGRect { origin: CGPoint { x: 0., y: 0. }, size }];
    let drawn = Retained::retain(UIGraphicsGetImageFromCurrentImageContext());
    UIGraphicsEndImageContext();
    let data = Retained::retain(UIImageJPEGRepresentation(&*drawn?, 0.9))?;
    let (bytes, n): (*const c_void, usize) = (msg_send![&*data, bytes], msg_send![&*data, length]);
    (!bytes.is_null()).then(|| std::slice::from_raw_parts(bytes.cast::<u8>(), n).to_vec())
}

unsafe fn show_picker() -> Option<()> {
    let app: Obj = msg_send![class!(UIApplication), sharedApplication];
    let window: Option<Obj> = msg_send![&*app, keyWindow];
    let root: Option<Obj> = msg_send![&*window?, rootViewController];
    let picker: Obj = msg_send![class!(UIImagePickerController), new];
    // The picker holds its delegate weakly; this one is for good.
    thread_local!(static PICKER: Retained<Picker> = unsafe { msg_send![Picker::class(), new] });
    PICKER.with(|d| {
        let _: () = unsafe { msg_send![&*picker, setDelegate: &**d] };
    });
    // Full screen: a sheet can be swiped away without the delegate hearing of it.
    let _: () = msg_send![&*picker, setModalPresentationStyle: 0isize];
    let none: Option<&block2::Block<dyn Fn()>> = None;
    let _: () = msg_send![&*root?, presentViewController: &*picker, animated: Bool::YES, completion: none];
    Some(())
}

/// The system's photo picker, which needs no permission. Waits for the answer, so never call it on the UI thread.
pub fn pick_image() -> Option<PathBuf> {
    let main: Bool = unsafe { msg_send![class!(NSThread), isMainThread] };
    if main.as_bool() {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    *PICKED.lock().unwrap() = Some(tx);
    on_main(|| {
        if unsafe { show_picker() }.is_none() {
            PICKED.lock().unwrap().take();
        }
    });
    let bytes = rx.recv().ok()?;
    let file = crate::backend::data_dir().join("cache").join("picked.jpg");
    std::fs::create_dir_all(file.parent()?).ok()?;
    std::fs::write(&file, bytes).ok()?;
    Some(file)
}

/// Whether the system is in dark mode. UI thread.
pub fn night() -> Option<bool> {
    unsafe {
        let screen: Obj = msg_send![class!(UIScreen), mainScreen];
        let traits: Obj = msg_send![&*screen, traitCollection];
        let style: isize = msg_send![&*traits, userInterfaceStyle];
        match style {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }
}

pub fn documents() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Documents")
}

/// The folder for the user's own songs, which the Files app shows under Serafin.
pub fn music_folder() -> Option<PathBuf> {
    let dir = documents().join("Music");
    std::fs::create_dir_all(&dir).ok().map(|()| dir)
}

/// The address that opens Serafin's folder in the Files app.
pub fn documents_url() -> String {
    format!("shareddocuments://{}", documents().display())
}

/// UI thread.
pub fn open_url(url: &str) {
    unsafe {
        let to: Option<Obj> = msg_send![class!(NSURL), URLWithString: &*NSString::from_str(url)];
        let Some(to) = to else { return eprintln!("ios: not an address: {url}") };
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let none: Obj = msg_send![class!(NSDictionary), dictionary];
        let done = block2::RcBlock::new(|_: Bool| {});
        let _: () = msg_send![&*app, openURL: &*to, options: &*none, completionHandler: &*done];
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SerafinDelegate"]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(application:openURL:options:))]
        fn open(&self, _app: &AnyObject, url: &AnyObject, _options: &AnyObject) -> Bool {
            let link: Option<Retained<NSString>> = unsafe { msg_send![url, absoluteString] };
            let Some(link) = link.map(|l| l.to_string()).filter(|l| l.starts_with("serafin://discord")) else { return Bool::NO };
            crate::discord_phone::set_link(link);
            super::wake_ui();
            Bool::YES
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _app: &AnyObject) {
            crate::discord_phone::clear_now();
        }
    }
);

/// Takes the links iOS hands the app. winit leaves the app without a delegate, for exactly this. UI thread.
// ponytail: set after launch, so a link that launches the app is missed; a Discord sign-in doesn't outlive the app anyway.
pub fn watch_links() {
    unsafe {
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let delegate: Retained<Delegate> = msg_send![Delegate::class(), new];
        let _: () = msg_send![&*app, setDelegate: &*delegate];
        // Held weakly by the application.
        std::mem::forget(delegate);
    }
}

/// iOS may give the app's folder another path when the app is updated. The old and new name in it, once, when that happened.
pub fn moved_home(data: &Path) -> Option<(String, String)> {
    let now = PathBuf::from(std::env::var_os("HOME")?).file_name()?.to_str()?.to_owned();
    let note = data.join("home.txt");
    let was = std::fs::read_to_string(&note).ok();
    if was.as_deref() != Some(&now) {
        let _ = std::fs::create_dir_all(data).and_then(|()| std::fs::write(&note, &now));
    }
    was.filter(|w| w.len() > 8 && *w != now).map(|w| (w, now))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SerafinNotices"]
    struct Notices;

    impl Notices {
        /// Without this iOS keeps quiet about them while the app is open; whether to send one then is the app's setting.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(&self, _centre: &AnyObject, _notice: &AnyObject, done: &block2::Block<dyn Fn(usize)>) {
            // Banner, list and sound.
            done.call((1 << 4 | 1 << 3 | 1 << 1,));
        }
    }
);

/// Asks once whether notifications are welcome; iOS remembers the answer.
pub fn ask_to_notify() {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        on_main(|| unsafe {
            let centre: Obj = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
            let notices: Retained<Notices> = msg_send![Notices::class(), new];
            let _: () = msg_send![&*centre, setDelegate: &*notices];
            // Held weakly by the centre.
            std::mem::forget(notices);
            let done = block2::RcBlock::new(|_: Bool, _: *mut AnyObject| {});
            // Sounds and alerts.
            let _: () = msg_send![&*centre, requestAuthorizationWithOptions: 1usize << 1 | 1 << 2, completionHandler: &*done];
        })
    });
}

pub fn notify(title: &str, body: &str, sound: bool) {
    ask_to_notify();
    let (title, body) = (title.to_owned(), body.to_owned());
    on_main(move || unsafe {
        let what: Obj = msg_send![class!(UNMutableNotificationContent), new];
        let _: () = msg_send![&*what, setTitle: &*NSString::from_str(&title)];
        let _: () = msg_send![&*what, setBody: &*NSString::from_str(&body)];
        if sound {
            let s: Obj = msg_send![class!(UNNotificationSound), defaultSound];
            let _: () = msg_send![&*what, setSound: &*s];
        }
        let id: Obj = msg_send![class!(NSUUID), UUID];
        let id: Retained<NSString> = msg_send![&*id, UUIDString];
        let request: Obj = msg_send![class!(UNNotificationRequest), requestWithIdentifier: &*id, content: &*what, trigger: None::<&AnyObject>];
        let centre: Obj = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
        let none: Option<&block2::Block<dyn Fn(*mut AnyObject)>> = None;
        let _: () = msg_send![&*centre, addNotificationRequest: &*request, withCompletionHandler: none];
    });
}

/// "iPhone" or "iPad": iOS keeps the name the user gave it to itself.
pub fn device() -> String {
    unsafe {
        let d: Obj = msg_send![class!(UIDevice), currentDevice];
        let model: Retained<NSString> = msg_send![&*d, model];
        model.to_string()
    }
}
