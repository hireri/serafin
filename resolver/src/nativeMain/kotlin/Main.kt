// The setup follows upstream's InnerTubeXPlayer.kt. One JSON object per line each way; see client/engine/src/resolver.rs.
import com.metrolist.innertubex.InnerTube
import com.metrolist.innertubex.InnerTubeLogLevel
import com.metrolist.innertubex.InnerTubeLogger
import com.metrolist.innertubex.cipher.PlayerConfigRepository
import com.metrolist.innertubex.cipher.RemotePlayerConfigStore
import com.metrolist.innertubex.cipher.YouTubeCipherService
import com.metrolist.innertubex.extraction.AudioQuality
import com.metrolist.innertubex.extraction.ContentHints
import com.metrolist.innertubex.extraction.ExtractedStream
import com.metrolist.innertubex.extraction.InnerTubeExtractor
import com.metrolist.innertubex.extraction.PlayerConfig
import com.metrolist.innertubex.extraction.PoTokenResult
import com.metrolist.innertubex.extraction.StreamResolveException
import com.metrolist.innertubex.extraction.TokenProvider
import com.metrolist.innertubex.extraction.TokenProviderCapabilities
import com.metrolist.innertubex.extraction.YtConfigParser
import com.metrolist.innertubex.extraction.YtConfigParserImpl
import com.metrolist.innertubex.extraction.generateClientPlaybackNonce
import com.metrolist.innertubex.extraction.strategy.PoTokenProviderKind
import com.metrolist.innertubex.models.YouTubeLocale
import io.ktor.client.HttpClient
import io.ktor.client.engine.ProxyBuilder
import io.ktor.client.engine.curl.Curl
import io.ktor.client.engine.http
import io.ktor.client.plugins.HttpTimeout
import io.ktor.client.plugins.compression.ContentEncoding
import io.ktor.client.plugins.contentnegotiation.ContentNegotiation
import io.ktor.serialization.kotlinx.json.json
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import kotlin.time.Clock
import kotlinx.cinterop.ExperimentalForeignApi
import platform.posix.fputs
import platform.posix.stderr

private fun JsonObject.text(key: String): String? = (this[key] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() && it != "null" }

/** InnerTubeX's warnings (why each client failed) go to stderr, which the app logs. */
@OptIn(ExperimentalForeignApi::class)
private val logger = InnerTubeLogger {
    if (it.level >= InnerTubeLogLevel.WARN) {
        fputs("${it.tag}: ${it.message} ${it.details}\n", stderr)
    }
}

/** One signed-in (or anonymous) YouTube session; rebuilt when any of its settings change. */
private class Session(request: JsonObject) {
    private val http = HttpClient(Curl) {
        expectSuccess = false
        install(ContentNegotiation) { json(Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }) }
        install(ContentEncoding) { gzip(0.9F); deflate(0.8F) }
        install(HttpTimeout) { requestTimeoutMillis = 60_000; connectTimeoutMillis = 30_000; socketTimeoutMillis = 60_000 }
        request.text("proxy")?.let { engine { proxy = ProxyBuilder.http(it) } }
    }
    private val tube = InnerTube(http)
    private val configs = RemotePlayerConfigStore(http, Configs, logger)
    private val cipher = YouTubeCipherService(http, configs, logger)
    val extractor: InnerTubeExtractor

    init {
        tube.locale = YouTubeLocale(gl = request.text("country") ?: "US", hl = request.text("language") ?: "en")
        request.text("cookie")?.let {
            tube.useLoginForBrowse = true
            tube.cookie = it
        }
        tube.visitorData = request.text("visitorData")
        // Same normalisation as upstream App.kt.
        tube.dataSyncId = request.text("dataSyncId")?.let {
            if (!it.contains("||")) it else if (it.endsWith("||")) it.substringBefore("||") else it.substringAfter("||")
        }
        extractor = InnerTubeExtractor(
            configParser = Parser(YtConfigParserImpl(http, tube, configs, logger)),
            cipherService = cipher,
            innerTube = tube,
            tokenProvider = Tokens,
            logger = logger,
        )
    }

    suspend fun prepare() {
        if (tube.visitorData == null) tube.visitorData = tube.fetchFreshVisitorData()
    }

    fun close() = http.close()
}

private class Parser(private val real: YtConfigParser) : YtConfigParser by real {
    override suspend fun fetchConfig(videoId: String, useLoginCookies: Boolean): PlayerConfig =
        try { real.fetchConfig(videoId, useLoginCookies) } catch (_: IllegalStateException) { real.fetchEmbeddedConfig(videoId, useLoginCookies = false) }
}

private object Configs : PlayerConfigRepository {
    override val enabled = true
    override val sourceUrl = "https://raw.githubusercontent.com/ZemerTeam/zemer-cipher/master/library/src/main/assets/player_configs.json"
    override val defaultSourceUrl = sourceUrl
    override var cachedJson = ""
    override var cachedAtMs = 0L
    override var cachedSourceUrl = ""
    override var cachedEtag = ""
}

/** The id of the request being answered. */
private var current: JsonPrimitive = JsonPrimitive(0)

/** BotGuard needs a browser, which only the app has: ask it and wait. */
private object Tokens : TokenProvider {
    override val capabilities = TokenProviderCapabilities(providers = setOf(PoTokenProviderKind.WEB_BOTGUARD), usesWebView = true)

    override suspend fun getPoToken(videoId: String, visitorData: String, cookie: String?): PoTokenResult? {
        println(buildJsonObject {
            put("id", current)
            putJsonObject("potoken") { put("videoId", videoId); put("visitorData", visitorData) }
        })
        val answer = readlnOrNull()?.let { Json.parseToJsonElement(it).jsonObject } ?: return null
        val player = answer.text("player") ?: return null
        val streaming = answer.text("streaming") ?: return null
        return PoTokenResult(playerRequestToken = player, streamingDataToken = streaming, visitorData = visitorData)
    }

    override suspend fun close() = Unit
}

private suspend fun extract(session: Session, videoId: String, quality: AudioQuality): ExtractedStream {
    val hints = ContentHints().withStreamCapabilities(allowHls = false, allowSabr = false, allowBoundedRange = true)
    val stream = session.extractor.extract(videoId, hints, emptySet(), quality, generateClientPlaybackNonce())
        ?: error("InnerTubeX returned no playable stream")
    // The app decodes AAC-LC only, not the HE-AAC that HIGH and LOW can pick; AUTO picks Opus.
    val undecodable = stream.codecs?.let { it.startsWith("mp4a") && it != "mp4a.40.2" } == true
    return if (undecodable && quality != AudioQuality.AUTO) extract(session, videoId, AudioQuality.AUTO) else stream
}

private fun dto(s: ExtractedStream) = buildJsonObject {
    put("url", s.audioUrl)
    putJsonObject("headers") { s.headers.forEach { (k, v) -> put(k, v) } }
    put("mimeType", s.mimeType.orEmpty() + s.codecs?.let { "; codecs=\"$it\"" }.orEmpty())
    put("expiresInSeconds", s.expiresAt?.let { (it - Clock.System.now()).inWholeSeconds.coerceAtLeast(1) } ?: 300)
    put("client", s.clientName)
    put("requireBoundedRange", s.requireBoundedRange)
    put("rangeChunkSizeBytes", s.rangeChunkSizeBytes)
    put("useRangeChunks", s.useRangeChunks)
    put("durationSec", s.mediaMetadata?.durationSeconds)
    put("bitrate", s.bitrate)
    put("loudnessLufs", s.perceptualLoudnessDb ?: s.loudnessDb?.minus(7.0))
}

fun main() = runBlocking {
    var settings: JsonObject? = null
    var session: Session? = null
    while (true) {
        val line = readlnOrNull() ?: break
        val request = Json.parseToJsonElement(line).jsonObject
        current = request["id"] as JsonPrimitive
        val videoId = request.text("videoId") ?: continue
        val reply = try {
            val wanted = JsonObject(request - "id" - "videoId" - "quality")
            if (wanted != settings) {
                session?.close()
                session = Session(request)
                settings = wanted
            }
            val s = session!!
            s.prepare()
            val quality = AudioQuality.entries.firstOrNull { it.name == request.text("quality") } ?: AudioQuality.AUTO
            val stream = try {
                extract(s, videoId, quality)
            } catch (e: StreamResolveException) {
                // YouTube now and then calls a song unavailable once and serves it the next time.
                extract(s, videoId, quality)
            }
            buildJsonObject { put("id", current); put("stream", dto(stream)) }
        } catch (e: Exception) {
            buildJsonObject {
                put("id", current)
                val gone = (e as? StreamResolveException)?.reason == StreamResolveException.Reason.UNAVAILABLE
                // The app matches this sentence to mark the song and skip it.
                put("error", if (gone) "This track isn't available on YouTube" else e.message ?: "error")
            }
        }
        println(reply)
    }
}
