package fish.aveline.serafin

import android.Manifest
import android.app.NativeActivity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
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
import android.os.IBinder
import android.window.BackEvent
import android.window.OnBackAnimationCallback
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import com.metrolist.music.utils.AppContext
import dev.metrolist.desktop.PoToken
import dev.metrolist.desktop.startDaemon
import java.io.File
import java.net.URL
import kotlin.concurrent.thread

/** Where the Rust side looks for the daemon's `{"port":..,"token":..}` handshake; matches `backend::data_dir()` plus `daemon.json`. */
private fun handshake(dir: File) = File(dir, "config/serafin/daemon.json")

/** Command codes shared with `android.rs`. */
private const val PLAY = 0
private const val PAUSE = 1
private const val NEXT = 3
private const val PREV = 4
private const val SEEK = 5

/**
 * Tells every part of the process (Rust, the daemon) where the bundled Spotify helper lives. It also takes the calls Rust makes while no
 * activity exists (the player keeps running after the task is swiped away), which is why they are not on [SerafinActivity].
 */
class SerafinApp : android.app.Application() {
    override fun onCreate() {
        super.onCreate()
        android.system.Os.setenv("SERAFIN_LOGIN_HELPER", File(applicationInfo.nativeLibraryDir, "libserafin_login.so").path, true)
    }

    // Called from Rust over JNI (android.rs), on its own thread.
    fun setMetadata(title: String, artist: String, album: String, cover: String, durationMs: Long) = Playback.setMetadata(title, artist, album, cover, durationMs)
    fun setPlayback(state: Int, posMs: Long) = Playback.setPlayback(state, posMs)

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

/** The Rust UI is a NativeActivity; this starts the daemon service and relays what the player shows to the media session. */
class SerafinActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // A stale file would point the UI at a dead port, but the daemon outlives the activity: deleting its live handshake would hang the reopened UI.
        if (!Playback.daemonUp) handshake(filesDir).delete()
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0) // without it the media card is not shown
        }
        startForegroundService(Intent(this, DaemonService::class.java))
        thread { unpackMilkdrop() }
        super.onCreate(savedInstanceState)
        // Without a request Android renders a GL app at 60 Hz even on a 120 Hz panel: ask for the fastest mode of the current resolution.
        @Suppress("DEPRECATION")
        val cur = windowManager.defaultDisplay.mode
        windowManager.defaultDisplay.supportedModes.filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }.maxByOrNull { it.refreshRate }?.let { best ->
            window.attributes = window.attributes.also { it.preferredDisplayModeId = best.modeId; it.preferredRefreshRate = best.refreshRate }
        }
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

    /** winit ignores onDestroy and NativeActivity then waits for the Rust thread to end, so tell it to leave its event loop first. */
    override fun onDestroy() {
        Playback.nativeDestroy()
        super.onDestroy()
    }

    private var back: OnBackInvokedCallback? = null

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

    /** Rust, when BACK has nothing left to close: send the task to the background like a launcher-started app would. */
    fun minimize() = runOnUiThread { moveTaskToBack(true) }

    fun startLogin(service: String, url: String, token: String) {
        Login.state = 0
        startActivity(Intent(this, LoginActivity::class.java).putExtra("service", service).putExtra("url", url).putExtra("token", token))
    }

    fun loginState(): Int = Login.state

    /** Rust: the Spotify helper finished, so close the sign-in page. */
    fun finishLogin(ok: Boolean) {
        Login.state = if (ok) 1 else 2
        Login.current?.let { a -> a.runOnUiThread { a.finish() } }
    }

    /** Rust: the name of the headset or speaker media plays on, "" for the phone itself. */
    fun outputName(): String {
        val am = getSystemService(AudioManager::class.java)
        val devices = if (Build.VERSION.SDK_INT >= 33) {
            am.getAudioDevicesForAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build())
        } else {
            am.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
        }
        val phone = setOf(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, AudioDeviceInfo.TYPE_TELEPHONY)
        val d = devices.firstOrNull { it.type !in phone } ?: return ""
        return when (d.type) {
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET -> "Wired headphones"
            else -> d.productName.toString()
        }
    }

    /** Rust: the wallpaper's `system_accent1` tones 500, 200, 800, 700, 600, 0 and 100; empty before Android 12. */
    fun materialColors(): IntArray = if (Build.VERSION.SDK_INT < 31) IntArray(0) else intArrayOf(
        android.R.color.system_accent1_500, android.R.color.system_accent1_200, android.R.color.system_accent1_800, android.R.color.system_accent1_700,
        android.R.color.system_accent1_600, android.R.color.system_accent1_0, android.R.color.system_accent1_100,
    ).map { getColor(it) }.toIntArray()

    fun copyText(text: String) = runOnUiThread {
        getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newPlainText(null, text))
    }

    fun outputSwitcher() = runOnUiThread {
        if (Build.VERSION.SDK_INT < 34 || !MediaRouter2.getInstance(this).showSystemOutputSwitcher()) {
            startActivity(Intent(android.provider.Settings.ACTION_BLUETOOTH_SETTINGS))
        }
    }

    fun openUrl(url: String) = startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)))

    fun videoOpen(id: Int, url: String, token: String) = VideoDecoder.open(id, url, token)
    fun videoClose(id: Int) = VideoDecoder.close(id)

    private var picking: java.util.concurrent.CompletableFuture<String>? = null
    private var asking: java.util.concurrent.CompletableFuture<Boolean>? = null

    /**
     * Rust, blocking on its own thread: the system picker for "folder" (a path under shared storage, which needs the audio permission to read) or
     * "image" (copied into the cache, since a content URI is no path). Returns "" when cancelled.
     */
    fun pickPath(kind: String): String {
        val perm = if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO else Manifest.permission.READ_EXTERNAL_STORAGE
        if (kind == "folder" && checkSelfPermission(perm) != PackageManager.PERMISSION_GRANTED) {
            val ask = java.util.concurrent.CompletableFuture<Boolean>().also { asking = it }
            runOnUiThread { requestPermissions(arrayOf(perm), 1) }
            if (!ask.get()) return ""
        }
        val reply = java.util.concurrent.CompletableFuture<String>().also { picking = it }
        runOnUiThread {
            val i = if (kind == "folder") Intent(Intent.ACTION_OPEN_DOCUMENT_TREE) else Intent(Intent.ACTION_GET_CONTENT).setType("image/*")
            startActivityForResult(i, 77)
        }
        return reply.get()
    }

    override fun onRequestPermissionsResult(code: Int, perms: Array<out String>, results: IntArray) {
        if (code == 1) asking?.complete(results.firstOrNull() == PackageManager.PERMISSION_GRANTED)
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

    /** Rust: saves an image to Pictures/Serafin through MediaStore (no permission needed from Android 10). */
    fun saveImage(name: String, bytes: ByteArray): Boolean = runCatching {
        check(Build.VERSION.SDK_INT >= 29) { "needs Android 10" }
        val v = android.content.ContentValues().apply {
            put(android.provider.MediaStore.Images.Media.DISPLAY_NAME, name)
            put(android.provider.MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Serafin")
        }
        val uri = contentResolver.insert(android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, v)!!
        contentResolver.openOutputStream(uri)!!.use { it.write(bytes) }
    }.isSuccess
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

    /** Implemented in Rust (android.rs): the activity is going away, so the UI thread must leave its loop. */
    @JvmStatic external fun nativeDestroy()
    @JvmStatic external fun nativeBack(phase: Int, progress: Float)

    /** True once the daemon thread has been started in this process. */
    @Volatile var daemonUp = false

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
        val bmp = runCatching { URL(url).openStream().use(BitmapFactory::decodeStream) }.getOrNull() ?: return
        synchronized(this) {
            if (url == cover) { art = bmp; publish() }
        }
    }

    @Synchronized fun setPlayback(state: Int, posMs: Long) {
        this.state = when (state) { 2 -> PlaybackState.STATE_PLAYING; 1 -> PlaybackState.STATE_PAUSED; else -> PlaybackState.STATE_STOPPED }
        this.posMs = posMs
        if (this.state == PlaybackState.STATE_PLAYING) takeFocus() else if (!resumeOnGain) dropFocus()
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
                else -> { held = false; resumeOnGain = state == PlaybackState.STATE_PLAYING; nativeCommand(PAUSE, 0f) }
            }
        }
    }

    private fun takeFocus() {
        resumeOnGain = false
        val svc = service
        if (held || svc == null) return
        val req = focus ?: AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setOnAudioFocusChangeListener(onFocus).build().also { focus = it }
        held = svc.getSystemService(AudioManager::class.java).requestAudioFocus(req) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        if (!held) nativeCommand(PAUSE, 0f) // e.g. during a call
    }

    private fun dropFocus() {
        val req = focus ?: return
        focus = null
        held = false
        service?.getSystemService(AudioManager::class.java)?.abandonAudioFocusRequest(req)
    }

    private fun publish() {
        val svc = service ?: return
        val s = svc.session
        s.setMetadata(MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title).putString(MediaMetadata.METADATA_KEY_ARTIST, artist).putString(MediaMetadata.METADATA_KEY_ALBUM, album)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs).putBitmap(MediaMetadata.METADATA_KEY_ART, art).build())
        s.setPlaybackState(PlaybackState.Builder().setState(state, posMs, if (state == PlaybackState.STATE_PLAYING) 1f else 0f)
            .setActions(PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SEEK_TO).build())
        s.isActive = state != PlaybackState.STATE_NONE && state != PlaybackState.STATE_STOPPED
        svc.getSystemService(NotificationManager::class.java).notify(1, svc.notification(title, artist, art, state == PlaybackState.STATE_PLAYING))
    }
}

/** Hosts the Kotlin daemon in-process. A foreground service also keeps playback alive when the screen is off. */
class DaemonService : Service() {
    private var started = false
    lateinit var session: MediaSession

    override fun onBind(intent: Intent?): IBinder? = null

    /** Swiped from recents: stop playback and take the daemon down with the process, so the next launch is a cold start. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        stopSelf()
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    override fun onCreate() {
        super.onCreate()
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
        Playback.service = this
    }

    override fun onDestroy() {
        Playback.service = null
        session.release()
        super.onDestroy()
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
        startForeground(1, notification("", "", null, false), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        if (!started) {
            started = true
            thread(name = "daemon") {
                val dir = File(filesDir, "config/serafin").also { it.mkdirs() }
                System.setProperty("metrolist.dataDir", dir.path)
                AppContext.context = applicationContext
                AppContext.connectivity = getSystemService(ConnectivityManager::class.java)
                timber.log.Timber.enabled = true // goes to logcat as System.err; debug builds only for now
                PoToken.openPage = { html -> WebViewPage.open(applicationContext, html) }
                dev.metrolist.desktop.WebTask.run = { u, s, r, t -> webTask(applicationContext, u, s, r, t) }
                val (port, token) = startDaemon()
                val tmp = File(dir, "daemon.json.tmp")
                tmp.writeText("""{"port":$port,"token":"$token"}""")
                tmp.renameTo(handshake(filesDir))
                Playback.daemonUp = true
            }
        }
        return START_NOT_STICKY // a restart with no activity would bring up a daemon nothing talks to
    }
}
