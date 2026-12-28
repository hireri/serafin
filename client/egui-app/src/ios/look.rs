//! The system's own glass and accessibility settings, which the app can read but not change.

use objc2::{class, msg_send, rc::Retained, runtime::{AnyObject, Bool}};
use objc2_foundation::NSString;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static STILL: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn UIAccessibilityIsReduceMotionEnabled() -> Bool;
    fn UIAccessibilityIsReduceTransparencyEnabled() -> Bool;
    fn UIAccessibilityDarkerSystemColorsEnabled() -> Bool;
}

/// Reduce Motion is on.
pub fn system_still() -> bool {
    STILL.load(Relaxed)
}

pub fn follow_system_look() {
    // iOS 27's Clear to Tinted slider. Apple has no API for it, only this preference; without it the glass stays as designed.
    let tint = unsafe {
        let prefs: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let key = NSString::from_str("UIViewGlassTintAmount");
        let set: Option<Retained<AnyObject>> = msg_send![&*prefs, objectForKey: &*key];
        if set.is_some() { msg_send![&*prefs, floatForKey: &*key] } else { 0.5f32 }
    };
    unsafe {
        STILL.store(UIAccessibilityIsReduceMotionEnabled().as_bool(), Relaxed);
        crate::glass::set_look(tint, 1., 1., UIAccessibilityIsReduceTransparencyEnabled().as_bool(), UIAccessibilityDarkerSystemColorsEnabled().as_bool());
    }
}
