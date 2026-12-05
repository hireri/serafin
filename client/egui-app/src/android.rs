//! Android entry point. The desktop loop in `run` (tray, mini window, window recreation) has no meaning here:
//! the activity owns the one window and Android kills the process when it is done with it.

use android_activity::AndroidApp;
use crate::media::Cmd;
use std::{cell::RefCell, rc::Rc, sync::{Mutex, OnceLock}};

static APP: OnceLock<AndroidApp> = OnceLock::new();

/// stdout/stderr go nowhere on Android; pipe them into logcat so the existing `eprintln!`s are readable.
fn forward_stdio_to_logcat() {
    use std::ffi::CString;
    use std::io::{BufRead, BufReader};
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
    }
    let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    std::thread::spawn(move || {
        let tag = CString::new("serafin").unwrap();
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Ok(msg) = CString::new(line) {
                unsafe { ndk_log(&tag, &msg) };
            }
        }
    });
}

unsafe fn ndk_log(tag: &std::ffi::CStr, msg: &std::ffi::CStr) {
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
    }
    __android_log_write(4, tag.as_ptr(), msg.as_ptr());
}

/// System bar / cutout insets (stable ones: the keyboard is left out, since resizing the layout under a focused field closes the keyboard) in physical pixels as (left, top, right, bottom). The window is drawn edge to edge,
/// so without them the titlebar sits under the status bar and swallows its taps.
pub fn insets_px() -> [f32; 4] {
    use jni::objects::JObject;
    let Some(app) = APP.get() else { return [0.; 4] };
    let get = || -> jni::errors::Result<[f32; 4]> {
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast())? };
        let mut env = vm.attach_current_thread()?;
        let act = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let window = env.call_method(&act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let wi = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if wi.is_null() {
            return Ok([0.; 4]);
        }
        let mut side = |name: &str| -> jni::errors::Result<f32> { Ok(env.call_method(&wi, name, "()I", &[])?.i()? as f32) };
        Ok([side("getStableInsetLeft")?, side("getStableInsetTop")?, side("getStableInsetRight")?, side("getStableInsetBottom")?])
    };
    get().unwrap_or([0.; 4])
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    let _ = APP.set(app.clone());
    forward_stdio_to_logcat();
    // The data-dir code resolves paths from $HOME / XDG vars, which Android does not set.
    if let Some(dir) = app.internal_data_path() {
        std::env::set_var("HOME", &dir);
        std::env::set_var("XDG_DATA_HOME", dir.join("data"));
        std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
        std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
    }
    let opts = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let shared: crate::Shared = Rc::new(RefCell::new(None));
    let r = eframe::run_native("Serafin", opts, Box::new(move |cc| {
        *shared.borrow_mut() = Some(crate::app::App::new(cc));
        crate::toast::init(&cc.egui_ctx);
        Ok(Box::new(crate::Carry(shared.clone())))
    }));
    if let Err(e) = r {
        eprintln!("eframe exited: {e}");
    }
}

static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);

pub fn set_wake(f: impl Fn() + Send + Sync + 'static) {
    *WAKE.lock().unwrap() = Some(Box::new(f));
}

pub fn take_cmds() -> Vec<Cmd> {
    std::mem::take(&mut *CMDS.lock().unwrap())
}

/// Media-session buttons (notification, lock screen, headset) arrive here from Kotlin's `Playback.nativeCommand`.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeCommand(_env: jni::JNIEnv, _class: jni::objects::JClass, code: jni::sys::jint, arg: jni::sys::jfloat) {
    let cmd = match code {
        0 => Cmd::Play,
        1 => Cmd::Pause,
        2 => Cmd::Toggle,
        3 => Cmd::Next,
        4 => Cmd::Prev,
        5 => Cmd::Seek(arg),
        _ => return,
    };
    CMDS.lock().unwrap().push(cmd);
    if let Some(w) = WAKE.lock().unwrap().as_ref() {
        w();
    }
}

/// Calls a method on the activity. The activity is used instead of looking up an app class because a thread
/// attached from native code only sees the system class loader.
fn call_activity(name: &str, sig: &str, args: &[jni::objects::JValue]) {
    let Some(app) = APP.get() else { return };
    let run = || -> jni::errors::Result<()> {
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast())? };
        let mut env = vm.attach_current_thread()?;
        let act = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
        env.call_method(&act, name, sig, args)?;
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("android: {name} failed: {e}");
    }
}

pub fn set_metadata(title: &str, artist: &str, album: &str, cover: &str, duration_ms: i64) {
    use jni::objects::JValue;
    let Some(app) = APP.get() else { return };
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let s: Vec<_> = [title, artist, album, cover].iter().filter_map(|t| env.new_string(t).ok()).collect();
    if s.len() == 4 {
        call_activity("setMetadata", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V", &[JValue::Object(&s[0]), JValue::Object(&s[1]), JValue::Object(&s[2]), JValue::Object(&s[3]), JValue::Long(duration_ms)]);
    }
}

/// `state`: 0 stopped, 1 paused, 2 playing.
pub fn set_playback(state: i32, pos_ms: i64) {
    use jni::objects::JValue;
    call_activity("setPlayback", "(IJ)V", &[JValue::Int(state), JValue::Long(pos_ms)]);
}
