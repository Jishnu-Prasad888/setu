package dev.setu.client.video

/**
 * Rolling client-side metrics. Written from decoder/network threads, read by
 * the UI and the stats reporter, so everything goes through one lock.
 */
class DecoderStats {
    @Volatile var decoderName: String = "-"
    @Volatile var dropped: Long = 0

    /** Called once per session, from the decoder thread, when the first picture is out. */
    @Volatile var onFirstDecode: (() -> Unit)? = null

    private val lock = Any()
    private val decodeMs = Ring(240)
    private val transportMs = Ring(240)
    private var framesReceived = 0L
    private var framesDecoded = 0L
    private var bytesReceived = 0L

    // Snapshot used to compute rates.
    private var lastT = System.nanoTime()
    private var lastRx = 0L
    private var lastDec = 0L

    fun recordReceive(bytes: Int, transportLatencyMs: Double?) = synchronized(lock) {
        framesReceived++
        bytesReceived += bytes
        if (transportLatencyMs != null) transportMs.add(transportLatencyMs)
    }

    fun recordDecode(ms: Double) {
        val first = synchronized(lock) {
            framesDecoded++
            decodeMs.add(ms)
            framesDecoded == 1L
        }
        if (first) onFirstDecode?.invoke()
    }

    /** Start a new session's numbers. */
    fun reset() = synchronized(lock) {
        dropped = 0
        decoderName = "-"
        decodeMs.clear()
        transportMs.clear()
        framesReceived = 0; framesDecoded = 0; bytesReceived = 0
        lastT = System.nanoTime(); lastRx = 0; lastDec = 0
    }

    fun snapshot(): Snapshot = synchronized(lock) {
        val now = System.nanoTime()
        val dt = ((now - lastT) / 1e9).coerceAtLeast(1e-3)
        val s = Snapshot(
            receiveFps = (framesReceived - lastRx) / dt,
            decodeFps = (framesDecoded - lastDec) / dt,
            decodeP50 = decodeMs.percentile(0.5),
            decodeP95 = decodeMs.percentile(0.95),
            transportP50 = transportMs.percentile(0.5),
            dropped = dropped,
            bytesReceived = bytesReceived,
            decoder = decoderName,
        )
        lastT = now; lastRx = framesReceived; lastDec = framesDecoded
        s
    }

    data class Snapshot(
        val receiveFps: Double,
        val decodeFps: Double,
        val decodeP50: Double,
        val decodeP95: Double,
        val transportP50: Double,
        val dropped: Long,
        val bytesReceived: Long,
        val decoder: String,
    )

    private class Ring(cap: Int) {
        private val v = DoubleArray(cap)
        private var n = 0
        private var i = 0
        fun add(x: Double) {
            v[i] = x; i = (i + 1) % v.size; if (n < v.size) n++
        }
        fun clear() {
            n = 0; i = 0
        }
        fun percentile(p: Double): Double {
            if (n == 0) return Double.NaN
            val s = v.copyOf(n).sorted()
            return s[((n - 1) * p).toInt()]
        }
    }
}
