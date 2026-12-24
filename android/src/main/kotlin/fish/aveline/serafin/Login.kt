package fish.aveline.serafin

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.Outline
import android.graphics.PixelFormat
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewOutlineProvider
import android.view.WindowInsets
import android.view.WindowManager
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/** Outcome of the running sign-in, polled by the Rust side (`backend::sign_in`): 0 running, 1 done, 2 cancelled or failed. */
object Login {
    @Volatile var state = 0
    /** The site the page is on, shown above it. */
    @Volatile var host = ""
    @Volatile var current: LoginPage? = null
}

private const val YT_START = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F"
private const val SC_START = "https://soundcloud.com/signin"
private const val SC_UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
private const val YT_JS = "JSON.stringify({v:(window.ytcfg&&ytcfg.get('VISITOR_DATA'))||null,d:(window.ytcfg&&ytcfg.get('DATASYNC_ID'))||null,l:(window.ytcfg&&ytcfg.get('LOGGED_IN'))||false})"

private val SC_HOSTS = listOf(
    "https://soundcloud.com",
    "https://m.soundcloud.com",
    "https://www.soundcloud.com",
    "https://secure.soundcloud.com",
    "https://api-v2.soundcloud.com",
    "https://api-auth.soundcloud.com",
)

/**
 * Pages that hold a service's sign-in session in the app's WebView cookie jar. The jar outlives both activities, so without
 * dropping these a signed-out app opens the service already signed in as the last account and posts it straight back.
 * Only the service being signed in or out is touched: SoundCloud's in-page likes run on the session Sign-in left there.
 */
private val SESSIONS = mapOf(
    "youtube" to listOf("https://music.youtube.com", "https://www.youtube.com", "https://accounts.google.com", "https://www.google.com"),
    "soundcloud" to SC_HOSTS,
    "spotify" to listOf("https://open.spotify.com", "https://accounts.spotify.com", "https://www.spotify.com"),
)

/** Expires every cookie the sign-in pages of [service] left behind. Main thread: the jar is WebView state. */
fun clearSiteCookies(service: String) {
    val jar = CookieManager.getInstance()
    for (url in SESSIONS[service].orEmpty()) {
        val host = url.substringAfter("://")
        val site = host.split('.').takeLast(2).joinToString(".")
        for (pair in jar.getCookie(url).orEmpty().split(';')) {
            val name = pair.substringBefore('=').trim()
            if (name.isEmpty()) continue
            // A cookie is host-only or belongs to the domain, and may have been set with any path: expire every variant.
            // `Secure` so Google's `__Secure-`-prefixed session cookies are accepted as expired rather than rejected.
            for (domain in listOf("", "domain=$host", "domain=.$host", "domain=$site", "domain=.$site")) {
                jar.setCookie(url, "$name=; Max-Age=0; path=/; Secure" + if (domain.isEmpty()) "" else "; $domain")
            }
        }
    }
    jar.flush()
}

/**
 * The service's own sign-in page in a WebView, over the glass sheet the Rust side draws (`phone/login_sheet.rs`), which also moves it. The
 * credentials go from here straight to the daemon (`/auth/youtube`, `/auth/soundcloud`, `/listenbrainz/auth/finish`) and never pass through
 * the Rust UI. A NativeActivity's own views are never drawn, so the page has a window of its own.
 */
@SuppressLint("SetJavaScriptEnabled")
class LoginPage(private val act: SerafinActivity, private val service: String, page: String, private val base: String, private val token: String) {
    private val main = Handler(Looper.getMainLooper())
    private val posted = AtomicBoolean(false)
    private val rejected = ConcurrentHashMap.newKeySet<String>()
    private val web = WebView(act)
    private var loaded = false
    private var shown = false
    private var wanted = false
    private var gone = false
    private val back: Any? = if (Build.VERSION.SDK_INT >= 33) OnBackInvokedCallback { Playback.nativeBack(2, 0f) } else null

    private val root = object : FrameLayout(act) {
        override fun dispatchKeyEvent(e: KeyEvent): Boolean {
            if (e.keyCode != KeyEvent.KEYCODE_BACK) return super.dispatchKeyEvent(e)
            if (e.action == KeyEvent.ACTION_UP && !e.isCanceled) Playback.nativeBack(2, 0f)
            return true
        }

        override fun onAttachedToWindow() {
            super.onAttachedToWindow()
            if (Build.VERSION.SDK_INT >= 33) findOnBackInvokedDispatcher()?.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, back as OnBackInvokedCallback)
        }
    }

    @Suppress("DEPRECATION")
    private val params = WindowManager.LayoutParams(
        1, 1, WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
        WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
            WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
        PixelFormat.TRANSLUCENT,
    ).apply {
        gravity = Gravity.TOP or Gravity.LEFT
        token = act.window.decorView.windowToken
        if (Build.VERSION.SDK_INT >= 30) setFitInsetsTypes(0)
        // The page shrinks by the inset below instead; before Android 11 the window has to.
        softInputMode = if (Build.VERSION.SDK_INT >= 30) WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING else WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
    }

    init {
        Login.host = ""
        Login.current = this
        val round = 18 * act.resources.displayMetrics.density
        web.apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            if (service == "soundcloud") {
                // Mobile UAs redirect to m.soundcloud.com (which differs from the desktop OAuth cookie flow) and `; wv)` is blocked by Google OAuth.
                settings.userAgentString = SC_UA
                settings.useWideViewPort = true
                settings.loadWithOverviewMode = true
            }
            clipToOutline = true
            outlineProvider = object : ViewOutlineProvider() {
                override fun getOutline(v: View, o: Outline) = o.setRoundRect(0, 0, v.width, v.height, round)
            }
            alpha = 0f
        }
        root.addView(web, FrameLayout.LayoutParams(-1, -1))
        if (Build.VERSION.SDK_INT >= 30) root.setOnApplyWindowInsetsListener { v, insets ->
            v.setPadding(0, 0, 0, insets.getInsets(WindowInsets.Type.ime()).bottom)
            insets
        }
        CookieManager.getInstance().apply {
            setAcceptCookie(true)
            setAcceptThirdPartyCookies(web, true)
        }
        // Start logged out, whatever the last account left in the jar.
        clearSiteCookies(service)
        val host = if (service == "youtube") "https://music.youtube.com" else "https://soundcloud.com"
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean = catchReply(request.url)

            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                Login.host = android.net.Uri.parse(url).host.orEmpty()
            }

            override fun onPageCommitVisible(view: WebView, url: String) {
                loaded = true
                fade()
            }

            override fun onPageFinished(view: WebView, url: String) {
                loaded = true
                fade()
                if (service == "youtube" && url.startsWith(host)) readYouTube(host)
                if (service == "soundcloud") checkSoundCloud(url)
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                if (catchReply(request.url)) return WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))
                if (service == "soundcloud" && !posted.get() && request.url.host?.endsWith("soundcloud.com") == true) {
                    val auth = request.requestHeaders.entries.firstOrNull { it.key.equals("Authorization", ignoreCase = true) }?.value?.trim()
                    if (auth != null && auth.startsWith("OAuth ", ignoreCase = true)) {
                        val tok = auth.substring(6).trim()
                        if (tok.isNotEmpty()) submitSoundCloud(tok)
                    }
                }
                return null
            }
        }
        // Spotify, Last.fm and ListenBrainz: `page` is the authorize link. Spotify then redirects to the helper's localhost listener, which
        // this same WebView loads; ListenBrainz's redirect is caught here, as Android has no HTTP server class for the daemon to listen with.
        web.loadUrl(when (service) { "youtube" -> YT_START; "soundcloud" -> SC_START; else -> page })
        // SoundCloud is a single-page app: sign-in changes the page without a load event, so look for the cookie on a timer.
        if (service == "soundcloud") watchSoundCloud()
    }

    /** The page's place in window pixels when the sheet is at rest, and how far below that it is now. */
    fun place(x: Int, y: Int, w: Int, h: Int, dy: Float, show: Boolean) {
        if (gone || act.isFinishing || act.isDestroyed) return
        val moved = params.x != x || params.y != y || params.width != w || params.height != h
        params.x = x; params.y = y; params.width = w; params.height = h
        runCatching {
            if (root.parent == null) act.windowManager.addView(root, params) else if (moved) act.windowManager.updateViewLayout(root, params)
        }.onFailure { Log.w("SerafinLogin", "can't place the page: $it") }
        root.translationY = dy
        wanted = show
        fade()
    }

    private fun fade() {
        val on = wanted && loaded
        if (on == shown) return
        shown = on
        web.animate().alpha(if (on) 1f else 0f).setDuration(if (on) 200 else 100).start()
    }

    /** ListenBrainz sends the browser back to a localhost address with the outcome in its query. */
    private fun catchReply(url: android.net.Uri): Boolean {
        if (service != "listenbrainz" || url.host != "127.0.0.1" || url.path != "/callback") return false
        post("/listenbrainz/auth/finish", JSONObject().put("query", url.encodedQuery.orEmpty()), onReject = { Login.state = 2 })
        return true
    }

    fun dismiss() {
        if (gone) return
        gone = true
        main.removeCallbacksAndMessages(null)
        if (Login.current === this) Login.current = null
        if (Login.state == 0) Login.state = 2
        if (Build.VERSION.SDK_INT >= 33) root.findOnBackInvokedDispatcher()?.unregisterOnBackInvokedCallback(back as OnBackInvokedCallback)
        if (root.parent != null) runCatching { act.windowManager.removeViewImmediate(root) }
        root.removeAllViews()
        web.destroy()
    }

    private fun cookies(host: String) = CookieManager.getInstance().getCookie(host).orEmpty()

    private fun readYouTube(host: String) {
        web.evaluateJavascript(YT_JS) { raw ->
            val v = runCatching { JSONObject(org.json.JSONTokener(raw).nextValue() as String) }.getOrNull() // evaluateJavascript hands back a JSON string literal
                 ?: return@evaluateJavascript
            val cookie = cookies(host)
            val visitor = v.optString("v").takeIf { it.isNotEmpty() && it != "null" }
            if (v.optBoolean("l") && cookie.contains("SAPISID=") && visitor != null) {
                post("/auth/youtube", JSONObject().put("cookie", cookie).put("visitorData", visitor).put("dataSyncId", v.opt("d")))
            }
        }
    }

    private fun soundCloudCookieToken(extraUrl: String? = null): String? {
        val urls = buildList {
            if (!extraUrl.isNullOrEmpty() && extraUrl.startsWith("https://") && extraUrl.contains("soundcloud.com")) add(extraUrl)
            addAll(SC_HOSTS)
        }
        for (url in urls) {
            val found = cookies(url).split(";").asSequence()
                .map { it.trim() }
                .filter { it.startsWith("oauth_token=") }
                .map { it.substringAfter("=").trim().trim('"') }
                .firstOrNull { it.isNotEmpty() && it != "null" && it != "undefined" && it != "deleted" && it !in rejected }
            if (found != null) return found
        }
        return null
    }

    private fun checkSoundCloud(extraUrl: String? = null) {
        if (posted.get() || gone) return
        soundCloudCookieToken(extraUrl)?.let(::submitSoundCloud)
    }

    private fun submitSoundCloud(tok: String) {
        if (tok in rejected) return
        post("/auth/soundcloud", JSONObject().put("token", tok), onReject = { rejected.add(tok) })
    }

    private fun watchSoundCloud() {
        var ticks = 0
        main.postDelayed(object : Runnable {
            override fun run() {
                if (gone || Login.state != 0) return
                checkSoundCloud(web.url)
                if (++ticks % 5 == 0 && !posted.get()) {
                    val names = SC_HOSTS.flatMap { h ->
                        val host = h.substringAfter("://")
                        cookies(h).split(";").mapNotNull { it.substringBefore("=").trim().takeIf(String::isNotEmpty)?.let { n -> "$n@$host" } }
                    }.distinct().joinToString(", ")
                    Log.d("SerafinLogin", "soundcloud: url=${web.url} cookies=$names")
                }
                main.postDelayed(this, 1000)
            }
        }, 1000)
    }

    private fun post(path: String, body: JSONObject, onReject: (() -> Unit)? = null) {
        if (!posted.compareAndSet(false, true)) return
        thread {
            val code = runCatching {
                val c = URL(base + path).openConnection() as HttpURLConnection
                c.requestMethod = "POST"
                c.doOutput = true
                c.setRequestProperty("X-Metrolist-Token", token)
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toString().toByteArray()) }
                c.responseCode
            }.getOrDefault(0)
            val ok = code in 200..299
            if (ok) {
                Login.state = 1
                main.post { CookieManager.getInstance().flush() }
            } else {
                Log.w("SerafinLogin", "POST $path rejected (HTTP $code)")
                if (code in 400..499) onReject?.invoke()
                posted.set(false)
            }
        }
    }
}
