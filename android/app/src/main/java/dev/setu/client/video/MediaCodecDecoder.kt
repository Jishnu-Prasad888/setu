package dev.setu.client.video

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import java.util.ArrayDeque

/**
 * Low-latency H.264 decoder that renders straight to a [Surface].
 *
 * Buffering (docs/VIDEO_PIPELINE.md, "Android" row): at most [MAX_PENDING]
 * access units wait for a free codec input buffer. If that fills, everything
 * pending is dropped, non-key AUs are refused until the next IDR, and
 * [onNeedKeyframe] is called once, mirroring the host-side queue policy.
 *
 * presentationTimeUs carries the host capture timestamp, so it is unique per
 * frame and lets us measure decode latency.
 */
class MediaCodecDecoder(
    private val surface: Surface,
    private val width: Int,
    private val height: Int,
    private val onNeedKeyframe: () -> Unit,
    private val stats: DecoderStats,
) {
    private val thread = HandlerThread("setu-decoder").apply { start() }
    private val handler = Handler(thread.looper)
    private val lock = Object()
    private val freeInputs = ArrayDeque<Int>()
    private val pending = ArrayDeque<Pending>()
    private val queuedAt = HashMap<Long, Long>() // pts -> elapsedRealtimeNanos at queue time
    private var waitingForKey = true // first AU decoded must be an IDR
    private var codec: MediaCodec? = null
    @Volatile private var released = false

    private class Pending(val data: ByteArray, val ptsUs: Long, val key: Boolean)

    fun start() {
        val mime = MediaFormat.MIMETYPE_VIDEO_AVC
        val format = MediaFormat.createVideoFormat(mime, width, height).apply {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            setInteger(MediaFormat.KEY_PRIORITY, 0) // realtime
        }
        val name = MediaCodecList(MediaCodecList.REGULAR_CODECS).findDecoderForFormat(format)
        val c = if (name != null) MediaCodec.createByCodecName(name) else MediaCodec.createDecoderByType(mime)
        stats.decoderName = c.name
        c.setCallback(callback, handler)
        c.configure(format, surface, null, 0)
        c.start()
        codec = c
        Log.i(TAG, "decoder ${c.name} started ${width}x$height")
    }

    /**
     * Called from the network thread for every video AU. [preroll] AUs were
     * buffered before the codec existed and bypass the pending cap (the codec
     * may not have announced its input buffers yet).
     */
    fun feed(data: ByteArray, ptsUs: Long, isKeyframe: Boolean, preroll: Boolean = false) {
        var needKey = false
        synchronized(lock) {
            if (released) return
            if (waitingForKey && !isKeyframe) {
                stats.dropped++
                return
            }
            waitingForKey = false
            if (!preroll && pending.size >= MAX_PENDING) {
                stats.dropped += pending.size + 1L
                pending.clear()
                if (!isKeyframe) {
                    waitingForKey = true
                    needKey = true
                }
            }
            if (!waitingForKey) {
                pending.addLast(Pending(data, ptsUs, isKeyframe))
                drainLocked()
            }
        }
        if (needKey) onNeedKeyframe()
    }

    private fun drainLocked() {
        val c = codec ?: return
        while (pending.isNotEmpty() && freeInputs.isNotEmpty()) {
            val p = pending.removeFirst()
            val idx = freeInputs.removeFirst()
            try {
                val buf = c.getInputBuffer(idx) ?: continue
                buf.clear()
                if (p.data.size > buf.capacity()) {
                    Log.w(TAG, "AU ${p.data.size} B exceeds input buffer ${buf.capacity()} B; dropping")
                    stats.dropped++
                    c.queueInputBuffer(idx, 0, 0, p.ptsUs, 0)
                    waitingForKey = true
                    handler.post { onNeedKeyframe() }
                    continue
                }
                buf.put(p.data)
                queuedAt[p.ptsUs] = SystemClock.elapsedRealtimeNanos()
                if (queuedAt.size > 256) queuedAt.clear() // bound in case outputs are skipped
                c.queueInputBuffer(idx, 0, p.data.size, p.ptsUs, if (p.key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
            } catch (e: IllegalStateException) {
                Log.w(TAG, "queueInputBuffer failed", e)
                return
            }
        }
    }

    private val callback = object : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {
            synchronized(lock) {
                freeInputs.addLast(index)
                drainLocked()
            }
        }

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            val t0 = synchronized(lock) { queuedAt.remove(info.presentationTimeUs) }
            if (t0 != null) stats.recordDecode((SystemClock.elapsedRealtimeNanos() - t0) / 1_000_000.0)
            try {
                // Render immediately: no app-side pacing in M1.
                codec.releaseOutputBuffer(index, info.size > 0)
            } catch (e: IllegalStateException) {
                Log.w(TAG, "releaseOutputBuffer failed", e)
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) {
            Log.e(TAG, "codec error (transient=${e.isTransient}, recoverable=${e.isRecoverable})", e)
            synchronized(lock) {
                pending.clear()
                waitingForKey = true
            }
            onNeedKeyframe()
        }

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {
            Log.i(TAG, "output format: $format")
        }
    }

    fun release() {
        synchronized(lock) {
            if (released) return
            released = true
            pending.clear()
            freeInputs.clear()
        }
        try {
            codec?.stop()
        } catch (_: IllegalStateException) {
        }
        codec?.release()
        codec = null
        thread.quitSafely()
    }

    companion object {
        private const val TAG = "SetuDecoder"
        const val MAX_PENDING = 4

        /** Describe every H.264 decoder on this device (Diagnostics + capabilities). */
        fun describeAvcDecoders(): List<AvcDecoder> =
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
                .filter { !it.isEncoder && it.supportedTypes.any { t -> t.equals(MediaFormat.MIMETYPE_VIDEO_AVC, true) } }
                .map { info ->
                    val caps = info.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                    val v = caps.videoCapabilities
                    AvcDecoder(
                        name = info.name,
                        hardware = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) info.isHardwareAccelerated else !info.name.startsWith("OMX.google"),
                        lowLatency = caps.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency),
                        maxWidth = v.supportedWidths.upper,
                        maxHeight = v.supportedHeights.upper,
                        profiles = caps.profileLevels.map { it.profile }.distinct(),
                        fps1080 = runCatching { v.getSupportedFrameRatesFor(1920, 1080).upper }.getOrNull(),
                    )
                }
    }
}

data class AvcDecoder(
    val name: String,
    val hardware: Boolean,
    val lowLatency: Boolean,
    val maxWidth: Int,
    val maxHeight: Int,
    val profiles: List<Int>,
    val fps1080: Double?,
)
