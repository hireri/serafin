package dev.metrolist.desktop

import com.metrolist.innertube.YouTube
import com.metrolist.music.utils.DesktopPaths
import io.ktor.http.ContentType
import io.ktor.http.HttpHeaders
import io.ktor.http.HttpStatusCode
import io.ktor.server.application.ApplicationCall
import io.ktor.server.response.header
import io.ktor.server.response.respond
import io.ktor.server.response.respondOutputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.io.RandomAccessFile
import java.net.URI
import java.time.Duration
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Serves an fMP4 HLS stream as one byte-rangeable file, because the player reads a single URL with Range requests.
 * `init.mp4` plus the `.m4s` segments concatenated is a valid fragmented MP4 and the player's demuxer reads it as is.
 * A background downloader writes init and segments sequentially to disk as they arrive so `serve()` can stream
 * prefixes immediately without waiting for the entire track.
 */
object Hls {
    /** Set once the server is listening; stream URLs handed to the client point back here. */
    @Volatile var base = ""
    @Volatile var token = ""

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private class Entry(val playlistUrl: String) {
        val writtenBytes = AtomicLong(0L)
        val done = AtomicBoolean(false)
        val error = AtomicReference<Throwable?>(null)
        private val progress = MutableStateFlow(0L)
        private val started = AtomicBoolean(false)
        private val closed = AtomicBoolean(false)
        @Volatile var file: File? = null
        @Volatile private var job: Job? = null

        fun start() {
            if (!started.compareAndSet(false, true)) return
            job = scope.launch {
                try {
                    val (init, segments) = parse(playlistUrl, fetchText(playlistUrl))
                    if (segments.isEmpty()) error("HLS playlist has no segments")
                    dir.mkdirs()
                    val out = File.createTempFile("hls", ".mp4", dir)
                    if (closed.get()) {
                        out.delete()
                        throw CancellationException("HLS entry evicted")
                    }
                    file = out
                    out.outputStream().use { o ->
                        init?.let {
                            val bytes = fetchBytes(it)
                            o.write(bytes)
                            writtenBytes.addAndGet(bytes.size.toLong())
                            progress.update { n -> n + 1 }
                        }
                        coroutineScope {
                            val pending = ArrayDeque<Deferred<ByteArray>>()
                            var next = 0
                            while (next < segments.size || pending.isNotEmpty()) {
                                while (pending.size < 4 && next < segments.size) {
                                    val url = segments[next++]
                                    pending.addLast(async { fetchBytes(url) })
                                }
                                val bytes = pending.removeFirst().await()
                                o.write(bytes)
                                writtenBytes.addAndGet(bytes.size.toLong())
                                progress.update { n -> n + 1 }
                            }
                        }
                    }
                    done.set(true)
                    progress.update { it + 1 }
                } catch (e: Throwable) {
                    error.compareAndSet(null, e)
                    progress.update { it + 1 }
                }
            }
        }

        suspend fun awaitProgress(afterOffset: Long) {
            progress.first { error.get() != null || done.get() || writtenBytes.get() > afterOffset }
        }

        suspend fun awaitAtLeast(targetBytes: Long) {
            progress.first { error.get() != null || done.get() || writtenBytes.get() >= targetBytes }
        }

        suspend fun awaitFinished() {
            progress.first { error.get() != null || done.get() }
            error.get()?.let { throw it }
        }

        fun close() {
            closed.set(true)
            job?.cancel()
            error.compareAndSet(null, CancellationException("HLS entry evicted"))
            progress.update { it + 1 }
            file?.delete()
        }
    }

    /** Insertion-ordered so the oldest stream is the one evicted. */
    private val entries = java.util.Collections.synchronizedMap(LinkedHashMap<String, Entry>())
    // OkHttp, not java.net.http: the latter does not exist on Android.
    private val baseHttp = Http.client.newBuilder().connectTimeout(Duration.ofSeconds(10)).callTimeout(Duration.ofSeconds(20)).build()
    private const val KEEP = 8
    private val dir get() = File(DesktopPaths.dataDir, "cache/hls")

    init { dir.listFiles()?.forEach { it.delete() } } // leftovers from a previous run

    private fun httpClient(): OkHttpClient {
        val proxy = YouTube.proxy
        val auth = YouTube.proxyAuth
        if (proxy == null && auth == null) return baseHttp
        return baseHttp.newBuilder().proxy(proxy).apply {
            auth?.let { a ->
                proxyAuthenticator { _, response -> response.request.newBuilder().header("Proxy-Authorization", a).build() }
            }
        }.build()
    }

    /** A stream the client can fetch from this daemon; `playlistUrl` is an HLS media playlist. */
    fun stream(playlistUrl: String, template: StreamDto): StreamDto {
        val key = java.util.UUID.randomUUID().toString().replace("-", "")
        entries[key] = Entry(playlistUrl)
        prune()
        return template.copy(url = "$base/hls/$key", headers = mapOf("X-Metrolist-Token" to token), mimeType = "audio/mp4")
    }

    suspend fun serve(call: ApplicationCall, key: String) {
        val entry = entries[key] ?: return call.respond(HttpStatusCode.NotFound)
        entry.start()
        val rangeHeader = call.request.headers[HttpHeaders.Range]?.trim()
        val m = rangeHeader?.let { Regex("""bytes=(\d*)-(\d*)""").matchEntire(it) }
        val rawStart = m?.groupValues?.get(1)?.toLongOrNull()
        val rawEnd = m?.groupValues?.get(2)?.toLongOrNull()
        val hasRange = m != null && (rawStart != null || rawEnd != null)

        if (hasRange && rawStart != null && rawEnd != null && rawEnd < rawStart) {
            val len = if (entry.done.get()) entry.writtenBytes.get().toString() else "*"
            call.response.header(HttpHeaders.ContentRange, "bytes */$len")
            return call.respond(HttpStatusCode.RequestedRangeNotSatisfiable)
        }

        if (hasRange && rawStart == null && rawEnd != null) {
            try {
                entry.awaitFinished()
            } catch (e: Throwable) {
                return call.respond(HttpStatusCode.BadGateway, e.message ?: "HLS fetch failed")
            }
            val total = entry.writtenBytes.get()
            if (total == 0L || rawEnd == 0L) {
                call.response.header(HttpHeaders.ContentRange, "bytes */$total")
                return call.respond(HttpStatusCode.RequestedRangeNotSatisfiable)
            }
            val start = maxOf(0L, total - rawEnd)
            val end = total - 1
            val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
            call.response.header(HttpHeaders.AcceptRanges, "bytes")
            call.response.header(HttpHeaders.ContentRange, "bytes $start-$end/$total")
            return call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.PartialContent, end - start + 1) {
                copyRange(file, start, end - start + 1, this)
            }
        }

        if (hasRange && rawStart != null && rawEnd != null) {
            entry.awaitAtLeast(rawEnd + 1)
            if (entry.done.get()) {
                val total = entry.writtenBytes.get()
                if (rawStart >= total) {
                    call.response.header(HttpHeaders.ContentRange, "bytes */$total")
                    return call.respond(HttpStatusCode.RequestedRangeNotSatisfiable)
                }
                val end = minOf(rawEnd, total - 1)
                val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
                call.response.header(HttpHeaders.AcceptRanges, "bytes")
                call.response.header(HttpHeaders.ContentRange, "bytes $rawStart-$end/$total")
                return call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.PartialContent, end - rawStart + 1) {
                    copyRange(file, rawStart, end - rawStart + 1, this)
                }
            }
            if (entry.writtenBytes.get() < rawEnd + 1) {
                return call.respond(HttpStatusCode.BadGateway, entry.error.get()?.message ?: "HLS fetch failed")
            }
            val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
            call.response.header(HttpHeaders.AcceptRanges, "bytes")
            call.response.header(HttpHeaders.ContentRange, "bytes $rawStart-$rawEnd/*")
            return call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.PartialContent, rawEnd - rawStart + 1) {
                copyRange(file, rawStart, rawEnd - rawStart + 1, this)
            }
        }

        if (hasRange && rawStart != null) {
            entry.awaitAtLeast(rawStart + 1)
            if (entry.writtenBytes.get() <= rawStart) {
                entry.error.get()?.let { return call.respond(HttpStatusCode.BadGateway, it.message ?: "HLS fetch failed") }
                val total = entry.writtenBytes.get()
                call.response.header(HttpHeaders.ContentRange, "bytes */$total")
                return call.respond(HttpStatusCode.RequestedRangeNotSatisfiable)
            }
            val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
            call.response.header(HttpHeaders.AcceptRanges, "bytes")
            return if (entry.done.get()) {
                val total = entry.writtenBytes.get()
                val end = total - 1
                call.response.header(HttpHeaders.ContentRange, "bytes $rawStart-$end/$total")
                call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.PartialContent, end - rawStart + 1) {
                    copyRange(file, rawStart, end - rawStart + 1, this)
                }
            } else {
                call.response.header(HttpHeaders.ContentRange, "bytes $rawStart-/*")
                call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.PartialContent, null) {
                    streamProgressive(entry, file, rawStart, this)
                }
            }
        }

        entry.awaitAtLeast(1L)
        if (entry.writtenBytes.get() == 0L) {
            entry.error.get()?.let { return call.respond(HttpStatusCode.BadGateway, it.message ?: "HLS fetch failed") }
        }
        call.response.header(HttpHeaders.AcceptRanges, "bytes")
        if (entry.done.get()) {
            val total = entry.writtenBytes.get()
            if (total == 0L) return call.respond(HttpStatusCode.OK, ByteArray(0))
            val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
            return call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.OK, total) {
                copyRange(file, 0L, total, this)
            }
        }
        val file = entry.file ?: return call.respond(HttpStatusCode.InternalServerError)
        call.respondOutputStream(ContentType("audio", "mp4"), HttpStatusCode.OK, null) {
            streamProgressive(entry, file, 0L, this)
        }
    }

    private suspend fun streamProgressive(entry: Entry, file: File, start: Long, out: java.io.OutputStream) {
        RandomAccessFile(file, "r").use { f ->
            f.seek(start)
            var pos = start
            val buf = ByteArray(64 * 1024)
            while (true) {
                val available = entry.writtenBytes.get()
                if (pos < available) {
                    val toRead = minOf(buf.size.toLong(), available - pos).toInt()
                    val n = f.read(buf, 0, toRead)
                    if (n > 0) {
                        out.write(buf, 0, n)
                        pos += n
                        continue
                    }
                }
                entry.error.get()?.let { throw it }
                if (entry.done.get() && pos >= entry.writtenBytes.get()) break
                out.flush()
                entry.awaitProgress(pos)
            }
        }
    }

    internal fun copyRange(file: File, start: Long, length: Long, out: java.io.OutputStream) = RandomAccessFile(file, "r").use { f ->
        f.seek(start)
        val buf = ByteArray(64 * 1024)
        var left = length
        while (left > 0) {
            val n = f.read(buf, 0, minOf(buf.size.toLong(), left).toInt())
            if (n < 0) break
            out.write(buf, 0, n)
            left -= n
        }
    }

    internal suspend fun assemble(playlistUrl: String): File {
        val entry = Entry(playlistUrl)
        entry.start()
        try {
            entry.awaitFinished()
            return entry.file ?: error("HLS output file missing")
        } catch (e: Throwable) {
            entry.close()
            throw e
        }
    }

    /** Init segment (from `#EXT-X-MAP`, if any) and the segment URLs, resolved against the playlist. */
    internal fun parse(playlistUrl: String, text: String): Pair<String?, List<String>> {
        val base = URI(playlistUrl)
        val lines = text.lineSequence().map(String::trim).filter(String::isNotEmpty).toList()
        require(lines.none { it.startsWith("#EXT-X-KEY") && !it.contains("METHOD=NONE") }) { "This track is encrypted and cannot be played" }
        val init = lines.firstOrNull { it.startsWith("#EXT-X-MAP:") }?.let { Regex("""URI="([^"]+)"""").find(it)?.groupValues?.get(1) }?.let { base.resolve(it).toString() }
        return init to lines.filterNot { it.startsWith("#") }.map { base.resolve(it).toString() }
    }

    private fun fetchBytes(url: String): ByteArray = httpClient().newCall(Request.Builder().url(url).header("User-Agent", "Mozilla/5.0").build()).execute().use {
        check(it.isSuccessful) { "HLS fetch failed (${it.code})" }
        it.body.bytes()
    }

    private fun fetchText(url: String) = String(fetchBytes(url))

    /** Drops the oldest streams and their files so the cache stays small. */
    private fun prune() {
        val evicted = synchronized(entries) {
            buildList {
                while (entries.size > KEEP) entries.remove(entries.keys.first())?.let(::add)
            }
        }
        evicted.forEach { it.close() }
    }
}
