package fish.aveline.serafin

import android.annotation.SuppressLint
import android.app.Activity
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Outline
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.Gravity
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewOutlineProvider
import android.view.WindowManager
import android.view.animation.PathInterpolator
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/** Outcome of the running sign-in, polled by the Rust side (`backend::sign_in`): 0 running, 1 done, 2 cancelled or failed. */
object Login {
    @Volatile var state = 0
    @Volatile var current: LoginActivity? = null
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
 * The service's own sign-in page in a WebView, in a sheet over the app, as the desktop helper does it: the credentials go from here straight to the
 * daemon (`/auth/youtube`, `/auth/soundcloud`) and never pass through the Rust UI.
 */
class LoginActivity : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var web: WebView
    private lateinit var service: String
    private lateinit var base: String
    private lateinit var token: String
    private val posted = AtomicBoolean(false)
    private val rejected = ConcurrentHashMap.newKeySet<String>()
    private lateinit var sheet: LinearLayout
    private lateinit var address: TextView
    private var closing = false
    private val ease = PathInterpolator(0.2f, 0f, 0f, 1f)

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    /** The page under a handle and its address, on a sheet that leaves a strip of the app showing above it. */
    @SuppressLint("ClickableViewAccessibility")
    private fun buildSheet() {
        window.setWindowAnimations(0)
        window.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
        dim(0f)
        val dark = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        val paper = Color.parseColor(if (dark) "#1C1C1F" else "#FAFAFA")
        val ink = Color.parseColor(if (dark) "#A6A6AD" else "#5F5F66")
        window.navigationBarColor = paper
        val round = dp(28)
        val handle = View(this).apply {
            background = GradientDrawable().apply { cornerRadius = dp(2).toFloat(); setColor(ink); alpha = 110 }
        }
        address = TextView(this).apply {
            setTextColor(ink)
            textSize = 12f
            gravity = Gravity.CENTER
            maxLines = 1
            text = " "
        }
        val head = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(0, dp(12), 0, dp(10))
            addView(handle, LinearLayout.LayoutParams(dp(36), dp(4)))
            addView(address, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(10) })
        }
        sheet = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(paper)
            isClickable = true
            clipToOutline = true
            // Rounded at the top only: the lower corners lie below the sheet's edge.
            outlineProvider = object : ViewOutlineProvider() {
                override fun getOutline(v: View, o: Outline) = o.setRoundRect(0, 0, v.width, v.height + round, round.toFloat())
            }
            addView(head, LinearLayout.LayoutParams(-1, -2))
            addView(web, LinearLayout.LayoutParams(-1, 0, 1f))
        }
        web.setBackgroundColor(paper)
        val screen = resources.displayMetrics
        val root = FrameLayout(this).apply {
            setOnClickListener { close() }
            addView(sheet, FrameLayout.LayoutParams(minOf(screen.widthPixels, dp(600)), -1, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply { topMargin = screen.heightPixels * 12 / 100 })
        }
        setContentView(root)

        var from = 0f
        var speed: VelocityTracker? = null
        head.setOnTouchListener { _, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    from = e.rawY
                    speed = VelocityTracker.obtain()
                }
                MotionEvent.ACTION_MOVE -> place((e.rawY - from).coerceAtLeast(0f))
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    speed?.computeCurrentVelocity(1000)
                    val v = speed?.yVelocity ?: 0f
                    speed?.recycle()
                    speed = null
                    if (e.actionMasked == MotionEvent.ACTION_UP && (v > dp(600) || (sheet.translationY > dp(120) && v > -dp(200)))) close() else glide(0f) {}
                }
            }
            // The view moves with the finger, so its speed is measured on the screen.
            speed?.let { t -> MotionEvent.obtain(e).apply { setLocation(e.rawX, e.rawY) }.also(t::addMovement).recycle() }
            true
        }
        sheet.translationY = screen.heightPixels.toFloat()
        sheet.post { glide(0f) {} }
    }

    private fun dim(k: Float) {
        window.attributes = window.attributes.apply { dimAmount = 0.55f * k }
    }

    private fun place(y: Float) {
        sheet.translationY = y
        dim((1f - y / sheet.height.coerceAtLeast(1)).coerceIn(0f, 1f))
    }

    private fun glide(to: Float, then: () -> Unit) {
        sheet.animate().translationY(to).setDuration(320).setInterpolator(ease).setUpdateListener { place(sheet.translationY) }.withEndAction(then).start()
    }

    /** Slides the sheet away and ends the sign-in, which counts as cancelled unless it went through. */
    fun close() {
        if (closing) return
        closing = true
        if (Login.state == 0) Login.state = 2
        glide(sheet.height.toFloat()) { finish() }
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() = close()

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        service = intent.getStringExtra("service").orEmpty()
        base = intent.getStringExtra("url").orEmpty()
        token = intent.getStringExtra("token").orEmpty()
        Login.state = 0
        Login.current = this
        web = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            if (service == "soundcloud") {
                // Mobile UAs redirect to m.soundcloud.com (which differs from the desktop OAuth cookie flow) and `; wv)` is blocked by Google OAuth.
                settings.userAgentString = SC_UA
                settings.useWideViewPort = true
                settings.loadWithOverviewMode = true
            }
        }
        buildSheet()
        CookieManager.getInstance().apply {
            setAcceptCookie(true)
            setAcceptThirdPartyCookies(web, true)
        }
        // Start logged out, whatever the last account left in the jar.
        clearSiteCookies(service)
        val host = if (service == "youtube") "https://music.youtube.com" else "https://soundcloud.com"
        web.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                address.text = android.net.Uri.parse(url).host.orEmpty()
            }

            override fun onPageFinished(view: WebView, url: String) {
                if (service == "youtube" && url.startsWith(host)) readYouTube(host)
                if (service == "soundcloud") checkSoundCloud(url)
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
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
        // Spotify: `url` is the authorize link the helper printed. Spotify then redirects to the helper's localhost listener, which this
        // same WebView loads; the Rust side closes the page once the helper has finished.
        web.loadUrl(when (service) { "youtube" -> YT_START; "soundcloud" -> SC_START; else -> base })
        // SoundCloud is a single-page app: sign-in changes the page without a load event, so look for the cookie on a timer.
        if (service == "soundcloud") watchSoundCloud()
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
        if (posted.get() || isFinishing || isDestroyed) return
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
                if (isFinishing || isDestroyed || Login.state != 0) return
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
                main.post {
                    CookieManager.getInstance().flush()
                    close()
                }
            } else {
                Log.w("SerafinLogin", "POST $path rejected (HTTP $code)")
                if (code in 400..499) onReject?.invoke()
                posted.set(false)
            }
        }
    }

    override fun onDestroy() {
        main.removeCallbacksAndMessages(null)
        if (Login.current === this) Login.current = null
        if (Login.state == 0) Login.state = 2
        web.destroy()
        super.onDestroy()
    }
}
