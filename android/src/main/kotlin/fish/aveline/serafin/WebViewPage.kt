package fish.aveline.serafin

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import android.webkit.WebViewClient
import dev.metrolist.desktop.PoToken
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeout
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * The Android transport for the PoToken page: a WebView that never touches the network (the daemon makes the BotGuard calls)
 * and only runs the BotGuard client. Results come back through [done] because evaluateJavascript cannot await a promise.
 */
class WebViewPage private constructor(private val webView: WebView) : PoToken.JsPage {
    private val main = Handler(Looper.getMainLooper())
    private val ids = AtomicInteger(1)
    private val pending = ConcurrentHashMap<Int, CompletableDeferred<String>>()
    @Volatile private var dead = false
    override val alive get() = !dead

    @JavascriptInterface
    fun done(id: Int, ok: Boolean, value: String) {
        val waiting = pending[id] ?: return
        if (ok) waiting.complete(value) else waiting.completeExceptionally(IllegalStateException(value.lineSequence().first()))
    }

    override suspend fun eval(body: String): String {
        val id = ids.getAndIncrement()
        val reply = CompletableDeferred<String>().also { pending[id] = it }
        // The body is wrapped so `return` and `await` work as they do in the desktop helper.
        val code = "(async()=>{try{const v=await(async()=>{$body})();PoBridge.done($id,true,String(v))}catch(e){PoBridge.done($id,false,String((e&&e.message)||e))}})()"
        try {
            main.post { webView.evaluateJavascript(code, null) }
            return withTimeout(30_000) { reply.await() }
        } finally {
            pending.remove(id)
        }
    }

    override fun close() {
        dead = true
        pending.values.forEach { it.completeExceptionally(IllegalStateException("page closed")) }
        main.post { webView.destroy() }
    }

    companion object {
        @SuppressLint("SetJavaScriptEnabled")
        suspend fun open(context: Context, html: String): PoToken.JsPage {
            val loaded = CompletableDeferred<Unit>()
            var page: WebViewPage? = null
            Handler(Looper.getMainLooper()).post {
                runCatching {
                    val wv = WebView(context)
                    wv.settings.javaScriptEnabled = true
                    wv.settings.blockNetworkLoads = true
                    val p = WebViewPage(wv).also { page = it }
                    wv.addJavascriptInterface(p, "PoBridge")
                    wv.webViewClient = object : WebViewClient() {
                        override fun onPageFinished(view: WebView, url: String?) { loaded.complete(Unit) }
                        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                            p.close()
                            loaded.completeExceptionally(IllegalStateException("WebView render process gone"))
                            return true // keep the app alive
                        }
                    }
                    // YouTube as the origin: BotGuard checks it.
                    wv.loadDataWithBaseURL("https://www.youtube.com", html, "text/html", "utf-8", null)
                }.onFailure { loaded.completeExceptionally(it) }
            }
            withTimeout(20_000) { loaded.await() }
            return page!!
        }
    }
}
