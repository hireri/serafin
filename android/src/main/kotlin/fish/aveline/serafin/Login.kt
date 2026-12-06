package fish.aveline.serafin

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Color
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.webkit.CookieManager
import android.webkit.WebView
import android.webkit.WebViewClient
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/** Outcome of the running sign-in, polled by the Rust side (`backend::sign_in`): 0 running, 1 done, 2 cancelled or failed. */
object Login {
    @Volatile var state = 0
    @Volatile var current: LoginActivity? = null
}

private const val YT_START = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F"
private const val SC_START = "https://soundcloud.com/signin"
private const val YT_JS = "JSON.stringify({v:(window.ytcfg&&ytcfg.get('VISITOR_DATA'))||null,d:(window.ytcfg&&ytcfg.get('DATASYNC_ID'))||null,l:(window.ytcfg&&ytcfg.get('LOGGED_IN'))||false})"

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
    private var posted = false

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
        }
        setContentView(web)
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, true)
        val host = if (service == "youtube") "https://music.youtube.com" else "https://soundcloud.com"
        web.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String) {
                if (service == "youtube" && url.startsWith(host)) readYouTube(host)
            }
        }
        // Spotify: `url` is the authorize link the helper printed. Spotify then redirects to the helper's localhost listener, which this
        // same WebView loads; the Rust side closes the page once the helper has finished.
        web.loadUrl(when (service) { "youtube" -> YT_START; "soundcloud" -> SC_START; else -> base })
        // SoundCloud is a single-page app: sign-in changes the page without a load event, so look for the cookie on a timer.
        if (service == "soundcloud") watchSoundCloud(host)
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

    private fun watchSoundCloud(host: String) {
        main.postDelayed(object : Runnable {
            override fun run() {
                if (posted || isFinishing) return
                val token = cookies(host).split(";").map { it.trim() }.firstOrNull { it.startsWith("oauth_token=") }?.substringAfter("=")
                if (token != null) post("/auth/soundcloud", JSONObject().put("token", token)) else main.postDelayed(this, 1000)
            }
        }, 1000)
    }

    private fun post(path: String, body: JSONObject) {
        if (posted) return
        posted = true
        thread {
            val ok = runCatching {
                val c = URL(base + path).openConnection() as HttpURLConnection
                c.requestMethod = "POST"
                c.doOutput = true
                c.setRequestProperty("X-Metrolist-Token", token)
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toString().toByteArray()) }
                c.responseCode in 200..299
            }.getOrDefault(false)
            if (ok) Login.state = 1 else posted = false // a rejected post is retried on the next page load or tick
            if (ok) main.post { finish() }
        }
    }

    override fun onDestroy() {
        if (Login.current === this) Login.current = null
        if (Login.state == 0) Login.state = 2
        web.destroy()
        super.onDestroy()
    }
}
