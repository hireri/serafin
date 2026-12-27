package dev.metrolist.desktop

import android.net.ConnectivityManager
import com.metrolist.innertube.YouTube
import com.metrolist.music.utils.InnerTubeXPlayer
import com.metrolist.innertubex.extraction.AudioQuality as InnerTubeXAudioQuality
import com.metrolist.innertubex.extraction.ContentHints
import com.metrolist.innertubex.extraction.generateClientPlaybackNonce
import com.metrolist.innertubex.sabr.SabrBootstrap
import com.metrolist.innertubex.sabr.SabrVideoStream
import kotlinx.coroutines.flow.Flow
import java.util.concurrent.ConcurrentHashMap

object Services {
    init {
        InnerTubeXPlayer.initialize(com.metrolist.music.utils.appContext())
        PoToken.install()
    }

    /** The stream URL plus the headers the player must send with it (upstream InnerTubeXPlayer, unmodified). */
    suspend fun stream(videoId: String): StreamDto {
        val data = InnerTubeXPlayer.playerResponseForPlayback(videoId, null, Settings.audioQuality(), com.metrolist.music.utils.AppContext.connectivity ?: ConnectivityManager()).getOrThrow()
        return StreamDto(
            url = data.streamUrl,
            headers = data.streamHeaders,
            mimeType = data.format.mimeType,
            expiresInSeconds = data.streamExpiresInSeconds,
            client = data.streamClient,
            requireBoundedRange = data.requireBoundedRange,
            rangeChunkSizeBytes = data.rangeChunkSizeBytes,
            useRangeChunks = data.useRangeChunks,
            bitrate = data.format.bitrate,
            loudnessLufs = data.audioConfig?.let { it.perceptualLoudnessDb ?: it.loudnessDb?.plus(-7.0) },
            durationSec = data.videoDetails?.lengthSeconds?.toIntOrNull()?.takeIf { it > 0 }
                ?: data.format.approxDurationMs?.toLongOrNull()?.div(1000)?.toInt(),
        )
    }

    private val videoBootstraps = ConcurrentHashMap<String, Pair<Long, SabrBootstrap>>()

    /**
     * SABR session for a song's video track, cached ten minutes per song so seeks and quality changes don't re-extract (~3-10 s).
     * YouTube serves video only over SABR here.
     */
    suspend fun videoBootstrap(videoId: String, maxHeight: Int): SabrBootstrap {
        val b = videoBootstraps[videoId]?.takeIf { System.currentTimeMillis() - it.first < 10 * 60_000 }?.second
            ?: extractVideo(videoId).also { videoBootstraps[videoId] = System.currentTimeMillis() to it }
        // The desktop client decodes with stock ffmpeg: prefer H.264, then VP9 (AV1 decoders are rarely installed), tallest within the cap.
        val pick = b.videoVariants.filter { it.height <= maxHeight && !it.mimeType.contains("av01") }
            .maxWithOrNull(compareBy({ it.mimeType.contains("avc1") }, { it.height }))
        return pick?.let {
            b.copy(selectedVideoFormat = it.format, selectedVideoWidth = it.width, selectedVideoHeight = it.height,
                selectedVideoMimeType = it.mimeType, selectedVideoContentLengthBytes = it.contentLengthBytes, selectedVideoBitrate = it.bitrate)
        } ?: b
    }

    private suspend fun extractVideo(videoId: String): SabrBootstrap {
        InnerTubeXPlayer.prewarm()
        val extractor = InnerTubeXPlayer.extractor()
        // The client's tallest choice, so every quality it offers is among the variants.
        val hints = ContentHints(wantVideo = true, maxVideoHeight = 1080).withStreamCapabilities(allowHls = false, allowSabr = true, allowBoundedRange = true)
        val s = extractor.extract(videoId, hints, emptySet(), InnerTubeXAudioQuality.LOW, generateClientPlaybackNonce()) ?: error("no stream for $videoId")
        return s.sabrVideoBootstrap ?: error("no video stream for $videoId")
    }

    /** The video track as one progressive stream from `startMs`. The HTTP response's backpressure paces it to the client. */
    fun videoBytes(b: SabrBootstrap, startMs: Long): Flow<ByteArray> {
        val t0 = System.currentTimeMillis()
        return SabrVideoStream(
            httpClient = YouTube.extractionTransport().httpClient,
            bootstrap = b,
            playbackPositionMs = { startMs + System.currentTimeMillis() - t0 },
            initialPlayerTimeMs = startMs,
        ).bytes()
    }
}
