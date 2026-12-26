import com.metrolist.innertubex.InnerTube
import com.metrolist.innertubex.cipher.PlayerConfigRepository
import com.metrolist.innertubex.cipher.RemotePlayerConfigStore
import com.metrolist.innertubex.cipher.YouTubeCipherService
import com.metrolist.innertubex.extraction.ContentHints
import com.metrolist.innertubex.extraction.InnerTubeExtractor
import com.metrolist.innertubex.extraction.PlayerConfig
import com.metrolist.innertubex.extraction.YtConfigParser
import com.metrolist.innertubex.extraction.YtConfigParserImpl
import io.ktor.client.HttpClient
import io.ktor.client.HttpClientConfig
import io.ktor.client.plugins.HttpTimeout
import io.ktor.client.plugins.compression.ContentEncoding
import io.ktor.client.plugins.contentnegotiation.ContentNegotiation
import io.ktor.serialization.kotlinx.json.json
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import kotlin.time.Clock

/** The same setup as the desktop daemon's (InnerTubeXPlayer.kt), without PO tokens, which need a web view. */
class Streams(client: (HttpClientConfig<*>.() -> Unit) -> HttpClient) {
    private val http = client {
        expectSuccess = false
        install(ContentNegotiation) { json(Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }) }
        install(ContentEncoding) { gzip(0.9F); deflate(0.8F) }
        install(HttpTimeout) { requestTimeoutMillis = 60_000; connectTimeoutMillis = 30_000; socketTimeoutMillis = 60_000 }
    }

    private val extractor = run {
        val tube = InnerTube(http)
        val configs = RemotePlayerConfigStore(http, Configs)
        InnerTubeExtractor(configParser = Parser(YtConfigParserImpl(http, tube, configs)), cipherService = YouTubeCipherService(http, configs), innerTube = tube)
    }

    /** `StreamDto` as JSON, or `{"error": …}`. */
    suspend fun resolve(id: String): String = try {
        val hints = ContentHints().withStreamCapabilities(allowHls = false, allowSabr = false, allowBoundedRange = true)
        val s = extractor.extract(videoId = id, hints = hints) ?: error("InnerTubeX returned no playable stream")
        buildJsonObject {
            put("url", s.audioUrl)
            putJsonObject("headers") { s.headers.forEach { (k, v) -> put(k, v) } }
            put("mimeType", s.mimeType + s.codecs?.let { "; codecs=\"$it\"" }.orEmpty())
            put("expiresInSeconds", s.expiresAt?.let { (it - Clock.System.now()).inWholeSeconds.coerceAtLeast(1) } ?: 300)
            put("client", s.clientName)
            put("requireBoundedRange", s.requireBoundedRange)
            put("rangeChunkSizeBytes", s.rangeChunkSizeBytes)
            put("useRangeChunks", s.useRangeChunks)
            put("durationSec", s.mediaMetadata?.durationSeconds)
            put("bitrate", s.bitrate)
            put("loudnessLufs", s.perceptualLoudnessDb ?: s.loudnessDb?.minus(7.0))
        }.toString()
    } catch (e: Exception) {
        buildJsonObject { put("error", JsonPrimitive("${e::class.simpleName}: ${e.message}")) }.toString()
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
}
