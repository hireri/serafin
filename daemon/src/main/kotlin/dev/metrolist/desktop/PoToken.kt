package dev.metrolist.desktop

import com.metrolist.innertube.YouTube
import com.metrolist.music.utils.potoken.PoTokenGenerator
import com.metrolist.music.utils.potoken.PoTokenResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import timber.log.Timber
import java.io.File
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.time.Duration
import java.time.Instant
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.cancellation.CancellationException

/**
 * BotGuard PoTokens for WEB_REMIX and friends, which have no WebView here: the `serafin-potoken` helper
 * (path in SERAFIN_POTOKEN_HELPER, set by the client) hosts the page, this does the network calls.
 * One page per visitor data, reused until its integrity token expires or it sits unused for [idleMs].
 */
object PoToken {
    private const val TAG = "PoToken"
    private const val API_KEY = "AIzaSyDyT5W0Jh49F30Pqqtyfdf7pDLFKLJoAnw"
    private const val REQUEST_KEY = "O43z0dpjhgX20SCx4KAo"
    private const val USER_AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.3"

    private val http = Http.client.newBuilder().connectTimeout(Duration.ofSeconds(10)).callTimeout(Duration.ofSeconds(20)).build()
    private val lock = Mutex()
    private var page: Page? = null
    private var idle: Job? = null

    /** How long the webview (some 260 MB across its processes) outlives the last request. A var so the test can shorten it. */
    internal var idleMs = 2 * 60_000L

    fun install() {
        PoTokenGenerator.provider = { videoId, visitorData -> mint(videoId, visitorData) }
    }

    /** Reclaims an idle page right away when memory is tight; skipped if a mint currently holds the lock. */
    fun trim() {
        if (!lock.tryLock()) return
        try {
            idle?.cancel()
            idle = null
            if (page != null) {
                Timber.tag(TAG).d("Trimming idle PoToken page")
                page?.close()
                page = null
            }
        } finally {
            lock.unlock()
        }
    }

    /** A script page the BotGuard code runs in: `eval` runs an async function body and returns what it `return`s. */
    interface JsPage {
        val alive: Boolean
        suspend fun eval(body: String): String
        fun close()
    }

    /** Set by hosts with a native WebView (Android); otherwise the `serafin-potoken` helper process is used. */
    @Volatile var openPage: (suspend (html: String) -> JsPage)? = null

    private suspend fun mint(videoId: String, visitorData: String): PoTokenResult? {
        val open = openPage ?: run {
            val helper = System.getenv("SERAFIN_POTOKEN_HELPER")?.takeIf { File(it).isFile }
            if (helper == null) {
                Timber.tag(TAG).w("serafin-potoken helper not found; no web PoToken")
                return null
            }
            val opener: suspend (String) -> JsPage = { html -> ProcessPage.open(helper, html) }
            opener
        }
        return try {
            withTimeout(60_000) { attempt(open, videoId, visitorData, retry = true) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Timber.tag(TAG).w("PoToken failed: ${e.message}")
            null
        }
    }

    private suspend fun attempt(open: suspend (String) -> JsPage, videoId: String, visitorData: String, retry: Boolean): PoTokenResult {
        val p = lock.withLock {
            idle?.cancel()
            val current = page?.takeIf { it.visitorData == visitorData && it.alive && !it.expired }
                ?: run {
                    page?.close()
                    Page.create(open, visitorData).also { page = it }
                }
            // Armed as the page is handed out: a mint times out long before the idle limit does.
            idle = CoroutineScope(Dispatchers.Default).launch {
                delay(idleMs)
                lock.withLock {
                    Timber.tag(TAG).d("Closing idle PoToken page")
                    page?.close()
                    page = null
                }
            }
            current
        }
        return try {
            PoTokenResult(playerRequestPoToken = p.streamingPot, streamingDataPoToken = p.mint(videoId))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            lock.withLock { if (page === p) page = null }
            p.close()
            if (!retry) throw e
            Timber.tag(TAG).w("mint failed (${e.message}); recreating page")
            attempt(open, videoId, visitorData, retry = false)
        }
    }

    /** The desktop transport: a helper process hosting a webview, speaking one JSON object per line. */
    private class ProcessPage(private val process: Process) : JsPage {
        private val ids = AtomicLong(1)
        private val pending = ConcurrentHashMap<Long, CompletableDeferred<String>>()
        private val ready = CompletableDeferred<Unit>()
        override val alive get() = process.isAlive

        init {
            Thread({
                process.inputStream.bufferedReader().forEachLine(::onLine)
                val gone = IllegalStateException("helper exited")
                ready.completeExceptionally(gone)
                pending.values.forEach { it.completeExceptionally(gone) }
            }, "potoken-reader").apply { isDaemon = true }.start()
        }

        private fun onLine(line: String) {
            val o = runCatching { Json.parseToJsonElement(line).jsonObject }.getOrNull() ?: return
            val id = o["id"]?.jsonPrimitive?.long ?: return
            if (id == 0L) { ready.complete(Unit); return }
            val value = o["value"]?.jsonPrimitive?.content.orEmpty()
            val waiting = pending[id] ?: return
            if (o["ok"]?.jsonPrimitive?.boolean == true) waiting.complete(value)
            else waiting.completeExceptionally(IllegalStateException(value.lineSequence().first()))
        }

        override fun close() = process.destroy()

        override suspend fun eval(body: String): String {
            val id = ids.getAndIncrement()
            val reply = CompletableDeferred<String>().also { pending[id] = it }
            try {
                val msg = JsonObject(mapOf("id" to JsonPrimitive(id), "js" to JsonPrimitive(body)))
                withContext(Dispatchers.IO) { process.outputStream.apply { write("$msg\n".toByteArray()); flush() } }
                return withTimeout(30_000) { reply.await() }
            } finally {
                pending.remove(id)
            }
        }

        companion object {
            suspend fun open(helper: String, pageHtml: String): JsPage {
                val html = File.createTempFile("potoken", ".html").apply { writeText(pageHtml) }
                val process = withContext(Dispatchers.IO) {
                    ProcessBuilder(helper, html.path).redirectError(ProcessBuilder.Redirect.INHERIT).start()
                }
                val page = ProcessPage(process)
                try {
                    withTimeout(20_000) { page.ready.await() }
                    html.delete() // the helper has read it
                    return page
                } catch (e: Throwable) {
                    html.delete()
                    process.destroy()
                    throw e
                }
            }
        }
    }

    private class Page(private val js: JsPage, val visitorData: String) {
        lateinit var streamingPot: String
        var expiresAt: Instant = Instant.MAX
        val alive get() = js.alive
        val expired get() = Instant.now().isAfter(expiresAt)

        fun close() = js.close()

        suspend fun eval(body: String) = js.eval(body)

        suspend fun mint(identifier: String): String =
            u8ToBase64(eval("const t = await obtainPoToken(${stringToU8(identifier)}); return t.join(',')"))

        companion object {
            suspend fun create(open: suspend (String) -> JsPage, visitorData: String): Page {
                Timber.tag(TAG).d("Creating PoToken page")
                val page = Page(open(PO_TOKEN_HTML), visitorData)
                try {
                    val challenge = parseChallengeData(post("https://www.youtube.com/api/jnn/v1/Create", "[ \"$REQUEST_KEY\" ]"))
                    val botguardResponse = page.eval("const r = await runBotGuard($challenge); window.webPoSignalOutput = r.webPoSignalOutput; return r.botguardResponse")
                    val (integrityToken, seconds) = parseIntegrityTokenData(post("https://www.youtube.com/api/jnn/v1/GenerateIT", "[ \"$REQUEST_KEY\", \"$botguardResponse\" ]"))
                    page.eval("window.integrityToken = $integrityToken; await createPoTokenMinter(window.webPoSignalOutput, window.integrityToken); return 'ok'")
                    page.expiresAt = Instant.now().plusSeconds(seconds).minusSeconds(600)
                    page.streamingPot = page.mint(visitorData)
                    Timber.tag(TAG).d("Streaming PoToken generated")
                    return page
                } catch (e: Throwable) {
                    page.close()
                    throw e
                }
            }

            private suspend fun post(url: String, body: String): String = withContext(Dispatchers.IO) {
                val req = Request.Builder().url(url)
                    .header("User-Agent", USER_AGENT)
                    .header("Accept", "application/json")
                    .header("x-goog-api-key", API_KEY)
                    .header("x-user-agent", "grpc-web-javascript/0.1")
                    .post(body.toByteArray().toRequestBody("application/json+protobuf".toMediaType()))
                    .build()
                val client = http.newBuilder().proxy(YouTube.proxy).apply {
                    YouTube.proxyAuth?.let { auth ->
                        proxyAuthenticator { _, response -> response.request.newBuilder().header("Proxy-Authorization", auth).build() }
                    }
                }.build()
                client.newCall(req).execute().use { res ->
                    val text = res.body.string()
                    check(res.code == 200 && text.isNotEmpty()) { "botguard ${url.substringAfterLast('/')} failed (code=${res.code})" }
                    text
                }
            }
        }
    }
}
