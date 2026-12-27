package dev.metrolist.desktop

import com.metrolist.innertubex.extraction.StreamResolveException
import io.ktor.http.ContentType
import io.ktor.http.HttpStatusCode
import io.ktor.server.application.call
import io.ktor.server.cio.CIO
import io.ktor.server.engine.embeddedServer
import io.ktor.server.request.receiveText
import io.ktor.server.response.respondBytesWriter
import io.ktor.server.response.respondText
import io.ktor.server.routing.get
import io.ktor.server.routing.route
import io.ktor.server.routing.routing
import io.ktor.utils.io.writeFully
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.security.SecureRandom
import java.util.Base64

private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

/** What the stored sign-in and settings say, applied once, on first use. */
private val ready = lazy {
    runBlocking {
        runCatching { YouTubeAuth.apply(storedCreds().youtube) }
        runCatching { Settings.apply() }
    }
}

private fun requireYouTube() = check(storedCreds().youtubeEnabled) { "YouTube Music is turned off" }

/** The engine's calls: over HTTP on desktop, direct on Android. Returns the answer as JSON. */
suspend fun handle(method: String, path: String, body: String): String {
    // A change needs passing on only once something here has read the old value.
    if (method != "GET" && !ready.isInitialized()) return "null"
    ready.value
    when {
        method == "GET" && path.startsWith("/stream/") -> {
            requireYouTube()
            return json.encodeToString(StreamDto.serializer(), Services.stream(path.removePrefix("/stream/")))
        }
        method == "PUT" && path == "/settings" -> Settings.update(json.decodeFromString<SettingsDto>(body))
        // The engine has already saved the sign-in.
        method == "POST" && path == "/auth/youtube" -> YouTubeAuth.apply(json.decodeFromString<YouTubeCreds>(body))
        method == "DELETE" && path == "/auth/youtube" -> YouTubeAuth.apply(null)
        else -> throw IllegalArgumentException("unknown call: $method $path")
    }
    return "null"
}

/** The error answer for a failed call, after logging it. */
fun errorJson(path: String, e: Throwable): String {
    System.err.println("request failed: $path" + ((e as? StreamResolveException)?.let { " (${it.reason})" } ?: ""))
    e.printStackTrace()
    val message = when {
        // Gone for good, not a hiccup: the client matches this text, marks the song and skips it.
        e is StreamResolveException && e.reason == StreamResolveException.Reason.UNAVAILABLE -> "This track isn't available on YouTube"
        // The jar was replaced under a running daemon (a rebuild or update), so classes not loaded yet are gone.
        e is NoClassDefFoundError -> "Serafin was updated while running. Restart it."
        else -> e.message ?: e::class.simpleName ?: "error"
    }
    return buildJsonObject { put("error", message) }.toString()
}

/** Starts the server on a free loopback port. The client picks no port and no secret; it is told both. Android only needs it for video. */
fun startDaemon(): Pair<Int, String> {
    val token = ByteArray(24).also(SecureRandom()::nextBytes).let { Base64.getUrlEncoder().withoutPadding().encodeToString(it) }
    val server = embeddedServer(CIO, host = "127.0.0.1", port = System.getenv("METROLIST_PORT")?.toInt() ?: 0) {
        routing {
            get("/video/{videoId}") {
                if (call.request.headers["X-Metrolist-Token"] != token) return@get call.respondText("bad token", status = HttpStatusCode.Unauthorized)
                try {
                    ready.value
                    requireYouTube()
                    val q = call.request.queryParameters
                    val b = Services.videoBootstrap(call.parameters["videoId"]!!, q["maxHeight"]?.toIntOrNull() ?: 480)
                    val type = ContentType.parse(b.selectedVideoMimeType?.substringBefore(';') ?: "video/webm")
                    call.respondBytesWriter(type) { Services.videoBytes(b, q["startMs"]?.toLongOrNull() ?: 0).collect { writeFully(it); flush() } }
                } catch (e: Exception) {
                    call.respondText(errorJson("/video", e), ContentType.Application.Json, HttpStatusCode.BadGateway)
                }
            }
            route("{...}") {
                handle {
                    if (call.request.headers["X-Metrolist-Token"] != token) return@handle call.respondText("""{"error":"bad token"}""", ContentType.Application.Json, HttpStatusCode.Unauthorized)
                    val path = call.request.local.uri.substringBefore('?')
                    val method = call.request.local.method.value
                    var status = HttpStatusCode.OK
                    // Reading the body of a DELETE that has none waits for the connection to close.
                    val answer = try {
                        handle(method, path, if (method == "PUT" || method == "POST") call.receiveText() else "")
                    } catch (e: Throwable) {
                        status = HttpStatusCode.BadGateway
                        errorJson(path, e)
                    }
                    call.respondText(answer, ContentType.Application.Json, status)
                }
            }
        }
    }
    server.start(wait = false)
    return runBlocking { server.engine.resolvedConnectors().first().port } to token
}

fun main() {
    val (port, token) = startDaemon()
    println("""{"port":$port,"token":"$token"}""")
    System.out.flush()
    if (System.getenv("SERAFIN_EXIT_ON_STDIN_EOF") != null) {
        // The client holds our stdin; however it dies, the OS closes the pipe. Exit then, helpers included, instead of lingering.
        kotlin.concurrent.thread(isDaemon = true) {
            System.`in`.use { while (it.read() != -1) Unit }
            ProcessHandle.current().descendants().forEach { it.destroy() }
            kotlin.system.exitProcess(0)
        }
    }
    Thread.currentThread().join()
}
