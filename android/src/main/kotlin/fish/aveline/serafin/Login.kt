package fish.aveline.serafin

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Color
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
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
 * The service's own sign-in page in a WebView, as the desktop helper does it: the credentials go from here straight to the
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

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        service = intent.getStringExtra("service").orEmpty()
        base = intent.getStringExtra("url").orEmpty()
        token = intent.getStringExtra("token").orEmpty()
        Login.state = 0
        Login.current = this
        web = WebView(this).apply {
            setBackgroundColor(Color.BLACK)
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            if (service == "soundcloud") {
                // Mobile UAs redirect to m.soundcloud.com (which differs from the desktop OAuth cookie flow) and `; wv)` is blocked by Google OAuth.
                settings.userAgentString = SC_UA
                settings.useWideViewPort = true
                settings.loadWithOverviewMode = true
            }
        }
        setContentView(web)
        CookieManager.getInstance().apply {
            setAcceptCookie(true)
            setAcceptThirdPartyCookies(web, true)
        }
        // Start logged out, whatever the last account left in the jar.
        clearSiteCookies(service)
        val host = if (service == "youtube") "https://music.youtube.com" else "https://soundcloud.com"
        web.webViewClient = object : WebViewClient() {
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
                    finish()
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
