package fish.aveline.serafin

import android.media.Image
import android.media.MediaCodec
import android.media.MediaDataSource
import android.media.MediaExtractor
import android.media.MediaFormat
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap

/**
 * Music videos on Android: the daemon's video-only stream goes through MediaExtractor and a hardware MediaCodec, and each frame is
 * converted to RGBA and handed to Rust (`video.rs`), whose bounded queue blocks [onFrame] so a paused player stalls the decoder.
 */
object VideoDecoder {
    init { System.loadLibrary("serafin_app") }

    /** Implemented in Rust; false means the stream was closed, so stop. */
    @JvmStatic external fun onFrame(id: Int, ptsUs: Long, w: Int, h: Int, rgba: ByteArray): Boolean
    /** Implemented in Rust; the decoder is done (end of stream, error or closed). */
    @JvmStatic external fun onEnd(id: Int)

    private val live = ConcurrentHashMap<Int, Thread>()

    fun open(id: Int, url: String, token: String) {
        live[id] = Thread({ try { run(id, url, token) } finally { live.remove(id); onEnd(id) } }, "video-$id").also { it.start() }
    }

    fun close(id: Int) { live.remove(id)?.interrupt() }

    private fun run(id: Int, url: String, token: String) {
        val ex = MediaExtractor()
        var codec: MediaCodec? = null
        try {
            ex.setDataSource(HttpSource(url, token))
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
                    open = onFrame(id, info.presentationTimeUs, img.width, img.height, rgba(img))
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

    /** YUV_420_888 to RGBA, BT.709 limited range (what YouTube's video is). */
    private fun rgba(img: Image): ByteArray {
        val (w, h) = img.width to img.height
        val (py, pu, pv) = img.planes.let { Triple(it[0], it[1], it[2]) }
        val (yb, ub, vb) = Triple(py.buffer, pu.buffer, pv.buffer)
        val out = ByteArray(w * h * 4)
        var o = 0
        for (j in 0 until h) {
            val yr = j * py.rowStride
            val ur = (j shr 1) * pu.rowStride
            val vr = (j shr 1) * pv.rowStride
            for (i in 0 until w) {
                val c = 298 * ((yb.get(yr + i).toInt() and 255) - 16)
                val u = (ub.get(ur + (i shr 1) * pu.pixelStride).toInt() and 255) - 128
                val v = (vb.get(vr + (i shr 1) * pv.pixelStride).toInt() and 255) - 128
                out[o++] = ((c + 459 * v + 128) shr 8).coerceIn(0, 255).toByte()
                out[o++] = ((c - 55 * u - 136 * v + 128) shr 8).coerceIn(0, 255).toByte()
                out[o++] = ((c + 541 * u + 128) shr 8).coerceIn(0, 255).toByte()
                out[o++] = -1
            }
        }
        return out
    }

    /** The daemon's stream has no Range support, so this reads it once, front to back; the first bytes are kept for the extractor's re-reads of the header. */
    private class HttpSource(url: String, token: String) : MediaDataSource() {
        private val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            setRequestProperty("X-Metrolist-Token", token); connectTimeout = 10_000; readTimeout = 40_000 // a first open extracts the stream, ~10 s
        }
        private val input: InputStream = conn.inputStream
        private val head = java.io.ByteArrayOutputStream()
        private var pos = 0L

        @Synchronized override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
            if (position < pos) {
                val h = head.toByteArray()
                if (position >= h.size) return -1
                val n = minOf(size, h.size - position.toInt())
                System.arraycopy(h, position.toInt(), buffer, offset, n)
                return n
            }
            while (pos < position) { // skipped bytes still count towards the kept head
                val tmp = ByteArray(minOf(65536L, position - pos).toInt())
                val n = input.read(tmp)
                if (n < 0) return -1
                keep(tmp, n)
            }
            val n = input.read(buffer, offset, size)
            if (n > 0) keep(buffer.copyOfRange(offset, offset + n), n)
            return n
        }

        private fun keep(b: ByteArray, n: Int) { if (head.size() < HEAD) head.write(b, 0, minOf(n, HEAD - head.size())); pos += n }
        override fun getSize() = -1L
        override fun close() { runCatching { conn.disconnect() } }
        private companion object { const val HEAD = 1 shl 20 }
    }
}
