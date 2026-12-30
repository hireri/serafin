package fish.aveline.serafin

import android.Manifest
import android.app.NativeActivity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.bluetooth.BluetoothDevice
import android.content.BroadcastReceiver
import android.content.ComponentCallbacks2
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.database.ContentObserver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.MediaRouter2
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.ConnectivityManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.view.HapticFeedbackConstants
import android.window.BackEvent
import android.window.OnBackAnimationCallback
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import com.metrolist.music.utils.AppContext
import dev.metrolist.desktop.PoToken
import dev.metrolist.desktop.errorJson
import dev.metrolist.desktop.handle
import dev.metrolist.desktop.startDaemon
import kotlinx.coroutines.runBlocking
import java.io.File
import java.net.URL
import kotlin.concurrent.thread


/** Command codes shared with `android.rs`. */
private const val PLAY = 0
private const val PAUSE = 1
private const val NEXT = 3
private const val PREV = 4
private const val SEEK = 5
private const val NOISY = 6

/** Launcher aliases in `AndroidManifest.xml`, in the same order as the icon choices in settings. */
private val ICON_ALIASES = arrayOf("LauncherFlat", "LauncherMetal", "LauncherFuzzy", "LauncherGlass", "LauncherGlassPurple", "LauncherGlassLight")
/** The one `android:enabled="true"` in the manifest, i.e. what a still-`DEFAULT` alias resolves to. */
private const val ICON_DEFAULT = 1
private const val PREFS = "serafin"
private const val APP_ICON = "app_icon"
private const val NEXT_ICON = "next_icon"

/**
 * Enables the launcher alias for `which` and hides the others, so the home screen and app switcher use that icon.
 *
 * Disabling an alias the running task was started from makes Android finish that task and kill the process, so callers
 * persist the choice first (both `prefs.json` and [setAppIcon]'s own preference). Nothing is written when it is right.
 */
private fun applyAppIcon(context: Context, which: Int) {
    val pm = context.packageManager
    fun component(name: String) = ComponentName(context, "${context.packageName}.$name")
    fun isOn(i: Int) = when (pm.getComponentEnabledSetting(component(ICON_ALIASES[i]))) {
        PackageManager.COMPONENT_ENABLED_STATE_ENABLED -> true
        PackageManager.COMPONENT_ENABLED_STATE_DEFAULT -> i == ICON_DEFAULT
        else -> false
    }
    if (!isOn(which)) {
        pm.setComponentEnabledSetting(component(ICON_ALIASES[which]), PackageManager.COMPONENT_ENABLED_STATE_ENABLED, PackageManager.DONT_KILL_APP)
    }
    ICON_ALIASES.forEachIndexed { i, name ->
        if (i != which && isOn(i)) {
            pm.setComponentEnabledSetting(component(name), PackageManager.COMPONENT_ENABLED_STATE_DISABLED, PackageManager.DONT_KILL_APP)
        }
    }
}

/**
 * Tells every part of the process (Rust, the Kotlin side) where the bundled Spotify helper lives. It also takes the calls Rust makes while no
 * activity exists (the player keeps running after the task is swiped away), which is why they are not on [SerafinActivity].
 */
class SerafinApp : android.app.Application() {
    override fun onCreate() {
        super.onCreate()
        android.system.Os.setenv("SERAFIN_LOGIN_HELPER", File(applicationInfo.nativeLibraryDir, "libserafin_login.so").path, true)
        val dataDir = File(filesDir, "config/serafin").path
        android.system.Os.setenv("METROLIST_DATA", dataDir, true)
        System.setProperty("metrolist.dataDir", dataDir)
        AppContext.context = this
        AppContext.connectivity = getSystemService(ConnectivityManager::class.java)
        timber.log.Timber.enabled = (applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
        PoToken.openPage = { html -> WebViewPage.open(applicationContext, html) }
    }

    private val video by lazy {
        useAppClassLoader()
        startDaemon().let { (port, token) -> """{"port":$port,"token":"$token"}""" }
    }

    // A thread attached from native code only sees the system class loader.
    private fun useAppClassLoader() { Thread.currentThread().contextClassLoader = classLoader }

    /** Rust: the port and token of the video server, started on first use. */
    fun videoServer(): String = video

    /** Rust: the calls the desktop makes to the daemon over HTTP (`Main.kt`). */
    fun daemon(method: String, path: String, body: String): String {
        useAppClassLoader()
        return try {
            runBlocking { handle(method, path, body) }
        } catch (e: Throwable) {
            errorJson(path, e)
        }
    }

    /** Rust: a page that only opens to a real browser, see [webTask]. Null on timeout or failure. */
    fun web(url: String, script: String, repeatMs: Long, timeoutMs: Long): String? =
        runCatching { runBlocking { webTask(applicationContext, url, script, repeatMs, timeoutMs) } }.getOrNull()

    @Suppress("DEPRECATION")
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) {
            PoToken.trim()
            Playback.nativeTrimMemory(level)
            if (level >= ComponentCallbacks2.TRIM_MEMORY_BACKGROUND || level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL) {
                Playback.clearArt(force = level >= ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
            }
        }
    }

    @Suppress("DEPRECATION")
    override fun onLowMemory() {
        super.onLowMemory()
        @Suppress("DEPRECATION")
        onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
    }

    // Called from Rust over JNI (android.rs), on its own thread.
    fun setMetadata(title: String, artist: String, album: String, cover: String, durationMs: Long) = Playback.setMetadata(title, artist, album, cover, durationMs)
    fun setPlayback(state: Int, posMs: Long) = Playback.setPlayback(state, posMs)

    /** Rust: reads Android media volume packed as `(cur - min) << 16 | span`, or `-1` if unavailable. */
    fun systemVolumePacked(): Int {
        val am = getSystemService(AudioManager::class.java) ?: return -1
        return Playback.packSystemVolume(am)
    }

    /** Rust: sets Android media volume (0..1) without popping the system HUD, returning the actual packed volume. */
    fun setSystemVolume(v: Float): Int {
        val am = getSystemService(AudioManager::class.java) ?: return -1
        val min = if (Build.VERSION.SDK_INT >= 28) am.getStreamMinVolume(AudioManager.STREAM_MUSIC) else 0
        val max = am.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        if (max > min) {
            val target = (min + Math.round(v.coerceIn(0f, 1f) * (max - min))).coerceIn(min, max)
            if (am.getStreamVolume(AudioManager.STREAM_MUSIC) != target) {
                runCatching { am.setStreamVolume(AudioManager.STREAM_MUSIC, target, 0) }
            }
        }
        return Playback.packAndRecordSystemVolume(am)
    }

    /** Rust: a desktop-style notification (party joins and the like). */
    fun notify(title: String, body: String) = post("party", "Listening party", NotificationManager.IMPORTANCE_DEFAULT, title, body)

    /** Rust: a notification that can wait, shown without sound or a heads-up popup (suggestions and the like). */
    fun notifyQuiet(title: String, body: String) = post("hints", "Suggestions", NotificationManager.IMPORTANCE_LOW, title, body)

    private fun post(channel: String, name: String, importance: Int, title: String, body: String) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(channel, name, importance))
        nm.notify(System.nanoTime().toInt(), Notification.Builder(this, channel).setSmallIcon(android.R.drawable.ic_media_play).setContentTitle(title).setContentText(body).setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, SerafinActivity::class.java), PendingIntent.FLAG_IMMUTABLE)).build())
    }
}

/** The Rust UI is a NativeActivity; this starts the playback service and relays what the player shows to the media session. */
class SerafinActivity : NativeActivity() {
    private companion object {
        var newest: SerafinActivity? = null
        /** Whether the status bar's and the navigation bar's icons are dark. Kept here for the next activity. */
        @Volatile var darkIcons = false to false
    }

    /** `uiMode` is in the manifest's `configChanges`, so the activity lives on through a change of light and dark. */
    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        tellNight(newConfig)
    }

    private fun tellNight(c: android.content.res.Configuration) {
        val night = c.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK
        if (night != android.content.res.Configuration.UI_MODE_NIGHT_UNDEFINED) Playback.nativeNight(night == android.content.res.Configuration.UI_MODE_NIGHT_YES)
    }

    /** Rust: dark icons for a light page, white ones for a dark page or a cover. */
    fun setBarIcons(status: Boolean, nav: Boolean) {
        darkIcons = status to nav
        runOnUiThread { applyBarIcons() }
    }

    @Suppress("DEPRECATION")
    private fun applyBarIcons() {
        val (status, nav) = darkIcons
        if (Build.VERSION.SDK_INT >= 30) {
            val (s, n) = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS to android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance((if (status) s else 0) or (if (nav) n else 0), s or n)
        } else {
            val (s, n) = android.view.View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR to android.view.View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
            window.decorView.run { systemUiVisibility = (systemUiVisibility and (s or n).inv()) or (if (status) s else 0) or (if (nav) n else 0) }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        intent?.getStringExtra("gallery")?.takeIf { it.isNotEmpty() }?.let {
            android.system.Os.setenv("SERAFIN_PHONE_GALLERY", it, true)
        } ?: android.system.Os.unsetenv("SERAFIN_PHONE_GALLERY")
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0) // without it the media card is not shown
        }
        startForegroundService(Intent(this, DaemonService::class.java))
        thread { unpackMilkdrop() }
        newest = this
        super.onCreate(savedInstanceState)
        // Fill display cutouts (notches / camera holes) in landscape instead of black letterboxing.
        if (Build.VERSION.SDK_INT >= 30) {
            window.attributes = window.attributes.also {
                it.layoutInDisplayCutoutMode = android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        } else if (Build.VERSION.SDK_INT >= 28) {
            window.attributes = window.attributes.also {
                it.layoutInDisplayCutoutMode = android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        // Without a request Android renders a GL app at 60 Hz even on a 120 Hz panel: ask for the fastest mode of the current resolution.
        @Suppress("DEPRECATION")
        val cur = windowManager.defaultDisplay.mode
        windowManager.defaultDisplay.supportedModes.filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }.maxByOrNull { it.refreshRate }?.let { best ->
            window.attributes = window.attributes.also { it.preferredDisplayModeId = best.modeId; it.preferredRefreshRate = best.refreshRate }
        }
        tellNight(resources.configuration)
        window.decorView // `insetsController` needs it.
        applyBarIcons()
        // The keyboard height goes to Rust when it changes, so the UI need not ask for it every frame.
        if (Build.VERSION.SDK_INT >= 30) {
            window.decorView.setOnApplyWindowInsetsListener { v, insets ->
                // The sign-in page makes room for its own keyboard.
                Playback.nativeIme(if (Login.current == null) insets.getInsets(android.view.WindowInsets.Type.ime()).bottom else 0)
                v.onApplyWindowInsets(insets)
            }
        } else {
            val decor = window.decorView
            val minImePx = (120f * resources.displayMetrics.density).toInt()
            val rect = android.graphics.Rect()
            val listener = android.view.ViewTreeObserver.OnGlobalLayoutListener {
                decor.getWindowVisibleDisplayFrame(rect)
                val diff = (decor.height - rect.bottom).coerceAtLeast(0)
                Playback.nativeIme(if (diff >= minImePx) diff else 0)
            }
            decor.viewTreeObserver.addOnGlobalLayoutListener(listener)
            imeLayoutListener = listener
        }
        volumeControlStream = AudioManager.STREAM_MUSIC
        registerOutputObserver()
        registerVolumeObserver()
        handlePairLink(intent)
        applyAppIcon(this, getSharedPreferences(PREFS, Context.MODE_PRIVATE).getInt(APP_ICON, ICON_DEFAULT))
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handlePairLink(intent)
    }

    private fun handlePairLink(intent: Intent?) {
        // Reopening from Recents redelivers the old intent; that must not open the link again.
        if (intent == null || intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        // Shared text is often "title + link", so pick the link out of it.
        val shared = if (intent.action == Intent.ACTION_SEND) {
            intent.getStringExtra(Intent.EXTRA_TEXT)?.let { Regex("(https?://|spotify:)\\S+").find(it)?.value }
        } else null
        val uri = shared?.let(android.net.Uri::parse) ?: intent.data ?: return
        val ok = uri.scheme == "serafin" || uri.scheme == "spotify" || uri.host?.lowercase() in MUSIC_HOSTS ||
            (uri.scheme == "https" && uri.host.equals("party.aveline.fish", ignoreCase = true) &&
                (uri.path?.startsWith("/join") == true || uri.path?.startsWith("/pair") == true))
        if (ok) Playback.nativePairLink(uri.toString())
        // Handled once: a recreated activity gets the same intent again.
        setIntent(Intent())
    }

    private val MUSIC_HOSTS = setOf("open.spotify.com", "music.apple.com", "youtu.be", "youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com")

    private val outputHandler = Handler(Looper.getMainLooper())
    private var outputCallback: AudioDeviceCallback? = null
    private var outputReceiver: BroadcastReceiver? = null
    private var volumeReceiver: BroadcastReceiver? = null
    private var volumeObserver: ContentObserver? = null
    private var imeLayoutListener: android.view.ViewTreeObserver.OnGlobalLayoutListener? = null
    private var askedBt = false
    private var resumed = false
    val inFront get() = resumed
    private val scanner = Scanner(this)
    private var shakeWanted = false
    private var shakeRegistered = false
    private var lastShakeMs = -1_500L

    private val shakeListener = object : android.hardware.SensorEventListener {
        override fun onSensorChanged(event: android.hardware.SensorEvent) {
            val g = android.hardware.SensorManager.GRAVITY_EARTH
            val x = event.values[0]
            val y = event.values[1]
            val z = event.values[2]
            val mag = kotlin.math.sqrt(x * x + y * y + z * z)
            if (kotlin.math.abs(mag - g) / g > 2.3f) {
                val now = android.os.SystemClock.elapsedRealtime()
                if (now - lastShakeMs >= 1_500L) {
                    lastShakeMs = now
                    Playback.nativeShake()
                }
            }
        }

        override fun onAccuracyChanged(sensor: android.hardware.Sensor?, accuracy: Int) {}
    }

    private fun updateShakeListener() {
        val want = shakeWanted && resumed
        if (want == shakeRegistered) return
        val sm = getSystemService(android.hardware.SensorManager::class.java) ?: return
        if (want) {
            val accel = sm.getDefaultSensor(android.hardware.Sensor.TYPE_ACCELEROMETER) ?: return
            sm.registerListener(shakeListener, accel, android.hardware.SensorManager.SENSOR_DELAY_UI)
            shakeRegistered = true
        } else {
            sm.unregisterListener(shakeListener)
            shakeRegistered = false
        }
    }

    /** Rust: enables or disables shake detection for extending the sleep timer. */
    fun setShakeListen(on: Boolean) = runOnUiThread {
        if (shakeWanted == on) return@runOnUiThread
        shakeWanted = on
        updateShakeListener()
    }

    private fun pushSystemVolume() {
        getSystemService(AudioManager::class.java)?.let { Playback.publishSystemVolume(it) }
    }

    private fun notifyOutputsSoon() {
        Playback.nativeOutputsChanged()
        pushSystemVolume()
        for (delay in longArrayOf(350L, 1_200L, 2_500L)) {
            outputHandler.postDelayed({
                Playback.nativeOutputsChanged()
                pushSystemVolume()
            }, delay)
        }
    }

    private fun registerVolumeObserver() {
        val rx = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                val stream = intent.getIntExtra("android.media.EXTRA_VOLUME_STREAM_TYPE", -1)
                if (stream == -1 || stream == AudioManager.STREAM_MUSIC) pushSystemVolume()
            }
        }
        val filter = IntentFilter("android.media.VOLUME_CHANGED_ACTION")
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(rx, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            registerReceiver(rx, filter)
        }
        volumeReceiver = rx

        val obs = object : ContentObserver(outputHandler) {
            override fun onChange(selfChange: Boolean) = pushSystemVolume()
        }
        contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, obs)
        volumeObserver = obs
        pushSystemVolume()
    }

    private fun registerOutputObserver() {
        val am = getSystemService(AudioManager::class.java)
        val cb = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) = notifyOutputsSoon()
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) = notifyOutputsSoon()
        }
        am.registerAudioDeviceCallback(cb, outputHandler)
        outputCallback = cb

        val rx = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = notifyOutputsSoon()
        }
        val filter = IntentFilter().apply {
            addAction(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
            addAction(AudioManager.ACTION_HEADSET_PLUG)
            addAction(AudioManager.ACTION_HDMI_AUDIO_PLUG)
            addAction(BluetoothDevice.ACTION_ACL_CONNECTED)
            addAction(BluetoothDevice.ACTION_ACL_DISCONNECTED)
        }
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(rx, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            registerReceiver(rx, filter)
        }
        outputReceiver = rx
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        updateShakeListener()
        if (Playback.service == null) {
            runCatching { startForegroundService(Intent(this, DaemonService::class.java)) }
        }
        Playback.nativeOutputsChanged()
        pushSystemVolume()
    }

    override fun onPause() {
        resumed = false
        scanner.stop()
        updateShakeListener()
        super.onPause()
    }

    /** MilkDrop reads its presets and textures as files, where `viz_pm.rs` looks for them. Copied once. */
    private fun unpackMilkdrop() {
        val data = File(filesDir, "config/serafin")
        for ((from, to) in listOf("presets" to "presets/bundled", "textures" to "textures")) {
            val dir = File(data, to)
            if (dir.exists()) continue
            // Renamed into place when complete, so a copy cut short is redone.
            val tmp = File(data, "$from.tmp").apply { mkdirs() }
            for (name in assets.list(from).orEmpty()) {
                assets.open("$from/$name").use { i -> File(tmp, name).outputStream().use { i.copyTo(it) } }
            }
            dir.parentFile?.mkdirs()
            tmp.renameTo(dir)
        }
    }

    /** Persist UI prefs when leaving the foreground, before a recents swipe can kill the process without calling onDestroy. */
    override fun onStop() {
        Playback.nativeStop()
        super.onStop()
    }

    /** winit ignores onDestroy and NativeActivity then waits for the Rust thread to end, so tell it to leave its event loop first. */
    override fun onDestroy() {
        Login.current?.dismiss()
        resumed = false
        shakeWanted = false
        updateShakeListener()
        imeLayoutListener?.let { window.decorView.viewTreeObserver.removeOnGlobalLayoutListener(it) }
        imeLayoutListener = null
        outputCallback?.let { getSystemService(AudioManager::class.java).unregisterAudioDeviceCallback(it) }
        outputCallback = null
        outputReceiver?.let { runCatching { unregisterReceiver(it) } }
        outputReceiver = null
        volumeReceiver?.let { runCatching { unregisterReceiver(it) } }
        volumeReceiver = null
        volumeObserver?.let { runCatching { contentResolver.unregisterContentObserver(it) } }
        volumeObserver = null
        outputHandler.removeCallbacksAndMessages(null)
        // When Android made the next activity first, that one has already told this one's loop to end.
        if (newest === this) {
            newest = null
            Playback.nativeDestroy()
        }
        super.onDestroy()
    }

    private var back: OnBackInvokedCallback? = null

    private var cinemaFullscreen = false
    private var statusHidden = false
    private var navHidden = false

    @Suppress("DEPRECATION")
    private fun applySystemBars() {
        val status = cinemaFullscreen || statusHidden
        val nav = cinemaFullscreen || navHidden
        if (Build.VERSION.SDK_INT >= 30) {
            window.insetsController?.run {
                systemBarsBehavior = android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                val type = android.view.WindowInsets.Type.statusBars() to android.view.WindowInsets.Type.navigationBars()
                if (status) hide(type.first) else show(type.first)
                if (nav) hide(type.second) else show(type.second)
            }
        } else {
            val all = android.view.View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or android.view.View.SYSTEM_UI_FLAG_FULLSCREEN or android.view.View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
            val hidden = (if (status) android.view.View.SYSTEM_UI_FLAG_FULLSCREEN else 0) or (if (nav) android.view.View.SYSTEM_UI_FLAG_HIDE_NAVIGATION else 0)
            window.decorView.run { systemUiVisibility = (systemUiVisibility and all.inv()) or (if (hidden != 0) hidden or android.view.View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY else 0) }
        }
    }

    /** Rust: fullscreen video turns the screen on its side and hides the system bars, which a swipe from the edge brings back for a moment. */
    fun setFullscreen(on: Boolean) = runOnUiThread {
        cinemaFullscreen = on
        requestedOrientation = if (on) android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        applySystemBars()
    }

    /** Rust: hides the status bar and the navigation bar without locking orientation. */
    fun setBarsHidden(status: Boolean, nav: Boolean) = runOnUiThread {
        statusHidden = status
        navHidden = nav
        applySystemBars()
    }

    private var pipShape = 0

    private fun pipParams() = android.app.PictureInPictureParams.Builder().apply {
        if (pipShape > 0) setAspectRatio(android.util.Rational(pipShape, 1000))
        if (Build.VERSION.SDK_INT >= 31) setAutoEnterEnabled(pipShape > 0)
    }.build()

    /** Rust: the width of the video being watched for a height of 1000, or 0 when leaving the app should just leave. The media session puts the buttons on the window. */
    fun setPip(shape: Int) = runOnUiThread {
        pipShape = shape
        // Refused where the device has no picture-in-picture.
        runCatching { setPictureInPictureParams(pipParams()) }
    }

    /** Android 12 enters by itself. */
    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        if (Build.VERSION.SDK_INT < 31 && pipShape > 0) runCatching { enterPictureInPictureMode(pipParams()) }
    }

    override fun onPictureInPictureModeChanged(inPip: Boolean, config: android.content.res.Configuration) {
        super.onPictureInPictureModeChanged(inPip, config)
        Playback.nativePip(inPip)
    }

    /** Rust: keeps the screen on while a docked tablet or a fullscreen video plays. */
    fun setAwake(on: Boolean) = runOnUiThread {
        val keep = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        if (on) window.addFlags(keep) else window.clearFlags(keep)
    }

    /**
     * Rust: whether BACK has something in the app to close. Registered only then, so that otherwise the system takes the gesture with its own
     * back-to-home preview. The gesture's progress is Android 14+; 13 only says it happened, and older versions send the key.
     */
    fun setBack(on: Boolean) {
        if (Build.VERSION.SDK_INT < 33) return
        runOnUiThread {
            if (on == (back != null)) return@runOnUiThread
            back = if (on) {
                (if (Build.VERSION.SDK_INT < 34) OnBackInvokedCallback { Playback.nativeBack(2, 0f) } else object : OnBackAnimationCallback {
                    override fun onBackProgressed(backEvent: BackEvent) = Playback.nativeBack(0, backEvent.progress)
                    override fun onBackCancelled() = Playback.nativeBack(1, 0f)
                    override fun onBackInvoked() = Playback.nativeBack(2, 0f)
                }).also { onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, it) }
            } else {
                onBackInvokedDispatcher.unregisterOnBackInvokedCallback(back!!)
                null
            }
        }
    }

    /** Rust: the app icon picked in settings (0 flat, 1 metal, 2 fuzzy, 3 glass). Saved so the next launch starts with it. */
    fun setAppIcon(which: Int) {
        // commit, not apply: disabling the launching alias stops the process before an async write would land.
        getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putInt(APP_ICON, which).remove(NEXT_ICON).commit()
        applyAppIcon(this, which)
    }

    /** Rust: like [setAppIcon] but once the app has been swiped away, since the switch closes it. */
    fun planAppIcon(which: Int) = getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putInt(NEXT_ICON, which).apply()

    /** Rust, when BACK has nothing left to close: send the task to the background like a launcher-started app would. */
    fun minimize() = runOnUiThread { moveTaskToBack(true) }

    /** The system's BACK with nothing left to close. It only hides an app opened from its icon; opened any other way it would destroy the activity. */
    override fun finishAfterTransition() {
        moveTaskToBack(true)
    }

    /** Rust: `page` is the authorize link for services without a fixed one; `base` and `token` reach the daemon. */
    fun startLogin(service: String, page: String, base: String, token: String) {
        Login.state = 0
        runOnUiThread {
            Login.current?.let { it.dismiss(); Login.state = 0 }
            LoginPage(this, service, page, base, token)
        }
    }

    fun placeLogin(x: Int, y: Int, w: Int, h: Int, dy: Float, show: Boolean) = runOnUiThread { Login.current?.place(x, y, w, h, dy, show) }

    /** Rust: keeps the camera for scanning a pairing code going and says how it is doing, a constant of `Scan.kt`. */
    fun pollScan(ask: Boolean): Int = scanner.poll(ask)
    fun stopScan() = runOnUiThread { scanner.stop() }
    fun openAppSettings() = scanner.openSettings()

    /** Rust: hands the downloaded update to the system's installer, which asks for whatever it needs. False when it can't be shown now. */
    fun installUpdate(): Boolean = resumed && runCatching {
        val uri = android.net.Uri.Builder().scheme("content").authority("$packageName.images").appendPath(ImageProvider.UPDATE).build()
        startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, ImageProvider.APK).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK))
    }.isSuccess

    /** Rust: opens the theme file in a text editor, which may save to it. */
    fun openTheme(path: String): Boolean = runCatching {
        ImageProvider.theme = File(path)
        val uri = android.net.Uri.Builder().scheme("content").authority("$packageName.images").appendPath(ImageProvider.THEME).build()
        val access = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        // Editors differ in which of the two they answer to.
        runCatching { startActivity(Intent(Intent.ACTION_EDIT).setDataAndType(uri, "text/plain").addFlags(access)) }
            .recoverCatching { startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "text/plain").addFlags(access)) }.getOrThrow()
    }.isSuccess

    fun closeLogin() = runOnUiThread { Login.current?.dismiss() }

    fun loginHost(): String = Login.host

    fun loginState(): Int = Login.state

    /** Rust: the sign-in finished elsewhere or was dismissed; the sheet closes on seeing this. */
    fun finishLogin(ok: Boolean) {
        Login.state = if (ok) 1 else 2
    }

    /** Rust: tab-separated lines (`id\tkind\tform\tactive\tname`) of every available music output. */
    fun audioOutputs(): String = AudioRouting.encode(getSystemService(AudioManager::class.java))

    /** Rust: selects an Android AudioDeviceInfo id (`< 0` clears the explicit choice back to system default). */
    fun selectAudioOutput(id: Int) {
        AudioRouting.select(if (id < 0) null else id)
        Playback.nativeOutputsChanged()
        pushSystemVolume()
    }

    /** Rust: asks once per session for BLUETOOTH_CONNECT on Android 12+ so paired devices expose their form/name. */
    fun requestBluetoothPermission() = runOnUiThread {
        if (askedBt || Build.VERSION.SDK_INT < 31) return@runOnUiThread
        if (checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED) return@runOnUiThread
        askedBt = true
        requestPermissions(arrayOf(Manifest.permission.BLUETOOTH_CONNECT), 2)
    }

    /** Rust: the wallpaper's `system_accent1` tones 500, 200, 800, 700, 600, 0 and 100; empty before Android 12. */
    fun materialColors(): IntArray = if (Build.VERSION.SDK_INT < 31) IntArray(0) else intArrayOf(
        android.R.color.system_accent1_500, android.R.color.system_accent1_200, android.R.color.system_accent1_800, android.R.color.system_accent1_700,
        android.R.color.system_accent1_600, android.R.color.system_accent1_0, android.R.color.system_accent1_100,
    ).map { getColor(it) }.toIntArray()

    private var imeView: ImeView? = null

    /** Rust: a text field took focus. Its text and selection go to a hidden EditText that owns the keyboard, so the IME gets a real
     *  InputConnection (space-bar cursor drag, swipe-to-select on delete, paste, composing, suggestions). */
    fun imeOpen(text: String, start: Int, end: Int) = runOnUiThread {
        val v = imeView ?: ImeView(this).also { addContentView(it, android.widget.FrameLayout.LayoutParams(1, 1)); imeView = it }
        v.set(text, start, end)
        v.isFocusable = true
        v.isFocusableInTouchMode = true
        v.requestFocus()
        getSystemService(android.view.inputmethod.InputMethodManager::class.java).showSoftInput(v, 0)
    }

    /** Rust: where the focused field is, in pixels, so that the system's menu opens on it. */
    fun imePlace(x: Int, y: Int, w: Int, h: Int) = runOnUiThread {
        imeView?.layoutParams = android.widget.FrameLayout.LayoutParams(w, h).apply { leftMargin = x; topMargin = y }
    }

    /** Rust: the field was held. The view gets no real touches (the window's input is native), so it is given a long press of its own. */
    fun imeMenu() = runOnUiThread {
        val v = imeView ?: return@runOnUiThread
        v.post {
            val down = android.os.SystemClock.uptimeMillis()
            fun send(action: Int) = android.view.MotionEvent.obtain(down, android.os.SystemClock.uptimeMillis(), action, v.width / 2f, v.height / 2f, 0).let { v.dispatchTouchEvent(it); it.recycle() }
            send(android.view.MotionEvent.ACTION_DOWN)
            v.postDelayed({ send(android.view.MotionEvent.ACTION_UP) }, android.view.ViewConfiguration.getLongPressTimeout() + 50L)
        }
    }

    /** Rust: the field's text or selection changed on its side. */
    fun imeSet(text: String, start: Int, end: Int) = runOnUiThread { imeView?.set(text, start, end) }

    fun systemToast(text: String) = runOnUiThread {
        android.widget.Toast.makeText(this, text, android.widget.Toast.LENGTH_SHORT).show()
    }

    fun imeClose() = runOnUiThread {
        imeView?.let {
            // Not focusable while idle, or Android hands the focus straight back to the only view that can take it.
            it.isFocusable = false
            it.clearFocus()
            getSystemService(android.view.inputmethod.InputMethodManager::class.java).hideSoftInputFromWindow(it.windowToken, 0)
        }
    }

    fun copyText(text: String) = runOnUiThread {
        getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newPlainText(null, text))
    }

    /** Rust: triggers view haptic feedback (`0` heavy/long-press, `4` tick, `16` confirm, `26` notch/center detent, `27` subtle step detent). */
    fun performHaptic(kind: Int) {
        val code = when (kind) {
            27 -> if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_FREQUENT_TICK
                  else if (Build.VERSION.SDK_INT >= 27) HapticFeedbackConstants.TEXT_HANDLE_MOVE
                  else HapticFeedbackConstants.CLOCK_TICK
            26 -> if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_TICK
                  else HapticFeedbackConstants.CONTEXT_CLICK
            else -> kind
        }
        runCatching { window.decorView.performHapticFeedback(code) }
    }

    /** Rust, at sign-out: drops the session the service's sign-in pages left in the app's cookie jar (the desktop deletes its profile). */
    fun clearSession(service: String) = runOnUiThread { clearSiteCookies(service) }

    fun openCast() = runOnUiThread {
        val cast = Intent(android.provider.Settings.ACTION_CAST_SETTINGS)
        if (runCatching { startActivity(cast) }.isFailure) {
            if (Build.VERSION.SDK_INT < 34 || !MediaRouter2.getInstance(this).showSystemOutputSwitcher()) {
                runCatching { startActivity(Intent(android.provider.Settings.ACTION_BLUETOOTH_SETTINGS)) }
            }
        }
    }

    fun videoOpen(id: Int, url: String, token: String) = VideoDecoder.open(id, url, token)
    fun videoClose(id: Int) = VideoDecoder.close(id)

    private var picking: java.util.concurrent.CompletableFuture<String>? = null
    private var asking: java.util.concurrent.CompletableFuture<Boolean>? = null

    /** Rust, blocking on its own thread: whether the audio permission is granted, asking for it first. */
    fun askAudio(): Boolean {
        val perm = if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO else Manifest.permission.READ_EXTERNAL_STORAGE
        if (checkSelfPermission(perm) == PackageManager.PERMISSION_GRANTED) return true
        val ask = java.util.concurrent.CompletableFuture<Boolean>().also { asking = it }
        runOnUiThread { requestPermissions(arrayOf(perm), 1) }
        return ask.get()
    }

    /**
     * Rust, blocking on its own thread: the system picker for "folder" (a path under shared storage, which needs the audio permission to read) or
     * "image" (copied into the cache, since a content URI is no path). Returns "" when cancelled.
     */
    fun pickPath(kind: String): String {
        if (kind == "folder" && !askAudio()) return ""
        val reply = java.util.concurrent.CompletableFuture<String>().also { picking = it }
        runOnUiThread {
            val i = if (kind == "folder") Intent(Intent.ACTION_OPEN_DOCUMENT_TREE) else Intent(Intent.ACTION_GET_CONTENT).setType("image/*")
            startActivityForResult(i, 77)
        }
        return reply.get()
    }

    override fun onRequestPermissionsResult(code: Int, perms: Array<out String>, results: IntArray) {
        if (code == 0) Playback.republish()
        else if (code == 1) asking?.complete(results.firstOrNull() == PackageManager.PERMISSION_GRANTED)
        else if (code == 2) Playback.nativeOutputsChanged()
        else if (code == Scanner.REQUEST) scanner.answered(results)
        else super.onRequestPermissionsResult(code, perms, results)
    }

    @Deprecated("NativeActivity has no result API of its own")
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        if (code != 77) return super.onActivityResult(code, result, data)
        val uri = data?.data
        picking?.complete(when {
            result != RESULT_OK || uri == null -> ""
            android.provider.DocumentsContract.isTreeUri(uri) -> {
                // "primary:Music/x" is /storage/emulated/0/Music/x; "1234-ABCD:x" is /storage/1234-ABCD/x.
                val (vol, path) = android.provider.DocumentsContract.getTreeDocumentId(uri).split(":", limit = 2).let { it[0] to it.getOrElse(1) { "" } }
                File(if (vol == "primary") "/storage/emulated/0" else "/storage/$vol", path).path
            }
            else -> runCatching {
                File(cacheDir, "pick-${System.nanoTime()}").also { f -> contentResolver.openInputStream(uri)!!.use { i -> f.outputStream().use { o -> i.copyTo(o) } } }.path
            }.getOrDefault("")
        })
    }

    /** Rust: saves an image to Pictures/Serafin through MediaStore (API 29+) or public Pictures (API 26–28). */
    fun saveImage(name: String, bytes: ByteArray): Boolean = runCatching {
        if (Build.VERSION.SDK_INT >= 29) {
            val v = android.content.ContentValues().apply {
                put(android.provider.MediaStore.Images.Media.DISPLAY_NAME, name)
                put(android.provider.MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Serafin")
            }
            val uri = contentResolver.insert(android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, v)!!
            contentResolver.openOutputStream(uri)!!.use { it.write(bytes) }
        } else {
            @Suppress("DEPRECATION")
            val dir = File(android.os.Environment.getExternalStoragePublicDirectory(android.os.Environment.DIRECTORY_PICTURES), "Serafin").apply { mkdirs() }
            val file = File(dir, name).also { it.writeBytes(bytes) }
            android.media.MediaScannerConnection.scanFile(this, arrayOf(file.absolutePath), null, null)
        }
    }.isSuccess

    /** Rust: writes an image to cache and places its content URI on the clipboard. */
    fun copyImage(name: String, bytes: ByteArray): Boolean = runCatching {
        val dir = File(cacheDir, "clip").apply { mkdirs() }
        dir.listFiles()?.forEach { it.delete() }
        File(dir, name).writeBytes(bytes)
        val uri = android.net.Uri.Builder().scheme("content").authority("$packageName.images").appendPath(name).build()
        runOnUiThread {
            getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newUri(contentResolver, name, uri))
        }
    }.isSuccess
}

/** Serves cached clipboard images as read-only content URIs for ClipData.newUri, and the downloaded update to the installer. */
class ImageProvider : android.content.ContentProvider() {
    companion object {
        const val UPDATE = "Serafin.apk"
        const val APK = "application/vnd.android.package-archive"
        const val THEME = "theme.toml"
        @Volatile var theme: File? = null
    }

    /** `update.rs` puts the update beside the app's other caches. */
    private fun file(uri: android.net.Uri): File {
        val name = uri.lastPathSegment?.takeIf { !it.contains('/') && !it.contains("..") } ?: throw java.io.FileNotFoundException()
        val f = if (name == THEME) theme ?: throw java.io.FileNotFoundException(name) else if (name == UPDATE) File(context!!.filesDir, "config/serafin/cache/update/$name") else File(File(context!!.cacheDir, "clip"), name)
        return f.takeIf { it.isFile } ?: throw java.io.FileNotFoundException(name)
    }

    override fun onCreate() = true
    override fun getType(uri: android.net.Uri): String = when (uri.lastPathSegment?.substringAfterLast('.', "")?.lowercase()) {
        "png" -> "image/png"
        "webp" -> "image/webp"
        "apk" -> APK
        "toml" -> "text/plain"
        else -> "image/jpeg"
    }
    override fun openFile(uri: android.net.Uri, mode: String): android.os.ParcelFileDescriptor =
        // Only the theme file is ever written to, by an editor `openTheme` let in.
        android.os.ParcelFileDescriptor.open(file(uri), if (uri.lastPathSegment == THEME) android.os.ParcelFileDescriptor.parseMode(mode) else android.os.ParcelFileDescriptor.MODE_READ_ONLY)
    override fun query(uri: android.net.Uri, p: Array<out String>?, s: String?, a: Array<out String>?, o: String?): android.database.Cursor? {
        val f = runCatching { file(uri) }.getOrNull() ?: return null
        // Some makers' installers ask for these before they open the file.
        return android.database.MatrixCursor(arrayOf(android.provider.OpenableColumns.DISPLAY_NAME, android.provider.OpenableColumns.SIZE)).apply { addRow(arrayOf<Any>(f.name, f.length())) }
    }
    override fun insert(uri: android.net.Uri, v: android.content.ContentValues?) = null
    override fun delete(uri: android.net.Uri, s: String?, a: Array<out String>?) = 0
    override fun update(uri: android.net.Uri, v: android.content.ContentValues?, s: String?, a: Array<out String>?) = 0
}

/** What the media session and its notification show; the Rust player is the source of truth and is only mirrored here. */
object Playback {
    @Volatile var service: DaemonService? = null
    private var title = ""
    private var artist = ""
    private var album = ""
    private var cover = ""
    private var durationMs = 0L
    private var art: Bitmap? = null
    private var state = PlaybackState.STATE_NONE
    private var posMs = 0L

    // NativeActivity dlopens the library itself, which does not register it for JNI symbol lookup; loadLibrary does.
    init { System.loadLibrary("serafin_app") }

    /** Implemented in Rust (android.rs); queues the command for the UI thread. */
    @JvmStatic external fun nativeCommand(code: Int, arg: Float)

    /** Implemented in Rust (android.rs): clear any active Discord mobile session before the process is killed. */
    @JvmStatic external fun nativeClearDiscord()

    /** Implemented in Rust (android.rs): the activity is going to the background, so flush changed prefs to disk. */
    @JvmStatic external fun nativeStop()

    /** Implemented in Rust (android.rs): the system went over to dark or light. */
    @JvmStatic external fun nativeNight(on: Boolean)

    /** Implemented in Rust (android.rs): the activity is going away, so the UI thread must leave its loop. */
    @JvmStatic external fun nativeDestroy()
    @JvmStatic external fun nativeBack(phase: Int, progress: Float)
    @JvmStatic external fun nativeIme(px: Int)
    @JvmStatic external fun nativePip(on: Boolean)
    @JvmStatic external fun nativeShake()

    /** Implemented in Rust (android.rs): Android is asking the process to shed caches. */
    @JvmStatic external fun nativeTrimMemory(level: Int)

    /** Implemented in Rust (android.rs): a `serafin://pair/<code>` or `serafin://join/<invite>` link opened the app; pairing is confirmed in the UI, a join waits for the host's approval. */
    @JvmStatic external fun nativePairLink(uri: String)

    /** Implemented in Rust (android.rs): audio output devices or selection changed; invalidate cache and wake UI. */
    @JvmStatic external fun nativeOutputsChanged()

    /** Implemented in Rust (android.rs): Android's STREAM_MUSIC volume or range changed. */
    @JvmStatic external fun nativeVolumeChanged(volume: Float, span: Int)

    private var lastVol = -1f
    private var lastSpan = -1

    fun packSystemVolume(am: AudioManager): Int {
        val min = if (Build.VERSION.SDK_INT >= 28) am.getStreamMinVolume(AudioManager.STREAM_MUSIC) else 0
        val max = am.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        val span = (max - min).coerceAtLeast(1)
        val cur = (am.getStreamVolume(AudioManager.STREAM_MUSIC) - min).coerceIn(0, span)
        return (cur shl 16) or (span and 0xFFFF)
    }

    fun packAndRecordSystemVolume(am: AudioManager): Int {
        val packed = packSystemVolume(am)
        val span = (packed and 0xFFFF).coerceAtLeast(1)
        val vol = ((packed ushr 16).toFloat() / span.toFloat()).coerceIn(0f, 1f)
        synchronized(this) { lastVol = vol; lastSpan = span }
        return packed
    }

    fun publishSystemVolume(am: AudioManager) {
        val packed = packSystemVolume(am)
        val span = (packed and 0xFFFF).coerceAtLeast(1)
        val vol = ((packed ushr 16).toFloat() / span.toFloat()).coerceIn(0f, 1f)
        val changed = synchronized(this) {
            if (vol == lastVol && span == lastSpan) false
            else { lastVol = vol; lastSpan = span; true }
        }
        if (changed) nativeVolumeChanged(vol, span)
    }

    @Synchronized fun setMetadata(title: String, artist: String, album: String, cover: String, durationMs: Long) {
        this.title = title; this.artist = artist; this.album = album; this.durationMs = durationMs
        if (cover != this.cover) {
            this.cover = cover
            art = null
            if (cover.startsWith("http")) thread { fetchArt(cover) }
        }
        publish()
    }

    private fun fetchArt(url: String) {
        val bmp = runCatching {
            val bytes = URL(url).openStream().use { it.readBytes() }
            val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
            var sample = 1
            val longest = maxOf(opts.outWidth, opts.outHeight)
            while (longest / sample > 256) sample *= 2
            opts.inJustDecodeBounds = false
            opts.inSampleSize = sample
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
        }.getOrNull() ?: return
        synchronized(this) {
            if (url == cover) { art = bmp; publish() }
        }
    }

    @Synchronized fun clearArt(force: Boolean = false) {
        if (!force && state == PlaybackState.STATE_PLAYING) return
        if (art == null && cover.isEmpty()) return
        art = null
        cover = ""
        publish()
    }

    @Synchronized fun setPlayback(state: Int, posMs: Long) {
        this.state = when (state) { 2 -> PlaybackState.STATE_PLAYING; 1 -> PlaybackState.STATE_PAUSED; else -> PlaybackState.STATE_STOPPED }
        this.posMs = posMs
        val playing = this.state == PlaybackState.STATE_PLAYING
        service?.setWakeLock(playing)
        if (playing) takeFocus() else if (!resumeOnGain) dropFocus()
        publish()
    }

    private var focus: AudioFocusRequest? = null
    private var held = false
    private var resumeOnGain = false

    // Another app (a video, a call) taking audio focus pauses the music; a short interruption resumes it when focus comes back.
    private val onFocus = AudioManager.OnAudioFocusChangeListener { change ->
        synchronized(this) {
            when (change) {
                AudioManager.AUDIOFOCUS_GAIN -> {
                    held = true
                    if (resumeOnGain) { resumeOnGain = false; nativeCommand(PLAY, 0f) }
                }
                AudioManager.AUDIOFOCUS_LOSS -> { held = false; resumeOnGain = false; nativeCommand(PAUSE, 0f) }
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> { held = false; resumeOnGain = state == PlaybackState.STATE_PLAYING; nativeCommand(PAUSE, 0f) }
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {}
            }
        }
    }

    /** The headphones or speaker went away. Android holds the reroute to the phone's speaker for a second so this lands first. */
    @Synchronized fun becomingNoisy() {
        resumeOnGain = false // a call ending afterwards must not resume on the speaker
        nativeCommand(NOISY, 0f)
        if (state != PlaybackState.STATE_PLAYING) dropFocus()
    }

    private fun takeFocus() {
        resumeOnGain = false
        val svc = service
        if (held || svc == null) return
        val req = focus ?: AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setOnAudioFocusChangeListener(onFocus).build().also { focus = it }
        val res = svc.getSystemService(AudioManager::class.java).requestAudioFocus(req)
        held = res == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        if (res == AudioManager.AUDIOFOCUS_REQUEST_FAILED) nativeCommand(PAUSE, 0f) // e.g. during a call
    }

    private fun dropFocus() {
        val req = focus ?: return
        focus = null
        held = false
        service?.getSystemService(AudioManager::class.java)?.abandonAudioFocusRequest(req)
    }

    @Synchronized fun attach(svc: DaemonService) {
        service = svc
        runCatching {
            svc.getSystemService(NotificationManager::class.java)
                ?.createNotificationChannel(NotificationChannel("playback", "Playback", NotificationManager.IMPORTANCE_LOW))
        }
        if (title.isNotEmpty() || (state != PlaybackState.STATE_NONE && state != PlaybackState.STATE_STOPPED)) {
            publish()
        }
    }

    @Synchronized fun detach(svc: DaemonService) {
        if (service === svc) service = null
    }

    @Synchronized fun currentNotification(svc: DaemonService): Notification =
        svc.notification(title, artist, art, state == PlaybackState.STATE_PLAYING)

    @Synchronized fun republish() {
        publish()
    }

    private fun publish() {
        val svc = service ?: return
        runCatching {
            val s = svc.session
            s.setMetadata(MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title).putString(MediaMetadata.METADATA_KEY_ARTIST, artist).putString(MediaMetadata.METADATA_KEY_ALBUM, album)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs).putBitmap(MediaMetadata.METADATA_KEY_ART, art).build())
            s.setPlaybackState(PlaybackState.Builder().setState(state, posMs, if (state == PlaybackState.STATE_PLAYING) 1f else 0f)
                .setActions(PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SEEK_TO).build())
            s.isActive = state != PlaybackState.STATE_NONE && state != PlaybackState.STATE_STOPPED
        }
        runCatching {
            val nm = svc.getSystemService(NotificationManager::class.java)
            nm?.createNotificationChannel(NotificationChannel("playback", "Playback", NotificationManager.IMPORTANCE_LOW))
            val notif = svc.notification(title, artist, art, state == PlaybackState.STATE_PLAYING)
            if (state == PlaybackState.STATE_PLAYING) svc.ensureForeground(notif)
            nm?.notify(1, notif)
        }
    }
}

/** A foreground service keeps playback alive when the screen is off. */
class DaemonService : Service() {
    lateinit var session: MediaSession
    private var wakeLock: PowerManager.WakeLock? = null

    fun setWakeLock(held: Boolean) {
        val wl = wakeLock ?: return
        synchronized(wl) {
            if (held && !wl.isHeld) wl.acquire()
            else if (!held && wl.isHeld) wl.release()
        }
    }

    // On the service, not the activity: playback outlives the screen.
    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) Playback.becomingNoisy()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    /** Swiped from recents: stop playback and end the process, so the next launch is a cold start. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        runCatching { Playback.nativeClearDiscord() }
        val prefs = getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        prefs.getInt(NEXT_ICON, -1).takeIf { it >= 0 }?.let {
            prefs.edit().putInt(APP_ICON, it).remove(NEXT_ICON).commit()
            applyAppIcon(this, it)
        }
        stopSelf()
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    override fun onCreate() {
        super.onCreate()
        wakeLock = getSystemService(PowerManager::class.java)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Serafin::Playback")
            ?.apply { setReferenceCounted(false) }
        session = MediaSession(this, "Serafin").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() = Playback.nativeCommand(PLAY, 0f)
                override fun onPause() = Playback.nativeCommand(PAUSE, 0f)
                override fun onStop() = Playback.nativeCommand(PAUSE, 0f)
                override fun onSkipToNext() = Playback.nativeCommand(NEXT, 0f)
                override fun onSkipToPrevious() = Playback.nativeCommand(PREV, 0f)
                override fun onSeekTo(pos: Long) = Playback.nativeCommand(SEEK, pos / 1000f)
            })
        }
        registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        Playback.attach(this)
    }

    override fun onDestroy() {
        setWakeLock(false)
        unregisterReceiver(noisy)
        Playback.detach(this)
        session.release()
        super.onDestroy()
    }

    fun ensureForeground(notif: Notification) {
        runCatching {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(1, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            } else {
                startForeground(1, notif)
            }
        }
    }

    private fun action(icon: Int, label: String, code: Int): Notification.Action {
        val pi = PendingIntent.getService(this, code, Intent(this, DaemonService::class.java).setAction("cmd").putExtra("code", code), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        return Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this, icon), label, pi).build()
    }

    fun notification(title: String, artist: String, art: Bitmap?, playing: Boolean): Notification =
        Notification.Builder(this, "playback").setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(title.ifEmpty { "Serafin" }).setContentText(artist).setLargeIcon(art).setOngoing(playing)
            .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, SerafinActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
            .addAction(action(android.R.drawable.ic_media_previous, "Previous", PREV))
            .addAction(if (playing) action(android.R.drawable.ic_media_pause, "Pause", PAUSE) else action(android.R.drawable.ic_media_play, "Play", PLAY))
            .addAction(action(android.R.drawable.ic_media_next, "Next", NEXT))
            .setStyle(Notification.MediaStyle().setMediaSession(session.sessionToken).setShowActionsInCompactView(0, 1, 2)).build()

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == "cmd") Playback.nativeCommand(intent.getIntExtra("code", PAUSE), 0f)
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel("playback", "Playback", NotificationManager.IMPORTANCE_LOW))
        val notif = Playback.currentNotification(this)
        ensureForeground(notif)
        return START_NOT_STICKY // a restart with no activity would have nothing to play
    }
}

/** Implemented in Rust (ime.rs). */
object Ime {
    init { System.loadLibrary("serafin_app") }
    @JvmStatic external fun nativeState(text: String, start: Int, end: Int)
    /** An editor action from the keyboard's action key, or -1 when back dismissed the keyboard. */
    @JvmStatic external fun nativeAction(code: Int)
}

/** The keyboard's side of a text field drawn by the Rust UI: invisible, one pixel, and the only thing the IME talks to. */
class ImeView(context: Context) : android.widget.EditText(context) {
    private var quiet = false
    private var ready = false

    init {
        background = null
        setPadding(0, 0, 0, 0)
        setTextColor(android.graphics.Color.TRANSPARENT)
        isCursorVisible = false
        setSingleLine()
        inputType = android.text.InputType.TYPE_CLASS_TEXT
        imeOptions = android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH or android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI or android.view.inputmethod.EditorInfo.IME_FLAG_NO_FULLSCREEN
        isFocusableInTouchMode = true
        addTextChangedListener(object : android.text.TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, st: Int, c: Int, a: Int) {}
            override fun onTextChanged(s: CharSequence?, st: Int, b: Int, c: Int) {}
            override fun afterTextChanged(s: android.text.Editable?) = report()
        })
        ready = true
    }

    private fun report() {
        if (ready && !quiet) Ime.nativeState(text.toString(), selectionStart.coerceAtLeast(0), selectionEnd.coerceAtLeast(0))
    }

    override fun onSelectionChanged(selStart: Int, selEnd: Int) {
        super.onSelectionChanged(selStart, selEnd)
        report()
    }

    /** Replaces the contents without echoing them back to Rust. */
    fun set(t: String, start: Int, end: Int) {
        quiet = true
        if (text.toString() != t) setText(t)
        setSelection(start.coerceIn(0, length()), end.coerceIn(0, length()))
        quiet = false
    }

    override fun onEditorAction(actionCode: Int) = Ime.nativeAction(actionCode)

    override fun onKeyPreIme(keyCode: Int, event: android.view.KeyEvent): Boolean {
        if (keyCode == android.view.KeyEvent.KEYCODE_BACK && event.action == android.view.KeyEvent.ACTION_UP) Ime.nativeAction(-1)
        return super.onKeyPreIme(keyCode, event)
    }
}
