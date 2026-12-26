package dev.metrolist.desktop

import com.metrolist.music.utils.DesktopPaths
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.io.File

@Serializable data class YouTubeCreds(val cookie: String, val visitorData: String? = null, val dataSyncId: String? = null)

/** What this side needs of `credentials.json`. The engine owns the file: it is only ever read here. */
@Serializable data class StoredCreds(val youtube: YouTubeCreds? = null, val youtubeEnabled: Boolean = true)

private val credsJson = Json { ignoreUnknownKeys = true }

fun storedCreds(): StoredCreds =
    runCatching { credsJson.decodeFromString<StoredCreds>(File(DesktopPaths.dataDir, "credentials.json").readText()) }.getOrDefault(StoredCreds())

@Serializable
data class StreamDto(
    val url: String,
    val headers: Map<String, String>,
    val mimeType: String,
    val expiresInSeconds: Int,
    val client: String,
    val requireBoundedRange: Boolean,
    val rangeChunkSizeBytes: Long,
    val useRangeChunks: Boolean,
    /** Track length from the player response; catalogue entries for videos often carry none. */
    val durationSec: Int? = null,
    /** Bits per second. */
    val bitrate: Int? = null,
    /** Measured loudness in LUFS as upstream normalization computes it (perceptual, else loudnessDb shifted by the AGGRESSIVE target). */
    val loudnessLufs: Double? = null,
)
