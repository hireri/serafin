package fish.aveline.serafin

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.Image
import android.media.ImageReader
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.provider.Settings
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.ByteBuffer

/** What [Scanner.poll] answers; shared with `scan.rs`. */
private const val WAIT = 0
private const val LIVE = 1
private const val DENIED = 2
/** Denied for good: Android no longer shows its question, only the app's settings page can change it. */
private const val BLOCKED = 3
private const val NO_CAMERA = 4

/**
 * The camera behind the opening a pairing code is scanned through (`scan.rs` draws it). Runs only while Rust keeps polling for it
 * and the activity is in front: [stop] on leaving, and the next poll after coming back opens it again.
 */
internal class Scanner(private val host: SerafinActivity) {
    @Volatile private var asking = false
    @Volatile private var blocked = false
    @Volatile private var state = WAIT
    @Volatile private var failedAt = 0L

    // Only touched on the main thread.
    private var thread: HandlerThread? = null
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    /** Tells a camera that opens after [stop] that nobody wants it any more. */
    @Volatile private var run = 0

    /** From Rust's thread. `ask` puts Android's permission question up if it is needed. */
    fun poll(ask: Boolean): Int {
        if (!host.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) return NO_CAMERA
        if (host.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            if (ask && !asking) {
                asking = true
                host.runOnUiThread { host.requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST) }
            }
            return if (asking) WAIT else if (blocked) BLOCKED else DENIED
        }
        val retry = SystemClock.elapsedRealtime() - failedAt > 2000
        if (state != LIVE && retry) host.runOnUiThread { start() }
        return if (state == NO_CAMERA && failedAt == 0L) WAIT else state
    }

    fun answered(results: IntArray) {
        asking = false
        // Empty: the question was cut short, which is no answer.
        if (results.isNotEmpty()) {
            blocked = results[0] != PackageManager.PERMISSION_GRANTED && !host.shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)
        }
    }

    fun openSettings() = host.runOnUiThread {
        runCatching { host.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", host.packageName, null))) }
    }

    fun stop() {
        run++
        state = WAIT
        failedAt = 0
        runCatching { camera?.close() }
        camera = null
        // Closed on its own thread, after a frame it may be reading.
        val (r, t) = reader to thread
        reader = null
        thread = null
        if (t != null) {
            Handler(t.looper).post { r?.close() }
            t.quitSafely()
        }
    }

    private fun failed(why: Any) {
        System.err.println("camera: $why")
        stop()
        failedAt = SystemClock.elapsedRealtime()
        state = NO_CAMERA
    }

    @SuppressLint("MissingPermission")
    @Suppress("DEPRECATION")
    private fun start() {
        if (thread != null || !host.inFront) return
        val me = ++run
        try {
            val cams = host.getSystemService(CameraManager::class.java)
            val ids = cams.cameraIdList
            val id = ids.firstOrNull { cams.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK } ?: ids.first()
            val about = cams.getCameraCharacteristics(id)
            val sizes = about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)!!.getOutputSizes(ImageFormat.YUV_420_888)
            val size = sizes.filter { minOf(it.width, it.height) >= 720 }.minByOrNull { it.width * it.height } ?: sizes.maxBy { it.width * it.height }
            val sensor = about.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            val front = about.get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_FRONT
            val t = HandlerThread("scan").also { it.start(); thread = it }
            val h = Handler(t.looper)
            val r = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2).also { reader = it }
            var n = 0
            r.setOnImageAvailableListener({
                runCatching {
                    r.acquireLatestImage()?.use { img ->
                        if (me != run) return@use
                        val turned = host.windowManager.defaultDisplay.rotation * 90
                        show(img, if (front) (sensor + turned) % 360 else (sensor - turned + 360) % 360)
                        state = LIVE
                        // Every other frame is plenty to read, and leaves the picture smooth.
                        if (n++ % 2 == 0) read(img)?.let { if (me == run) nativeText(it) }
                    }
                }.onFailure { System.err.println("scan: $it") }
            }, h)
            fun main(f: () -> Unit) = host.runOnUiThread { if (me == run) f() }
            cams.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(c: CameraDevice) = host.runOnUiThread {
                    if (me != run) return@runOnUiThread c.close()
                    camera = c
                    runCatching {
                        c.createCaptureSession(listOf(r.surface), object : CameraCaptureSession.StateCallback() {
                            override fun onConfigured(s: CameraCaptureSession) = main {
                                runCatching {
                                    val req = c.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                                        addTarget(r.surface)
                                        set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                                    }
                                    s.setRepeatingRequest(req.build(), null, h)
                                }.onFailure { failed(it) }
                            }
                            override fun onConfigureFailed(s: CameraCaptureSession) = main { failed("not configured") }
                        }, h)
                    }.onFailure { failed(it) }
                }
                override fun onDisconnected(c: CameraDevice) { c.close(); main { failed("taken by another app") } }
                override fun onError(c: CameraDevice, error: Int) { c.close(); main { failed("error $error") } }
            }, h)
        } catch (e: Exception) {
            failed(e)
        }
    }

    /** The middle square of the picture, `turn` degrees clockwise. */
    private fun show(img: Image, turn: Int) {
        val p = img.planes
        nativeFrame(img.width, img.height, p[0].buffer, p[1].buffer, p[2].buffer, p[0].rowStride, p[1].rowStride, p[1].pixelStride, turn)
    }

    private val qr = QRCodeReader()
    private var luma = ByteArray(0)

    private fun read(img: Image): String? {
        val (y, stride) = img.planes[0].buffer to img.planes[0].rowStride
        val side = minOf(img.width, img.height)
        val size = stride * img.height
        if (luma.size != size) luma = ByteArray(size)
        y.rewind()
        y.get(luma, 0, minOf(y.remaining(), size))
        val from = PlanarYUVLuminanceSource(luma, stride, img.height, (img.width - side) / 2, (img.height - side) / 2, side, side, false)
        // Throws when there is no code in the picture, which is most of the time.
        return runCatching { qr.decode(BinaryBitmap(HybridBinarizer(from)), mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))).text }.getOrNull()
    }

    companion object {
        /** Its code among the activity's permission requests. */
        const val REQUEST = 3
        init { System.loadLibrary("serafin_app") }
        @JvmStatic external fun nativeFrame(w: Int, h: Int, y: ByteBuffer, u: ByteBuffer, v: ByteBuffer, yStride: Int, uvStride: Int, uvPixel: Int, turn: Int)
        @JvmStatic external fun nativeText(text: String)
    }
}
