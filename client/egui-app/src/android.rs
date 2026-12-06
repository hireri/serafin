//! Android entry point. The desktop loop in `run` (tray, mini window, window recreation) has no meaning here:
//! the activity owns the one window and Android kills the process when it is done with it.

use android_activity::AndroidApp;
use crate::media::Cmd;
use std::{cell::RefCell, rc::Rc, sync::{atomic::{AtomicU64, Ordering}, Mutex, OnceLock}, time::{Duration, Instant}};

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
        let (app, ctx) = (shared.clone(), cc.egui_ctx.clone());
        start_background_tick(Duration::from_millis(250), move || {
            if frames_stopped() {
                if let Some(a) = app.borrow_mut().as_mut() {
                    a.headless(&ctx);
                }
            }
        });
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

static START: OnceLock<Instant> = OnceLock::new();
static LAST_FRAME_MS: AtomicU64 = AtomicU64::new(0);

/// Called from every drawn frame; the background tick uses it to tell whether the UI is running.
pub fn frame() {
    LAST_FRAME_MS.store(START.get_or_init(Instant::now).elapsed().as_millis() as u64, Ordering::Relaxed);
}

/// True when no frame was drawn recently (the activity is stopped and eframe has no window to draw in).
pub fn frames_stopped() -> bool {
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    now.saturating_sub(LAST_FRAME_MS.load(Ordering::Relaxed)) > 400
}

#[link(name = "android")]
extern "C" {
    fn ALooper_forThread() -> *mut std::ffi::c_void;
    fn ALooper_addFd(looper: *mut std::ffi::c_void, fd: i32, ident: i32, events: i32, callback: extern "C" fn(i32, i32, *mut std::ffi::c_void) -> i32, data: *mut std::ffi::c_void) -> i32;
}

extern "C" fn on_timer(fd: i32, _events: i32, data: *mut std::ffi::c_void) -> i32 {
    let mut expirations = 0u64;
    unsafe { libc::read(fd, (&mut expirations as *mut u64).cast(), 8) };
    let tick = unsafe { &mut *(data as *mut Box<dyn FnMut()>) };
    tick();
    1 // keep the source
}

/// Runs `tick` on this thread's looper every `every`. eframe draws nothing while the activity is stopped, so without this the
/// player would not see media-session commands or advance its queue until the app is reopened. Must be called on the thread
/// that runs the event loop; winit's poll dispatches looper callbacks itself.
pub fn start_background_tick(every: Duration, tick: impl FnMut() + 'static) {
    unsafe {
        let fd = libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC);
        let ts = libc::timespec { tv_sec: every.as_secs() as _, tv_nsec: every.subsec_nanos() as _ };
        let spec = libc::itimerspec { it_interval: ts, it_value: ts };
        if fd < 0 || libc::timerfd_settime(fd, 0, &spec, std::ptr::null_mut()) != 0 {
            return;
        }
        let boxed: Box<Box<dyn FnMut()>> = Box::new(Box::new(tick));
        ALooper_addFd(ALooper_forThread(), fd, -2 /* ALOOPER_POLL_CALLBACK */, 1 /* ALOOPER_EVENT_INPUT */, on_timer, Box::into_raw(boxed).cast());
    }
}

fn call_activity_int(name: &str, sig: &str, args: &[jni::objects::JValue]) -> Option<i32> {
    let app = APP.get()?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()).ok()? };
    let mut env = vm.attach_current_thread().ok()?;
    let act = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    env.call_method(&act, name, sig, args).ok()?.i().ok()
}

/// Blocking: shows the service's sign-in page (LoginActivity) and waits for it to finish. The page posts the credentials to the daemon itself.
pub fn sign_in(service: &str, url: &str, token: &str) -> Result<(), String> {
    use jni::objects::JValue;
    let app = APP.get().ok_or("no activity")?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()).map_err(|e| e.to_string())? };
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let args: Vec<_> = [service, url, token].iter().filter_map(|t| env.new_string(t).ok()).collect();
    if args.len() != 3 {
        return Err("could not start sign-in".into());
    }
    call_activity("startLogin", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&args[0]), JValue::Object(&args[1]), JValue::Object(&args[2])]);
    std::thread::sleep(Duration::from_millis(500)); // let the activity reset the state before the first poll
    for _ in 0..(20 * 60 * 3) {
        match call_activity_int("loginState", "()I", &[]) {
            Some(1) => return Ok(()),
            Some(2) => return Err("sign-in cancelled".into()),
            _ => std::thread::sleep(Duration::from_millis(333)),
        }
    }
    Err("sign-in timed out".into())
}

pub fn open_url(url: &str) {
    use jni::objects::JValue;
    let Some(app) = APP.get() else { return };
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread() else { return };
    if let Ok(s) = env.new_string(url) {
        call_activity("openUrl", "(Ljava/lang/String;)V", &[JValue::Object(&s)]);
    }
}


/// 0 running, 1 done, 2 closed without finishing.
pub fn login_state() -> i32 {
    call_activity_int("loginState", "()I", &[]).unwrap_or(0)
}

/// Shows `url` in the sign-in page (Spotify's authorize link).
pub fn open_login_page(url: &str) {
    use jni::objects::JValue;
    let Some(app) = APP.get() else { return };
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let args: Vec<_> = ["spotify", url, ""].iter().filter_map(|t| env.new_string(t).ok()).collect();
    if args.len() == 3 {
        call_activity("startLogin", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&args[0]), JValue::Object(&args[1]), JValue::Object(&args[2])]);
    }
}

pub fn finish_login(ok: bool) {
    call_activity("finishLogin", "(Z)V", &[jni::objects::JValue::Bool(ok as u8)]);
}

pub fn notify(title: &str, body: &str) {
    post("notify", title, body);
}

/// Without sound or a popup.
pub fn notify_quiet(title: &str, body: &str) {
    post("notifyQuiet", title, body);
}

fn post(method: &str, title: &str, body: &str) {
    use jni::objects::JValue;
    let Some(app) = APP.get() else { return };
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let s: Vec<_> = [title, body].iter().filter_map(|t| env.new_string(t).ok()).collect();
    if s.len() == 2 {
        call_activity(method, "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&s[0]), JValue::Object(&s[1])]);
    }
}

/// Blocks on the system picker (the activity runs on its own thread, so the UI thread may wait); `kind` is "folder" or "image".
pub fn pick(kind: &str) -> Option<std::path::PathBuf> {
    let app = APP.get()?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()).ok()? };
    let mut env = vm.attach_current_thread().ok()?;
    let act = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    let k = env.new_string(kind).ok()?;
    let r = env.call_method(&act, "pickPath", "(Ljava/lang/String;)Ljava/lang/String;", &[jni::objects::JValue::Object(&k)]).ok()?.l().ok()?;
    let path: String = env.get_string(&r.into()).ok()?.into();
    (!path.is_empty()).then(|| path.into())
}

pub fn save_image(name: &str, bytes: &[u8]) -> bool {
    let Some(app) = APP.get() else { return false };
    let go = || -> jni::errors::Result<bool> {
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast())? };
        let mut env = vm.attach_current_thread()?;
        let act = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
        let (n, b) = (env.new_string(name)?, env.byte_array_from_slice(bytes)?);
        env.call_method(&act, "saveImage", "(Ljava/lang/String;[B)Z", &[jni::objects::JValue::Object(&n), jni::objects::JValue::Object(&b)])?.z()
    };
    go().unwrap_or(false)
}

pub fn video_open(id: i32, url: &str, token: &str) {
    use jni::objects::JValue;
    let Some(app) = APP.get() else { return };
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let s: Vec<_> = [url, token].iter().filter_map(|t| env.new_string(t).ok()).collect();
    if s.len() == 2 {
        call_activity("videoOpen", "(ILjava/lang/String;Ljava/lang/String;)V", &[JValue::Int(id), JValue::Object(&s[0]), JValue::Object(&s[1])]);
    }
}

pub fn video_close(id: i32) {
    call_activity("videoClose", "(I)V", &[jni::objects::JValue::Int(id)]);
}
