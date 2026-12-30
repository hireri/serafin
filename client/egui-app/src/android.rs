//! Android entry point. The desktop loop in `run` (tray, mini window, window recreation) has no meaning here:
//! the activity owns the one window and Android kills the process when it is done with it.

use android_activity::AndroidApp;
use crate::media::Cmd;
use eframe::egui;
use std::{cell::RefCell, rc::Rc, sync::{atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering}, Condvar, Mutex, Once, OnceLock}, time::{Duration, Instant}};

/// The current activity's glue; None while no activity exists, so JNI calls cannot reach a destroyed one.
static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);
/// The `JavaVM` and the `Application` object outlive every activity: playback metadata and notifications still go out after the task was swiped away.
static VM: AtomicUsize = AtomicUsize::new(0);
static HOST: OnceLock<jni::objects::GlobalRef> = OnceLock::new();
/// Counts activities. Android may create the next one before it destroys the last, whose `android_main` then has to make way.
static NEWEST: AtomicUsize = AtomicUsize::new(0);
/// Held by the `android_main` that owns the `App`.
static OWNER: Mutex<()> = Mutex::new(());
/// Set by `Playback.nativeDestroy` (Kotlin's `onDestroy`), for the newest activity only.
static DESTROYED: AtomicBool = AtomicBool::new(false);
/// Set by `Playback.nativeStop` (Kotlin's `onStop`) so prefs hit disk before a recents swipe can kill the process.
static SAVE_NOW: AtomicBool = AtomicBool::new(false);
/// Set by `Playback.nativeTrimMemory` (Kotlin's `onTrimMemory`) when the UI owns `App`.
static TRIM_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Set once the prefs are on disk, which `onDestroy` waits for before it lets Android kill the process.
static SAVED: AtomicBool = AtomicBool::new(false);
/// True while audio is playing; background loops sleep longer when paused so Android does not kill the process for idle wakeups.
static PLAYING: AtomicBool = AtomicBool::new(false);
/// Wakes `start_parked_tick` immediately when a media-session command arrives while no activity exists.
static PARKED_WAKE: OnceLock<(Mutex<()>, Condvar)> = OnceLock::new();

fn wake_parked() {
    if let Some((_, cv)) = PARKED_WAKE.get() {
        cv.notify_all();
    }
}

/// Runs `f` inside a JNI local frame on the current activity so local references do not accumulate on the permanently-attached thread.
fn with_activity<T>(f: impl FnOnce(&mut jni::JNIEnv, &jni::objects::JObject) -> jni::errors::Result<T>) -> jni::errors::Result<T> {
    let app = app().ok_or(jni::errors::Error::NullPtr("no activity"))?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast())? };
    let mut env = vm.attach_current_thread()?;
    let act = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    env.with_local_frame(16, |env| f(env, &act))
}

/// Like `with_activity`, on the `Application` object (which exists while no activity does).
fn with_host<T>(f: impl FnOnce(&mut jni::JNIEnv, &jni::objects::JObject) -> jni::errors::Result<T>) -> jni::errors::Result<T> {
    let host = HOST.get().ok_or(jni::errors::Error::NullPtr("no host"))?;
    let vm = unsafe { jni::JavaVM::from_raw(VM.load(Ordering::Relaxed) as *mut _)? };
    let mut env = vm.attach_current_thread()?;
    env.with_local_frame(16, |env| {
        let res = f(env, host.as_obj());
        if res.is_err() {
            let _ = env.exception_clear();
        }
        res
    })
}

fn app() -> Option<AndroidApp> {
    APP.lock().unwrap().clone()
}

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
/// so without them the titlebar sits under the status bar and swallows its taps. Cached briefly: it is called every frame.
pub fn insets_px() -> [f32; 4] {
    static C: Mutex<Option<(Instant, [f32; 4])>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if let Some((at, v)) = *c {
        if at.elapsed() < Duration::from_millis(500) {
            return v;
        }
    }
    let v = with_activity(|env, act| {
        let window = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let wi = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if wi.is_null() {
            return Ok([0.; 4]);
        }
        let mut side = |name: &str| -> jni::errors::Result<f32> { Ok(env.call_method(&wi, name, "()I", &[])?.i()? as f32) };
        Ok([side("getStableInsetLeft")?, side("getStableInsetTop")?, side("getStableInsetRight")?, side("getStableInsetBottom")?])
    }).unwrap_or([0.; 4]);
    *c = Some((Instant::now(), v));
    v
}

/// The display cutout (notch, camera hole) as the system reports it, in physical pixels as (left, top, right, bottom): how far into
/// each side of the window it reaches. Zero where there is none, and below Android 9, which has no API for it. Held for a moment: it changes
/// with the rotation.
pub fn cutout_px() -> [f32; 4] {
    static C: Mutex<Option<(Instant, [f32; 4])>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if let Some((at, v)) = *c {
        if at.elapsed() < Duration::from_millis(300) {
            return v;
        }
    }
    let v = with_activity(|env, act| {
        if env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()? < 28 {
            return Ok([0.; 4]);
        }
        let window = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let wi = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if wi.is_null() {
            return Ok([0.; 4]);
        }
        let cut = env.call_method(&wi, "getDisplayCutout", "()Landroid/view/DisplayCutout;", &[])?.l()?;
        if cut.is_null() {
            return Ok([0.; 4]);
        }
        let mut side = |name: &str| -> jni::errors::Result<f32> { Ok(env.call_method(&cut, name, "()I", &[])?.i()? as f32) };
        Ok([side("getSafeInsetLeft")?, side("getSafeInsetTop")?, side("getSafeInsetRight")?, side("getSafeInsetBottom")?])
    })
    .unwrap_or([0.; 4]);
    *c = Some((Instant::now(), v));
    v
}

/// The screen's corner radius in physical pixels (the top left one stands for all). 0 below Android 13, which keeps
/// pages square.
pub fn corner_px() -> f32 {
    static SDK: OnceLock<i32> = OnceLock::new();
    with_activity(|env, act| {
        let sdk = match SDK.get() {
            Some(v) => *v,
            None => {
                let v = env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()?;
                *SDK.get_or_init(|| v)
            }
        };
        if sdk < 33 {
            return Ok(0.);
        }
        let window = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let wi = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if wi.is_null() {
            return Ok(0.);
        }
        let corner = env.call_method(&wi, "getRoundedCorner", "(I)Landroid/view/RoundedCorner;", &[0.into()])?.l()?;
        if corner.is_null() {
            return Ok(0.);
        }
        Ok(env.call_method(&corner, "getRadius", "()I", &[])?.i()? as f32)
    })
    .unwrap_or(0.)
}

/// The system's "Touch & hold delay" setting.
pub fn long_press_secs() -> f64 {
    let ms = with_activity(|env, _| env.call_static_method("android/view/ViewConfiguration", "getLongPressTimeout", "()I", &[])?.i()).ok();
    ms.map_or(0.4, |ms| ms as f64 / 1000.)
}

/// The long-lived `App` between two activities. Moved only through the mutex, so one thread owns it at a time.
struct Parked(crate::app::App);
unsafe impl Send for Parked {}
static PARKED: Mutex<Option<Parked>> = Mutex::new(None);

/// Runs for every activity the system creates in this process. The `App` (player, queue, daemon connection) outlives them:
/// it is parked here when the activity is destroyed, a thread keeps it playing, and the next activity picks it up again.
#[no_mangle]
fn android_main(app: AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid as _;
    static ONCE: Once = Once::new();
    DESTROYED.store(false, Ordering::Relaxed);
    let me = NEWEST.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some(last) = self::app() {
        last.create_waker().wake();
    }
    // Until the last activity's loop has ended and parked the `App`; dropped after everything below, the event loop included.
    let _owner = OWNER.lock().unwrap();
    *APP.lock().unwrap() = Some(app.clone());
    SAVED.store(false, Ordering::Relaxed);
    // A new activity has no back callback or shake listener yet.
    BACK_ON.store(2, Ordering::Relaxed);
    *BACK.lock().unwrap() = (None, false);
    SHAKE_LISTEN.store(false, Ordering::Relaxed);
    ONCE.call_once(|| {
        forward_stdio_to_logcat();
        VM.store(app.vm_as_ptr() as usize, Ordering::Relaxed);
        // The data-dir code resolves paths from $HOME / XDG vars, which Android does not set.
        if let Some(dir) = app.internal_data_path() {
            std::env::set_var("HOME", &dir);
            std::env::set_var("XDG_DATA_HOME", dir.join("data"));
            std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
        let _ = with_activity(|env, act| {
            let host = env.call_method(act, "getApplication", "()Landroid/app/Application;", &[])?.l()?;
            let _ = HOST.set(env.new_global_ref(host)?);
            Ok(())
        });
    });
    let mut el = match winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().with_android_app(app).build() {
        Ok(el) => el,
        Err(e) => return eprintln!("android: event loop: {e}"),
    };
    let shared: crate::Shared = Rc::new(RefCell::new(PARKED.lock().unwrap().take().map(|p| p.0)));
    let ctx: Rc<RefCell<Option<egui::Context>>> = Rc::default();
    let mut win = {
        let (shared, ctx) = (shared.clone(), ctx.clone());
        eframe::create_native("Serafin", eframe::NativeOptions { system_font_fallback: false, ..Default::default() }, Box::new(move |cc| {
            let mut slot = shared.borrow_mut();
            match slot.as_mut() {
                Some(a) => a.rebind(cc),
                None => *slot = Some(crate::app::App::new(cc)),
            }
            drop(slot);
            *ctx.borrow_mut() = Some(cc.egui_ctx.clone());
            // What `tray::wake` repaints: without it nothing off the UI thread (the back gesture, media commands) gets a frame until a touch.
            crate::tray::set_ctx(Some(cc.egui_ctx.clone()));
            crate::toast::init(&cc.egui_ctx);
            Ok(Box::new(crate::Carry(shared.clone())))
        }), &el)
    };
    // eframe draws nothing while the activity is stopped, so without this tick the player would not see media-session commands or advance its queue.
    let mut checked = Instant::now();
    while !DESTROYED.load(Ordering::Relaxed) && NEWEST.load(Ordering::Relaxed) == me {
        let idle = frames_stopped() && !PLAYING.load(Ordering::Relaxed);
        let wait = if idle { Duration::from_secs(5) } else { Duration::from_millis(250) };
        if let eframe::EframePumpStatus::Exit(_) = win.pump_eframe_app(&mut el, Some(wait)) {
            break;
        }
        // Android can kill the app without `onStop`, and eframe's own autosave has no storage here.
        let due = !idle && checked.elapsed() > Duration::from_secs(10);
        if SAVE_NOW.swap(false, Ordering::Relaxed) || due {
            checked = Instant::now();
            if let Some(a) = shared.borrow().as_ref() {
                crate::prefs_file::save(a);
            }
        }
        if TRIM_REQUESTED.swap(false, Ordering::AcqRel) {
            if let Some(a) = shared.borrow_mut().as_mut() {
                a.trim_memory(ctx.borrow().as_ref());
            }
        }
        if frames_stopped() {
            if let (Some(a), Some(ctx)) = (shared.borrow_mut().as_mut(), ctx.borrow().as_ref()) {
                a.headless(ctx);
            }
        }
    }
    // A task removal kills the process as soon as the activity is gone, so what the next start restores has to be on disk now.
    if let Some(a) = shared.borrow().as_ref() {
        crate::prefs_file::save(a);
    }
    SAVED.store(true, Ordering::Relaxed);
    *APP.lock().unwrap() = None;
    crate::tray::set_ctx(None);
    drop(win);
    *PARKED.lock().unwrap() = shared.borrow_mut().take().map(Parked);
    start_parked_tick();
}

/// While no activity exists the parked `App` is stepped here, like the desktop's hidden-to-tray loop.
fn start_parked_tick() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| {
            let ctx = egui::Context::default();
            let mut saved = Instant::now();
            let (lock, cv) = PARKED_WAKE.get_or_init(|| (Mutex::new(()), Condvar::new()));
            loop {
                if let Some(Parked(a)) = PARKED.lock().unwrap().as_mut() {
                    if TRIM_REQUESTED.swap(false, Ordering::AcqRel) {
                        a.trim_memory(None);
                    }
                    a.headless(&ctx);
                    // Nothing but the sleep timer and the playhead moves here; settings are saved when an activity goes away.
                    if saved.elapsed() > Duration::from_secs(300) {
                        crate::prefs_file::save(a);
                        saved = Instant::now();
                    }
                }
                let wait = if PLAYING.load(Ordering::Relaxed) { Duration::from_millis(250) } else { Duration::from_secs(5) };
                let g = lock.lock().unwrap();
                let _ = cv.wait_timeout(g, wait);
            }
        });
    });
}

/// Kotlin's `PlaybackService.onTaskRemoved`, on the main thread right before `killProcess`: delete any active Discord
/// headless session synchronously (on its background worker, bounded to 2.5s) so presence doesn't linger for 20 minutes.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeClearDiscord(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    crate::discord_phone::clear_now();
}

/// Kotlin's `SerafinActivity.onStop`, on the main thread: wake `android_main` so changed prefs are saved before a recents swipe.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeStop(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    crate::discord_phone::flush_clear();
    SAVE_NOW.store(true, Ordering::Relaxed);
    if let Some(a) = app() {
        a.create_waker().wake();
    }
}

/// Kotlin's `SerafinApp.onTrimMemory`, on the main thread: shed caches now if parked, or wake `android_main` to do it.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeTrimMemory(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
    _level: jni::sys::jint,
) {
    if let Some(Parked(a)) = PARKED.lock().unwrap().as_mut() {
        TRIM_REQUESTED.store(false, Ordering::Relaxed);
        a.trim_memory(None);
        return;
    }
    TRIM_REQUESTED.store(true, Ordering::Release);
    if let Some(a) = app() {
        a.create_waker().wake();
    }
}

/// Kotlin's `SerafinActivity.onDestroy`, on the main thread just before NativeActivity blocks until `android_main` returns.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeDestroy(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    DESTROYED.store(true, Ordering::Relaxed);
    if let Some(a) = app() {
        a.create_waker().wake();
    }
    // The task may be swiped from recents right after this returns, killing the process: wait for the prefs, but never long.
    for _ in 0..100 {
        if SAVED.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The system back gesture: its progress while the finger is down, and whether one completed since the last frame.
static BACK: Mutex<(Option<f32>, bool)> = Mutex::new((None, false));
/// What [`set_back`] last told the activity: 0 off, 1 on, 2 nothing yet.
static BACK_ON: AtomicUsize = AtomicUsize::new(2);

pub fn back_gesture() -> (Option<f32>, bool) {
    let mut b = BACK.lock().unwrap();
    (b.0, std::mem::take(&mut b.1))
}

/// Whether BACK has something in the app to close.
pub fn set_back(on: bool) {
    if BACK_ON.swap(on as usize, Ordering::Relaxed) != on as usize {
        call_activity("setBack", "(Z)V", &[jni::objects::JValue::Bool(on as u8)]);
    }
}

/// Fullscreen video: on its side whichever way the phone is locked, without the system's bars.
pub fn set_fullscreen(on: bool) {
    call_activity("setFullscreen", "(Z)V", &[jni::objects::JValue::Bool(on as u8)]);
}

/// Hides or shows the status bar and the navigation bar without locking orientation.
pub fn set_bars_hidden(status: bool, nav: bool) {
    static LAST: AtomicI32 = AtomicI32::new(0);
    let hidden = status as i32 | (nav as i32) << 1;
    if LAST.swap(hidden, Ordering::Relaxed) != hidden {
        call_activity("setBarsHidden", "(ZZ)V", &[jni::objects::JValue::Bool(status as u8), jni::objects::JValue::Bool(nav as u8)]);
    }
}

static IN_PIP: AtomicBool = AtomicBool::new(false);

/// Whether the app is showing as a picture-in-picture window.
pub fn in_pip() -> bool {
    IN_PIP.load(Ordering::Relaxed)
}

/// The shape of the video that leaving the app should shrink into a picture-in-picture window; `None` when it should not.
pub fn set_pip(aspect: Option<f32>) {
    // In thousandths; the system takes nothing past 2.39:1 either way.
    static LAST: AtomicI32 = AtomicI32::new(0);
    let shape = aspect.map_or(0, |a| (a.clamp(0.42, 2.38) * 1000.) as i32);
    if LAST.swap(shape, Ordering::Relaxed) != shape {
        call_activity("setPip", "(I)V", &[jni::objects::JValue::Int(shape)]);
    }
}

/// Kotlin's `onPictureInPictureModeChanged`.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativePip(_env: jni::JNIEnv, _class: jni::objects::JClass, on: jni::sys::jboolean) {
    IN_PIP.store(on != 0, Ordering::Relaxed);
    wake_ui();
}

static AWAKE_ON: AtomicUsize = AtomicUsize::new(0);

/// Keeps the screen from timing out.
pub fn set_awake(on: bool) {
    if AWAKE_ON.swap(on as usize, Ordering::Relaxed) != on as usize {
        call_activity("setAwake", "(Z)V", &[jni::objects::JValue::Bool(on as u8)]);
    }
}

/// Kotlin's back callback. `phase`: 0 progressed, 1 cancelled, 2 invoked.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeBack(_env: jni::JNIEnv, _class: jni::objects::JClass, phase: jni::sys::jint, progress: jni::sys::jfloat) {
    {
        let mut b = BACK.lock().unwrap();
        b.0 = (phase == 0).then_some(progress);
        b.1 |= phase == 2;
    }
    if let Some(wake) = WAKE.lock().unwrap().as_ref() {
        wake();
    }
}

/// Sends the task to the background (the activity stays alive, the music keeps playing).
pub fn minimize() {
    call_activity("minimize", "()V", &[]);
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
        6 => Cmd::Noisy,
        _ => return,
    };
    CMDS.lock().unwrap().push(cmd);
    if let Some(w) = WAKE.lock().unwrap().as_ref() {
        w();
    }
    if let Some(a) = app() {
        a.create_waker().wake();
    }
    wake_parked();
}

/// Calls a method on the activity. The activity is used instead of looking up an app class because a thread
/// attached from native code only sees the system class loader.
fn call_activity(name: &str, sig: &str, args: &[jni::objects::JValue]) {
    if let Err(e) = with_activity(|env, act| { env.call_method(act, name, sig, args)?; Ok(()) }) {
        if !matches!(e, jni::errors::Error::NullPtr(_)) {
            eprintln!("android: {name} failed: {e}");
        }
    }
}

/// Like `call_activity` but on the `Application` object, which exists while the UI does not.
fn call_host(name: &str, sig: &str, args: &[jni::objects::JValue]) {
    if let Err(e) = with_host(|env, host| {
        if let Err(e) = env.call_method(host, name, sig, args) {
            let _ = env.exception_clear();
            return Err(e);
        }
        Ok(())
    }) {
        if !matches!(e, jni::errors::Error::NullPtr(_)) {
            eprintln!("android: {name} failed: {e}");
        }
    }
}

/// Calls a `SerafinApp` method that takes strings, then longs, and returns a string; blocks for as long as it does.
fn host_string(name: &str, strings: &[&str], longs: &[u64]) -> Option<String> {
    use jni::objects::{JObject, JString, JValue};
    let sig = format!("({}{})Ljava/lang/String;", "Ljava/lang/String;".repeat(strings.len()), "J".repeat(longs.len()));
    with_host(|env, host| {
        let strings = strings.iter().map(|s| env.new_string(s)).collect::<jni::errors::Result<Vec<_>>>()?;
        let args: Vec<JValue> = strings.iter().map(|s| JValue::Object(s)).chain(longs.iter().map(|l| JValue::Long(*l as i64))).collect();
        let out: JObject = env.call_method(host, name, &sig, &args)?.l()?;
        if out.is_null() {
            return Ok(None);
        }
        Ok(Some(env.get_string(&JString::from(out))?.into()))
    })
    .unwrap_or_else(|e| {
        eprintln!("android: {name} failed: {e}");
        None
    })
}

const NO_ANSWER: &str = "The playback helper stopped. Restart Serafin.";

/// The daemon's calls, which on Android are a direct call into Kotlin.
pub fn ask_daemon(method: &str, path: &str, body: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
    let body = body.map(ToString::to_string).unwrap_or_default();
    let answer = host_string("daemon", &[method, path, &body], &[]).ok_or(NO_ANSWER)?;
    let v: serde_json::Value = serde_json::from_str(&answer).map_err(|e| e.to_string())?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

/// The port and token of the video server, which this starts.
pub fn video_server() -> Result<String, String> {
    host_string("videoServer", &[], &[]).ok_or_else(|| NO_ANSWER.into())
}

/// The engine's [`serafin_sources::Web`], a WebView of the app's own.
pub fn web(url: &str, script: &str, repeat_ms: u64, timeout_ms: u64) -> Option<String> {
    host_string("web", &[url, script], &[repeat_ms, timeout_ms])
}

/// Runs `f` in order on one worker thread: the media session and its notification are binder calls that can take tens of
/// milliseconds, which would stall the frame that starts an animation.
fn offload(f: impl FnOnce() + Send + 'static) {
    static TX: OnceLock<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || rx.iter().for_each(|f| f()));
        tx
    });
    let _ = tx.send(Box::new(f));
}

pub fn set_metadata(title: &str, artist: &str, album: &str, cover: &str, duration_ms: i64) {
    let (title, artist, album, cover) = (title.to_owned(), artist.to_owned(), album.to_owned(), cover.to_owned());
    offload(move || set_metadata_now(&title, &artist, &album, &cover, duration_ms));
}

fn set_metadata_now(title: &str, artist: &str, album: &str, cover: &str, duration_ms: i64) {
    use jni::objects::JValue;
    if let Err(e) = with_host(|env, host| {
        let (t, a, al, c) = (env.new_string(title)?, env.new_string(artist)?, env.new_string(album)?, env.new_string(cover)?);
        if let Err(e) = env.call_method(host, "setMetadata", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V", &[JValue::Object(&t), JValue::Object(&a), JValue::Object(&al), JValue::Object(&c), JValue::Long(duration_ms)]) {
            let _ = env.exception_clear();
            return Err(e);
        }
        Ok(())
    }) {
        if !matches!(e, jni::errors::Error::NullPtr(_)) {
            eprintln!("android: setMetadata failed: {e}");
        }
    }
}

/// `state`: 0 stopped, 1 paused, 2 playing.
pub fn set_playback(state: i32, pos_ms: i64) {
    use jni::objects::JValue;
    PLAYING.store(state == 2, Ordering::Relaxed);
    wake_parked();
    offload(move || call_host("setPlayback", "(IJ)V", &[JValue::Int(state), JValue::Long(pos_ms)]));
}

/// The launcher icon picked in settings: its number in `logo3d::NAMES`.
pub fn set_app_icon(which: u8) {
    use jni::objects::JValue;
    call_activity("setAppIcon", "(I)V", &[JValue::Int(which as i32)]);
}

/// [`set_app_icon`] for when the app has been swiped away: the switch closes it.
pub fn plan_app_icon(which: u8) {
    call_activity("planAppIcon", "(I)V", &[jni::objects::JValue::Int(which as i32)]);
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

/// The phone's name in its system settings ("OnePlus 12"), which unlike the model is never a code like "CPH2581".
pub fn device_name() -> Option<String> {
    with_host(|env, host| {
        let resolver = env.call_method(host, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()?;
        let key = env.new_string("device_name")?;
        let name = env.call_static_method("android/provider/Settings$Global", "getString", "(Landroid/content/ContentResolver;Ljava/lang/String;)Ljava/lang/String;", &[(&resolver).into(), (&key).into()])?.l()?;
        Ok(env.get_string(&name.into())?.into())
    }).ok().filter(|n: &String| !n.trim().is_empty())
}

fn call_activity_int(name: &str, sig: &str, args: &[jni::objects::JValue]) -> Option<i32> {
    with_activity(|env, act| env.call_method(act, name, sig, args)?.i()).ok()
}

/// Shows a service's sign-in page in the app's own sheet. `page` is the address, for services without a fixed one.
pub fn start_login(service: &str, page: &str, url: &str, token: &str) -> Result<(), String> {
    use jni::objects::JValue;
    with_activity(|env, act| {
        let (s, p, u, t) = (env.new_string(service)?, env.new_string(page)?, env.new_string(url)?, env.new_string(token)?);
        env.call_method(act, "startLogin", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&s), JValue::Object(&p), JValue::Object(&u), JValue::Object(&t)])?;
        Ok(())
    }).map_err(|e| e.to_string())?;
    crate::phone::login_begin(service);
    Ok(())
}

/// Puts the page at `r`, in pixels, where its sheet has it at rest, `dy` further down for now.
pub fn place_login(r: egui::Rect, dy: f32, show: bool) {
    use jni::objects::JValueGen::{Bool, Float, Int};
    static LAST: Mutex<Option<([i32; 4], f32, bool)>> = Mutex::new(None);
    let at = [r.min.x, r.min.y, r.width(), r.height()].map(|v| v.round() as i32);
    // Also when nothing moved, now and then: a page made after the last call has no place yet.
    static AT: AtomicU64 = AtomicU64::new(0);
    let ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    if LAST.lock().unwrap().replace((at, dy, show)) == Some((at, dy, show)) && ms.saturating_sub(AT.load(Ordering::Relaxed)) < 200 {
        return;
    }
    AT.store(ms, Ordering::Relaxed);
    call_activity("placeLogin", "(IIIIFZ)V", &[Int(at[0]), Int(at[1]), Int(at[2]), Int(at[3]), Float(dy), Bool(show as u8)]);
}

/// Keeps the pairing scanner's camera going; how it is doing, as `Scan.kt` numbers it.
pub fn poll_scan(ask: bool) -> i32 {
    with_activity(|env, act| env.call_method(act, "pollScan", "(Z)I", &[jni::objects::JValue::Bool(ask as u8)])?.i()).unwrap_or(0)
}

pub fn stop_scan() {
    call_activity("stopScan", "()V", &[]);
}

pub fn open_app_settings() {
    call_activity("openAppSettings", "()V", &[]);
}

/// Opens the system's installer on the downloaded update; false when the app isn't on screen.
pub fn install_update() -> bool {
    with_activity(|env, act| env.call_method(act, "installUpdate", "()Z", &[])?.z()).unwrap_or(false)
}

pub fn close_login() {
    call_activity("closeLogin", "()V", &[]);
}

/// The site the sign-in page is on.
pub fn login_host() -> String {
    with_activity(|env, act| {
        let s: jni::objects::JString = env.call_method(act, "loginHost", "()Ljava/lang/String;", &[])?.l()?.into();
        let host = String::from(env.get_string(&s)?);
        Ok(host)
    }).unwrap_or_default()
}

/// Blocking: shows the service's sign-in page and waits for it to finish. The page posts the credentials to the daemon itself.
pub fn sign_in(service: &str, url: &str, token: &str) -> Result<(), String> {
    start_login(service, "", url, token)?;
    for _ in 0..(20 * 60 * 3) {
        match call_activity_int("loginState", "()I", &[]) {
            Some(1) => return Ok(()),
            Some(2) => return Err("sign-in cancelled".into()),
            _ => std::thread::sleep(Duration::from_millis(333)),
        }
    }
    Err("sign-in timed out".into())
}

/// 0 running, 1 done, 2 closed without finishing.
pub fn login_state() -> i32 {
    call_activity_int("loginState", "()I", &[]).unwrap_or(0)
}

/// The sign-in finished elsewhere, or was dismissed.
pub fn finish_login(ok: bool) {
    call_activity("finishLogin", "(Z)V", &[jni::objects::JValue::Bool(ok as u8)]);
}

/// Signing out: drops what the service left in the app's WebView cookie jar (the desktop removes its webview profile instead).
pub fn clear_webview(service: &str) {
    use jni::objects::JValue;
    let _ = with_activity(|env, act| {
        let s = env.new_string(service)?;
        env.call_method(act, "clearSession", "(Ljava/lang/String;)V", &[JValue::Object(&s)])?;
        Ok(())
    });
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
    let _ = with_host(|env, host| {
        let (t, b) = (env.new_string(title)?, env.new_string(body)?);
        env.call_method(host, method, "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&t), JValue::Object(&b)])?;
        Ok(())
    });
}

/// Whether the user's audio files may be read, asking first if need be. Blocks: never call on the UI thread.
pub fn ask_audio() -> bool {
    with_activity(|env, act| env.call_method(act, "askAudio", "()Z", &[])?.z()).unwrap_or(false)
}

/// Blocks on the system picker, which pauses the app: never call on the UI thread. `kind` is "folder" or "image".
pub fn pick(kind: &str) -> Option<std::path::PathBuf> {
    let path: String = with_activity(|env, act| {
        let k = env.new_string(kind)?;
        let r = env.call_method(act, "pickPath", "(Ljava/lang/String;)Ljava/lang/String;", &[jni::objects::JValue::Object(&k)])?.l()?;
        Ok(env.get_string(&r.into())?.into())
    }).ok()?;
    (!path.is_empty()).then(|| path.into())
}

pub fn save_image(name: &str, bytes: &[u8]) -> bool {
    with_activity(|env, act| {
        let (n, b) = (env.new_string(name)?, env.byte_array_from_slice(bytes)?);
        env.call_method(act, "saveImage", "(Ljava/lang/String;[B)Z", &[jni::objects::JValue::Object(&n), jni::objects::JValue::Object(&b)])?.z()
    }).unwrap_or(false)
}

pub fn copy_image(name: &str, bytes: &[u8]) -> bool {
    with_activity(|env, act| {
        let (n, b) = (env.new_string(name)?, env.byte_array_from_slice(bytes)?);
        env.call_method(act, "copyImage", "(Ljava/lang/String;[B)Z", &[jni::objects::JValue::Object(&n), jni::objects::JValue::Object(&b)])?.z()
    }).unwrap_or(false)
}

pub fn video_open(id: i32, url: &str, token: &str) {
    use jni::objects::JValue;
    let _ = with_activity(|env, act| {
        let (u, t) = (env.new_string(url)?, env.new_string(token)?);
        env.call_method(act, "videoOpen", "(ILjava/lang/String;Ljava/lang/String;)V", &[JValue::Int(id), JValue::Object(&u), JValue::Object(&t)])?;
        Ok(())
    });
}

pub fn video_close(id: i32) {
    call_activity("videoClose", "(I)V", &[jni::objects::JValue::Int(id)]);
}

/// Haptic feedback on the window (`HapticFeedbackConstants`: 0 long press, 4 clock tick, 16 confirm, 26 notch, 27 subtle detent).
pub fn haptic(kind: i32) {
    call_activity("performHaptic", "(I)V", &[jni::objects::JValue::Int(kind)]);
}

/// Kotlin's `SerafinActivity` when opened by a `serafin://pair/<code>` / `https://party.aveline.fish/pair#<code>` link
/// (the UI asks before pairing) or a `serafin://join/<invite>` / `https://party.aveline.fish/join#<invite>` one (asks the host to join).
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativePairLink(mut env: jni::JNIEnv, _class: jni::objects::JClass, uri: jni::objects::JString) {
    if let Ok(uri) = env.get_string(&uri) {
        let uri = String::from(uri);
        if uri.starts_with("serafin://join") || uri.contains("/join#") || uri.contains("/join/") {
            crate::party::set_pending_invite(&uri);
        } else if uri.starts_with("serafin://discord") {
            crate::discord_phone::set_link(uri);
        } else if crate::openlink::is_music_link(&uri) {
            crate::openlink::set_pending(&uri, true);
        } else {
            crate::sync::set_pending_link(&uri);
        }
    }
    if let Some(wake) = WAKE.lock().unwrap().as_ref() {
        wake();
    }
}

/// Set by `Playback.nativeOutputsChanged` whenever Android's audio output list or active route changes.
static OUTPUTS_GEN: AtomicU64 = AtomicU64::new(1);

/// Kotlin's `AudioDeviceCallback` / broadcast receiver: invalidate the cached output list and repaint.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeOutputsChanged(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    OUTPUTS_GEN.fetch_add(1, Ordering::AcqRel);
    if let Some(wake) = WAKE.lock().unwrap().as_ref() {
        wake();
    }
}

/// Every available music output device on this Android device, in display order.
/// Cached until `OUTPUTS_GEN` bumps (or 5 s as a safety fallback).
pub fn outputs() -> Vec<crate::phone::output_ui::OutputDevice> {
    use crate::phone::output_ui::{BtForm, OutputDevice, OutputKind};
    static C: Mutex<Option<(u64, Instant, Vec<OutputDevice>)>> = Mutex::new(None);
    let gen = OUTPUTS_GEN.load(Ordering::Acquire);
    let mut c = C.lock().unwrap();
    if c.as_ref().is_none_or(|(g, at, _)| *g != gen || at.elapsed() > Duration::from_millis(5000)) {
        let raw: String = with_activity(|env, act| {
            let r = env.call_method(act, "audioOutputs", "()Ljava/lang/String;", &[])?.l()?;
            Ok(env.get_string(&r.into())?.into())
        }).unwrap_or_default();
        let list = raw
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(5, '\t');
                let id: i32 = parts.next()?.parse().ok()?;
                let kind = OutputKind::from_u8(parts.next()?.parse().ok()?);
                let form = BtForm::from_u8(parts.next()?.parse().ok()?);
                let active = parts.next()? == "1";
                let name = parts.next().unwrap_or_default().to_owned();
                Some(OutputDevice { id, kind, form, active, name })
            })
            .collect();
        *c = Some((gen, Instant::now(), list));
    }
    c.as_ref().map(|(_, _, v)| v.clone()).unwrap_or_default()
}

pub fn select_output(id: Option<i32>) {
    OUTPUTS_GEN.fetch_add(1, Ordering::AcqRel);
    call_activity("selectAudioOutput", "(I)V", &[jni::objects::JValue::Int(id.unwrap_or(-1))]);
}

pub fn request_bt_permission() {
    call_activity("requestBluetoothPermission", "()V", &[]);
}

/// Sentinel for an uninitialized `SYS_VOL` (`f32::to_bits` of 0..=1 is never `u32::MAX`).
const SYS_VOL_UNSET: u32 = u32::MAX;
/// Last reported normalized Android `STREAM_MUSIC` volume (`f32::to_bits`).
static SYS_VOL: AtomicU32 = AtomicU32::new(SYS_VOL_UNSET);
/// Last reported `max - min` step count of Android's `STREAM_MUSIC`.
static SYS_VOL_SPAN: AtomicU32 = AtomicU32::new(15);
/// Last discrete step sent by [`set_system_volume`]; `-1` when synced externally so the next drag always applies.
static LAST_SENT_STEP: AtomicI32 = AtomicI32::new(-1);
/// In-flight `setSystemVolume` offload calls; suppresses stale intermediate broadcasts while dragging.
static PENDING_VOL_WRITES: AtomicUsize = AtomicUsize::new(0);

fn unpack_system_volume(packed: i32) -> Option<(f32, u32)> {
    if packed < 0 {
        return None;
    }
    let span = ((packed & 0xFFFF) as u32).max(1);
    let cur = ((packed as u32) >> 16).min(span);
    Some(((cur as f32 / span as f32).clamp(0.0, 1.0), span))
}

/// Kotlin's volume broadcast / content observer: update the cached Android media volume and repaint.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeVolumeChanged(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
    volume: jni::sys::jfloat,
    span: jni::sys::jint,
) {
    SYS_VOL_SPAN.store((span.max(1)) as u32, Ordering::Relaxed);
    if PENDING_VOL_WRITES.load(Ordering::Acquire) == 0 {
        SYS_VOL.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Release);
        LAST_SENT_STEP.store(-1, Ordering::Release);
        if let Some(wake) = WAKE.lock().unwrap().as_ref() {
            wake();
        }
    }
}

/// Current normalized Android `STREAM_MUSIC` volume (`0.0..=1.0`).
pub fn system_volume() -> f32 {
    let bits = SYS_VOL.load(Ordering::Acquire);
    if bits != SYS_VOL_UNSET {
        return f32::from_bits(bits);
    }
    let packed = with_host(|env, host| env.call_method(host, "systemVolumePacked", "()I", &[])?.i()).unwrap_or(-1);
    if let Some((vol, span)) = unpack_system_volume(packed) {
        SYS_VOL_SPAN.store(span, Ordering::Relaxed);
        SYS_VOL.store(vol.to_bits(), Ordering::Release);
        vol
    } else {
        1.0
    }
}

/// Sets Android's `STREAM_MUSIC` volume (`0.0..=1.0`), deduplicated by integer step and dispatched off the UI thread.
pub fn set_system_volume(v: f32) {
    let v = v.clamp(0.0, 1.0);
    let span = SYS_VOL_SPAN.load(Ordering::Relaxed).max(1);
    let step = (v * span as f32).round() as i32;
    if LAST_SENT_STEP.swap(step, Ordering::AcqRel) == step {
        return;
    }
    SYS_VOL.store((step as f32 / span as f32).clamp(0.0, 1.0).to_bits(), Ordering::Release);
    PENDING_VOL_WRITES.fetch_add(1, Ordering::AcqRel);
    offload(move || {
        let packed = with_host(|env, host| {
            match env.call_method(host, "setSystemVolume", "(F)I", &[jni::objects::JValue::Float(v)]) {
                Ok(val) => val.i(),
                Err(e) => {
                    let _ = env.exception_clear();
                    Err(e)
                }
            }
        })
        .unwrap_or(-1);
        if PENDING_VOL_WRITES.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let Some((vol, span)) = unpack_system_volume(packed) {
                SYS_VOL_SPAN.store(span, Ordering::Relaxed);
                SYS_VOL.store(vol.to_bits(), Ordering::Release);
                if let Some(wake) = WAKE.lock().unwrap().as_ref() {
                    wake();
                }
            }
        }
    });
}

/// `SerafinActivity.materialColors`, None before Android 12. Cached: it is a JNI round trip, and only a new wallpaper changes it.
pub fn material_colours() -> Option<[egui::Color32; 7]> {
    static C: Mutex<Option<(Instant, Option<[egui::Color32; 7]>)>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if c.is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(2)) {
        let got = with_activity(|env, act| {
            let r: jni::objects::JIntArray = env.call_method(act, "materialColors", "()[I", &[])?.l()?.into();
            let mut argb = [0; 7];
            if env.get_int_array_region(&r, 0, &mut argb).is_err() {
                let _ = env.exception_clear();
                return Ok(None);
            }
            Ok(Some(argb.map(|c| egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))))
        }).ok().flatten();
        *c = Some((Instant::now(), got));
    }
    c.and_then(|c| c.1)
}

/// 0 until Kotlin says, 1 light, 2 dark.
static NIGHT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Kotlin's `SerafinActivity.tellNight`.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeNight(_env: jni::JNIEnv, _class: jni::objects::JClass, on: jni::sys::jboolean) {
    let now = if on != 0 { 2 } else { 1 };
    if NIGHT.swap(now, Ordering::Relaxed) != now {
        wake_ui();
    }
}

/// Dark icons in the status bar and in the navigation bar, for a light page.
pub fn set_bar_icons(status: bool, nav: bool) {
    static LAST: AtomicUsize = AtomicUsize::new(0);
    let now = status as usize | (nav as usize) << 1;
    if LAST.swap(now, Ordering::Relaxed) != now {
        call_activity("setBarIcons", "(ZZ)V", &[jni::objects::JValue::Bool(status as u8), jni::objects::JValue::Bool(nav as u8)]);
    }
}

/// Whether the system is in dark mode.
pub fn night() -> Option<bool> {
    use android_activity::ndk::configuration::UiModeNight;
    // The configuration below keeps what it was at launch: a change gives the activity new resources, and it reads the old ones.
    match NIGHT.load(Ordering::Relaxed) {
        0 => {}
        n => return Some(n == 2),
    }
    match app()?.config().ui_mode_night() {
        UiModeNight::Yes => Some(true),
        UiModeNight::No => Some(false),
        _ => None,
    }
}

/// Hands `theme.toml` to a text editor; false if there is none.
pub fn open_theme(path: &std::path::Path) -> bool {
    with_activity(|env, act| {
        let s = env.new_string(path.to_string_lossy())?;
        env.call_method(act, "openTheme", "(Ljava/lang/String;)Z", &[(&s).into()])?.z()
    })
    .unwrap_or(false)
}

pub fn copy_text(text: &str) {
    if let Err(e) = with_activity(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(act, "copyText", "(Ljava/lang/String;)V", &[(&s).into()])?;
        Ok(())
    }) {
        if !matches!(e, jni::errors::Error::NullPtr(_)) {
            eprintln!("android: copyText failed: {e}");
        }
    }
}

fn ime_call(name: &str, text: &str, start: i32, end: i32) {
    use jni::objects::JValue;
    if let Err(e) = with_activity(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(act, name, "(Ljava/lang/String;II)V", &[JValue::Object(&s), JValue::Int(start), JValue::Int(end)])?;
        Ok(())
    }) {
        if !matches!(e, jni::errors::Error::NullPtr(_)) {
            eprintln!("android: {name} failed: {e}");
        }
    }
}

/// The system's own toast.
pub fn system_toast(text: &str) {
    if let Err(e) = with_activity(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(act, "systemToast", "(Ljava/lang/String;)V", &[jni::objects::JValue::Object(&s)])?;
        Ok(())
    }) {
        eprintln!("android: toast failed: {e}");
    }
}

/// A text field took focus: hands its text and selection (UTF-16 offsets) to the keyboard's own field and shows the keyboard.
pub fn ime_open(text: &str, start: i32, end: i32) {
    ime_call("imeOpen", text, start, end);
}

pub fn ime_set(text: &str, start: i32, end: i32) {
    ime_call("imeSet", text, start, end);
}

pub fn ime_place(at: [i32; 4]) {
    call_activity("imePlace", "(IIII)V", &at.map(jni::objects::JValue::Int));
}

/// Opens the system's press-and-hold menu (Paste, Autofill) on the focused field.
pub fn ime_menu() {
    call_activity("imeMenu", "()V", &[]);
}

pub fn ime_close() {
    call_activity("imeClose", "()V", &[]);
}

/// Wakes the UI thread for a frame (a keyboard edit arrived).
pub fn wake_ui() {
    if let Some(wake) = WAKE.lock().unwrap().as_ref() {
        wake();
    }
}

pub fn open_cast() {
    call_activity("openCast", "()V", &[]);
}

static SHAKE_LISTEN: AtomicBool = AtomicBool::new(false);
static SHAKE_PENDING: AtomicBool = AtomicBool::new(false);

/// Enables or disables the accelerometer shake listener while a timed sleep timer is active.
pub fn set_shake_listen(on: bool) {
    if SHAKE_LISTEN.swap(on, Ordering::Relaxed) != on {
        if !on {
            SHAKE_PENDING.store(false, Ordering::Relaxed);
        }
        call_activity("setShakeListen", "(Z)V", &[jni::objects::JValue::Bool(on as u8)]);
    }
}

/// Returns `true` once if a shake was detected since the last check.
pub fn take_shake() -> bool {
    SHAKE_PENDING.swap(false, Ordering::AcqRel)
}

/// Kotlin's accelerometer listener: a crisp shake was detected.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeShake(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    SHAKE_PENDING.store(true, Ordering::Release);
    wake_ui();
}

/// Soft keyboard height in physical pixels, pushed by the activity's insets listener; -1 until the first push.
static IME_PX: AtomicI32 = AtomicI32::new(-1);

/// Kotlin's insets listener: the keyboard height changed.
#[no_mangle]
pub extern "system" fn Java_fish_aveline_serafin_Playback_nativeIme(_env: jni::JNIEnv, _class: jni::objects::JClass, px: jni::sys::jint) {
    if IME_PX.swap(px, Ordering::Relaxed) != px {
        wake_ui();
    }
}

/// Whether the activity pushes the keyboard height; if not, [`ime_px`] polls and the caller must keep frames coming.
pub fn ime_pushed() -> bool {
    IME_PX.load(Ordering::Relaxed) >= 0
}

/// Height of the soft keyboard in physical pixels (0 when hidden, or before Android 11).
pub fn ime_px() -> f32 {
    let px = IME_PX.load(Ordering::Relaxed);
    if px >= 0 {
        return px as f32;
    }
    // No push yet: a JNI round trip, so cached.
    static C: Mutex<Option<(Instant, f32)>> = Mutex::new(None);
    let mut c = C.lock().unwrap();
    if let Some((at, v)) = *c {
        if at.elapsed() < Duration::from_millis(100) {
            return v;
        }
    }
    let v = with_activity(|env, act| {
        let window = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let wi = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if wi.is_null() {
            return Ok(0.);
        }
        // WindowInsets.Type.ime() is 1 << 3.
        let ins = env.call_method(&wi, "getInsets", "(I)Landroid/graphics/Insets;", &[jni::objects::JValue::Int(8)])?.l()?;
        Ok(env.get_field(&ins, "bottom", "I")?.i()? as f32)
    }).unwrap_or(0.);
    *c = Some((Instant::now(), v));
    v
}
