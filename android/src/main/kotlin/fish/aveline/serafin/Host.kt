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
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.ConnectivityManager
import android.os.Build
import android.os.Bundle
import android.os.IBinder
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

/** Tells every part of the process (Rust, the daemon) where the bundled Spotify helper lives. */
class SerafinApp : android.app.Application() {
    override fun onCreate() {
        super.onCreate()
        android.system.Os.setenv("SERAFIN_LOGIN_HELPER", File(applicationInfo.nativeLibraryDir, "libserafin_login.so").path, true)
    }
}

/** The Rust UI is a NativeActivity; this starts the daemon service and relays what the player shows to the media session. */
class SerafinActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        handshake(filesDir).delete() // a stale file would point the UI at a dead port
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0) // without it the media card is not shown
        }
        startForegroundService(Intent(this, DaemonService::class.java))
        super.onCreate(savedInstanceState)
    }

    // Called from Rust over JNI (android.rs), on its own thread.
    fun setMetadata(title: String, artist: String, album: String, cover: String, durationMs: Long) = Playback.setMetadata(title, artist, album, cover, durationMs)
    fun setPlayback(state: Int, posMs: Long) = Playback.setPlayback(state, posMs)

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

    fun openUrl(url: String) = startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)))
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
        publish()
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
            }
        }
        return START_STICKY
    }
}
