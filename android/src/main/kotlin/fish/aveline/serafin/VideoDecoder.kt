package fish.aveline.serafin

import android.media.Image
import android.media.MediaCodec
import androidx.media3.exoplayer.MediaExtractorCompat
import android.media.MediaFormat
import java.util.concurrent.ConcurrentHashMap

/**
 * Music videos on Android: the daemon's video-only stream goes through MediaExtractorCompat and a MediaCodec, and each frame's YUV planes are handed to Rust, which converts them (`video.rs`), whose bounded queue blocks [onFrame] so a paused player stalls the decoder.
 */
object VideoDecoder {
    init { System.loadLibrary("serafin_app") }

    /** Implemented in Rust; false means the stream was closed, so stop. */
    @JvmStatic external fun onFrame(id: Int, ptsUs: Long, w: Int, h: Int, y: java.nio.ByteBuffer, u: java.nio.ByteBuffer, v: java.nio.ByteBuffer, yStride: Int, uvStride: Int, uvPixel: Int): Boolean
    /** Implemented in Rust; the decoder is done (end of stream, error or closed). */
    @JvmStatic external fun onEnd(id: Int)

    private val live = ConcurrentHashMap<Int, Thread>()

    fun open(id: Int, url: String, token: String) {
        live[id] = Thread({ try { run(id, url, token) } finally { live.remove(id); onEnd(id) } }, "video-$id").also { it.start() }
    }

    fun close(id: Int) { live.remove(id)?.interrupt() }

    private fun run(id: Int, url: String, token: String) {
        val ex = MediaExtractorCompat(com.metrolist.music.utils.AppContext.context!!)
        var codec: MediaCodec? = null
        try {
            // Media3's extractors read only as far as they need (the framework's waits for ~1 MB, which the paced stream takes a minute to deliver).
            ex.setDataSource(com.metrolist.music.utils.AppContext.context!!, android.net.Uri.parse(url), mapOf("X-Metrolist-Token" to token))
            val t = (0 until ex.trackCount).first { ex.getTrackFormat(it).getString(MediaFormat.KEY_MIME)!!.startsWith("video/") }
            ex.selectTrack(t)
            val fmt = ex.getTrackFormat(t)
            codec = MediaCodec.createDecoderByType(fmt.getString(MediaFormat.KEY_MIME)!!).apply { configure(fmt, null, null, 0); start() }
            val info = MediaCodec.BufferInfo()
            var inDone = false
            while (!Thread.currentThread().isInterrupted) {
                if (!inDone) {
                    val i = codec.dequeueInputBuffer(10_000)
                    if (i >= 0) {
                        val n = ex.readSampleData(codec.getInputBuffer(i)!!, 0)
                        if (n < 0) { codec.queueInputBuffer(i, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM); inDone = true }
                        else { codec.queueInputBuffer(i, 0, n, ex.sampleTime, 0); ex.advance() }
                    }
                }
                val o = codec.dequeueOutputBuffer(info, 10_000)
                if (o < 0) continue
                var open = true
                if (info.size > 0) codec.getOutputImage(o)?.use { img ->
                    val p = img.planes
                    open = onFrame(id, info.presentationTimeUs, img.width, img.height, p[0].buffer, p[1].buffer, p[2].buffer, p[0].rowStride, p[1].rowStride, p[1].pixelStride)
                }
                codec.releaseOutputBuffer(o, false)
                if (!open || info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
            }
        } catch (e: Exception) {
            if (e !is InterruptedException) System.err.println("video $id: $e")
        } finally {
            runCatching { codec?.stop() }; runCatching { codec?.release() }; runCatching { ex.release() }
        }
    }
}
