//! Native text input on phones. A focused egui text field is mirrored into an unseen system field laid over it (`ImeView` on
//! Android, a `UITextField` on iOS), so the keyboard and the press-and-hold menu (Paste, AutoFill) are the system's own.
//! Edits come back as (text, selection) and are written into the field's `String` and cursor.
//! Off phones every function here does nothing.

use eframe::egui::{Context, Response};
/// iOS's system field (`ios/text.rs`) reports here, as Android's does over JNI.
#[cfg(target_os = "ios")]
pub(crate) use imp::{ACTION, INCOMING};

/// Call right after showing a `TextEdit` for `text`. True when the keyboard changed the text this frame (`te.changed()` does not
/// see that, since it happens after the field was laid out).
pub fn bind(ctx: &Context, te: &Response, text: &mut String) -> bool {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    return imp::bind(ctx, te, text);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (ctx, te, text);
        false
    }
}

/// Call at the start of each frame: turns the keyboard's action key into Enter and its back dismissal into losing focus.
pub fn pump(ctx: &Context) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    imp::pump(ctx);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _ = ctx;
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod imp {
    use super::*;
    use eframe::egui::{self, text::{CCursor, CCursorRange}, text_edit::TextEditState, Id};
    use std::sync::{atomic::{AtomicBool, AtomicI32, Ordering}, Mutex};

    const NONE: i32 = i32::MIN;
    pub(crate) static INCOMING: Mutex<Option<(String, i32, i32)>> = Mutex::new(None);
    pub(crate) static ACTION: AtomicI32 = AtomicI32::new(NONE);
    /// The keyboard has been seen on screen for the field that has focus now.
    static SHOWN: AtomicBool = AtomicBool::new(false);

    #[derive(Default)]
    struct Sync {
        field: Option<Id>,
        /// What the keyboard's field was last known to hold.
        sent: (String, i32, i32),
        /// Where the system field was last put, in pixels.
        at: [i32; 4],
        /// A long press is waiting for the system field to take over before it can open the menu.
        menu: bool,
    }
    static SYNC: Mutex<Option<Sync>> = Mutex::new(None);

    #[cfg(target_os = "android")]
    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_Ime_nativeState(mut env: jni::JNIEnv, _class: jni::objects::JClass, text: jni::objects::JString, start: jni::sys::jint, end: jni::sys::jint) {
        if let Ok(t) = env.get_string(&text) {
            *INCOMING.lock().unwrap() = Some((t.into(), start, end));
            crate::host::wake_ui();
        }
    }

    #[cfg(target_os = "android")]
    #[no_mangle]
    pub extern "system" fn Java_fish_aveline_serafin_Ime_nativeAction(_env: jni::JNIEnv, _class: jni::objects::JClass, code: jni::sys::jint) {
        ACTION.store(code, Ordering::Relaxed);
        crate::host::wake_ui();
    }

    fn utf16_of(text: &str, chars: usize) -> i32 {
        text.chars().take(chars).map(char::len_utf16).sum::<usize>() as i32
    }

    fn chars_of(text: &str, utf16: i32) -> usize {
        let (mut units, mut n) = (0i32, 0);
        for c in text.chars() {
            if units >= utf16 {
                break;
            }
            units += c.len_utf16() as i32;
            n += 1;
        }
        n
    }

    fn drop_focus(ctx: &Context) {
        ctx.memory_mut(|m| {
            if let Some(f) = m.focused() {
                m.surrender_focus(f);
            }
        });
    }

    pub fn pump(ctx: &Context) {
        // A field that left the screen never says it lost focus, and its system field would keep the keyboard up.
        if ctx.memory(|m| m.focused()).is_none() && SYNC.lock().unwrap().as_mut().and_then(|s| s.field.take()).is_some() {
            SHOWN.store(false, Ordering::Relaxed);
            crate::host::ime_close();
        }
        // The keyboard was lowered some other way (the back gesture is handled by the keyboard itself, which tells the app
        // nothing): the field must let go too, or tapping it again would find it already focused and never bring the keyboard up.
        if SYNC.lock().unwrap().as_ref().is_some_and(|s| s.field.is_some()) {
            if crate::host::ime_px() > 0. {
                SHOWN.store(true, Ordering::Relaxed);
            } else if SHOWN.swap(false, Ordering::Relaxed) {
                drop_focus(ctx);
            }
        }
        let code = ACTION.swap(NONE, Ordering::Relaxed);
        if code == NONE {
            return;
        }
        if code == -1 {
            // Back dismissed the keyboard: the field must not stay focused with no keyboard to type on.
            drop_focus(ctx);
        } else {
            let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: Some(egui::Key::Enter), pressed, repeat: false, modifiers: Default::default() };
            ctx.input_mut(|i| i.events.extend([key(true), key(false)]));
        }
        ctx.request_repaint();
    }

    pub fn bind(ctx: &Context, te: &Response, text: &mut String) -> bool {
        let mut guard = SYNC.lock().unwrap();
        let st = guard.get_or_insert_with(Default::default);
        if crate::gfx::Hold::menu_hold(te) {
            te.request_focus();
            st.menu = true;
            ctx.request_repaint();
        }
        let r = te.rect * ctx.pixels_per_point();
        let at = [r.min.x, r.min.y, r.width(), r.height()].map(|v| v.round() as i32);
        if !te.has_focus() {
            if st.field == Some(te.id) {
                st.field = None;
                SHOWN.store(false, Ordering::Relaxed);
                // Focus gone to another field: that one takes the keyboard over, and closing it here would make it flinch
                // away, which `pump` reads as the user dismissing it.
                if ctx.memory(|m| m.focused()).is_none() {
                    crate::host::ime_close();
                }
            }
            return false;
        }
        let mut state = TextEditState::load(ctx, te.id).unwrap_or_default();
        let len = text.chars().count();
        let (a, b) = state.cursor.char_range().map_or((len, len), |r| (r.primary.index.0.min(len), r.secondary.index.0.min(len)));
        let (s, e) = (utf16_of(text, a.min(b)), utf16_of(text, a.max(b)));
        if st.field != Some(te.id) {
            st.field = Some(te.id);
            SHOWN.store(false, Ordering::Relaxed);
            INCOMING.lock().unwrap().take();
            st.sent = (text.clone(), s, e);
            st.at = at;
            crate::host::ime_open(text, s, e);
            crate::host::ime_place(at);
            return false;
        }
        if st.at != at {
            st.at = at;
            crate::host::ime_place(at);
        }
        if std::mem::take(&mut st.menu) {
            crate::host::ime_menu();
        }
        let incoming = INCOMING.lock().unwrap().take();
        if let Some((t, s2, e2)) = incoming.filter(|i| *i != st.sent) {
            let changed = t != *text;
            *text = t.clone();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(chars_of(&t, s2)), CCursor::new(chars_of(&t, e2)))));
            state.store(ctx, te.id);
            st.sent = (t, s2, e2);
            ctx.request_repaint();
            return changed;
        }
        if (text.as_str(), s, e) != (st.sent.0.as_str(), st.sent.1, st.sent.2) {
            st.sent = (text.clone(), s, e);
            crate::host::ime_set(text, s, e);
        }
        false
    }
}
