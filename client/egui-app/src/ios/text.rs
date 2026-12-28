//! The system text field behind `phone::ime`: invisible, laid over the focused egui field. It owns the keyboard and, being a
//! real `UITextField`, shows iOS's own press-and-hold menu with Paste and AutoFill.

use super::Obj;
use crate::phone::ime::{ACTION, INCOMING};
use objc2::{class, define_class, msg_send, rc::Retained, runtime::{AnyObject, Bool, NSObject}, ClassType};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use std::{cell::{Cell, RefCell}, sync::atomic::Ordering::Relaxed};

thread_local! {
    static FIELD: RefCell<Option<(Obj, Retained<Watcher>)>> = const { RefCell::new(None) };
    /// The text is being set from here: it must not come back as typed.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SerafinTextWatcher"]
    struct Watcher;

    impl Watcher {
        #[unsafe(method(changed:))]
        fn changed(&self, field: &AnyObject) {
            unsafe { report(field) }
        }

        #[unsafe(method(textFieldDidChangeSelection:))]
        fn selected(&self, field: &AnyObject) {
            unsafe { report(field) }
        }

        #[unsafe(method(textFieldShouldReturn:))]
        fn returned(&self, _field: &AnyObject) -> Bool {
            ACTION.store(3, Relaxed);
            super::wake_ui();
            Bool::NO
        }
    }
);

/// UTF-16 offsets, as on Android.
unsafe fn report(field: &AnyObject) {
    if QUIET.get() {
        return;
    }
    let text: Option<Retained<NSString>> = msg_send![field, text];
    let range: Option<Obj> = msg_send![field, selectedTextRange];
    let begin: Obj = msg_send![field, beginningOfDocument];
    let (mut start, mut end) = (0isize, 0isize);
    if let Some(r) = range {
        let from: Obj = msg_send![&*r, start];
        let to: Obj = msg_send![&*r, end];
        start = msg_send![field, offsetFromPosition: &*begin, toPosition: &*from];
        end = msg_send![field, offsetFromPosition: &*begin, toPosition: &*to];
    }
    *INCOMING.lock().unwrap() = Some((text.map(|t| t.to_string()).unwrap_or_default(), start as i32, end as i32));
    super::wake_ui();
}

unsafe fn make() -> Option<(Obj, Retained<Watcher>)> {
    let field: *mut AnyObject = msg_send![class!(UITextField), alloc];
    let field: *mut AnyObject = msg_send![field, initWithFrame: CGRect { origin: CGPoint { x: 0., y: 0. }, size: CGSize { width: 1., height: 1. } }];
    let field: Obj = Retained::from_raw(field)?;
    let watcher: Retained<Watcher> = msg_send![Watcher::class(), new];
    // egui draws the text and caret; iOS keeps the keyboard and the menu.
    let clear: Obj = msg_send![class!(UIColor), clearColor];
    let _: () = msg_send![&*field, setTextColor: &*clear];
    let _: () = msg_send![&*field, setTintColor: &*clear];
    // UIReturnKeySearch.
    let _: () = msg_send![&*field, setReturnKeyType: 6isize];
    let _: () = msg_send![&*field, setDelegate: &*watcher];
    // UIControlEventEditingChanged.
    let _: () = msg_send![&*field, addTarget: &*watcher, action: objc2::sel!(changed:), forControlEvents: 1usize << 17];
    let app: Obj = msg_send![class!(UIApplication), sharedApplication];
    let window: Option<Obj> = msg_send![&*app, keyWindow];
    let _: () = msg_send![&*window?, addSubview: &*field];
    Some((field, watcher))
}

pub(super) fn open() -> bool {
    FIELD.with_borrow(|f| f.is_some())
}

pub fn ime_open(text: &str, start: i32, end: i32) {
    if !open() {
        let made = unsafe { make() };
        FIELD.set(made);
    }
    ime_set(text, start, end);
    FIELD.with_borrow(|f| {
        if let Some((field, _)) = f {
            let _: Bool = unsafe { msg_send![&**field, becomeFirstResponder] };
        }
    });
}

pub fn ime_set(text: &str, start: i32, end: i32) {
    FIELD.with_borrow(|f| {
        let Some((field, _)) = f else { return };
        QUIET.set(true);
        unsafe {
            let _: () = msg_send![&**field, setText: &*NSString::from_str(text)];
            let begin: Obj = msg_send![&**field, beginningOfDocument];
            let from: Option<Obj> = msg_send![&**field, positionFromPosition: &*begin, offset: start as isize];
            let to: Option<Obj> = msg_send![&**field, positionFromPosition: &*begin, offset: end as isize];
            if let (Some(from), Some(to)) = (from, to) {
                let range: Option<Obj> = msg_send![&**field, textRangeFromPosition: &*from, toPosition: &*to];
                if let Some(range) = range {
                    let _: () = msg_send![&**field, setSelectedTextRange: &*range];
                }
            }
        }
        QUIET.set(false);
    });
}

/// `at` is x, y, width and height in pixels.
pub fn ime_place(at: [i32; 4]) {
    FIELD.with_borrow(|f| {
        let Some((field, _)) = f else { return };
        unsafe {
            let screen: Obj = msg_send![class!(UIScreen), mainScreen];
            let scale: CGFloat = msg_send![&*screen, scale];
            let [x, y, w, h] = at.map(|v| v as CGFloat / scale);
            let _: () = msg_send![&**field, setFrame: CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }];
        }
    });
}

/// The field takes its own touches here, so iOS opens the menu without help.
pub fn ime_menu() {}

pub fn ime_close() {
    if let Some((field, _watcher)) = FIELD.take() {
        unsafe {
            let _: Bool = msg_send![&*field, resignFirstResponder];
            let _: () = msg_send![&*field, removeFromSuperview];
        }
    }
}
