package dev.setu.client.session

import android.os.Build
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import dev.setu.client.protocol.Channel
import dev.setu.client.protocol.Frame
import dev.setu.client.protocol.FrameReader
import dev.setu.client.audio.MediaVolume
import dev.setu.client.audio.PcmPlayer
import dev.setu.client.protocol.FrameWriter
import dev.setu.client.video.DecoderStats
import dev.setu.client.video.MediaCodecDecoder
import dev.setu.protocol.v1.AudioVolume
import dev.setu.protocol.v1.ClientCapabilities
import dev.setu.protocol.v1.ClientStats
import dev.setu.protocol.v1.Codec
import dev.setu.protocol.v1.ControlMessage
import dev.setu.protocol.v1.DecoderInfo
import dev.setu.protocol.v1.Hello
import dev.setu.protocol.v1.KeyframeRequest
import dev.setu.protocol.v1.Ping
import dev.setu.protocol.v1.Role
import dev.setu.protocol.v1.SessionStop
import dev.setu.protocol.v1.TouchEvent
import dev.setu.protocol.v1.VideoConfig
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

sealed interface SessionState {
    data object Idle : SessionState
    data class Connecting(val target: String) : SessionState
    data class Streaming(val target: String, val config: VideoConfig?) : SessionState
    data class Failed(val reason: String) : SessionState
}

data class DisplayInfo(val width: Int, val height: Int, val refreshMilliHz: Int, val densityDpi: Int)

/**
 * One host connection. The host listens; the client connects (M1).
 *
 * Threads: a blocking read loop on Dispatchers.IO, a ping/stats loop, and
 * the decoder's own HandlerThread. The video Surface comes and goes with the
 * UI and is attached via [attachSurface]/[detachSurface].
 */
class ClientSession(private val display: DisplayInfo, private val volume: MediaVolume) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow<SessionState>(SessionState.Idle)
    val state: StateFlow<SessionState> = _state
    val stats = DecoderStats()

    private val _snapshot = MutableStateFlow<DecoderStats.Snapshot?>(null)
    val snapshot: StateFlow<DecoderStats.Snapshot?> = _snapshot

    /** True once the current session has shown its first picture. */
    private val _hasPicture = MutableStateFlow(false)
    val hasPicture: StateFlow<Boolean> = _hasPicture

    /** True once the current session has sent any of the computer's sound. */
    private val _hasSound = MutableStateFlow(false)
    val hasSound: StateFlow<Boolean> = _hasSound

    init {
        stats.onFirstDecode = { _hasPicture.value = true }
    }

    @Volatile private var socket: Socket? = null
    @Volatile private var writer: FrameWriter? = null
    @Volatile private var config: VideoConfig? = null
    @Volatile private var surface: Surface? = null
    @Volatile private var decoder: MediaCodecDecoder? = null
    private val decoderLock = Any()

    /** AUs from the latest keyframe on, received before the decoder exists (guarded by decoderLock). */
    private val preroll = ArrayList<Preroll>()

    private class Preroll(val data: ByteArray, val ptsUs: Long, val key: Boolean)
    private val seq = AtomicLong(0)
    /** Touches are written off the UI thread, in order. */
    private val inputThread = Executors.newSingleThreadExecutor()
    private val clock = ClockSync()
    /** The computer's sound, if the host sends it. */
    private val sound = PcmPlayer()
    /** The level the host knows of; null until reported (guarded by volumeLock). */
    private var reportedVolume: Int? = null
    private val volumeLock = Any()
    private var job: Job? = null

    /** Outgoing connection (manual address, e.g. over Wi-Fi). */
    fun connect(host: String, port: Int) = start("$host:$port") {
        Socket().apply {
            tcpNoDelay = true
            connect(InetSocketAddress(host, port), 3000)
        }
    }

    /**
     * Use a connection the host opened to us (USB tethering: Android routes
     * the app's outgoing connections over Wi-Fi, so the host dials in).
     */
    fun adopt(s: Socket) = start(s.inetAddress.hostAddress ?: "host") { s.apply { tcpNoDelay = true } }

    private fun start(target: String, open: () -> Socket) {
        disconnect("reconnect")
        stats.reset()
        _snapshot.value = null
        _hasPicture.value = false
        _hasSound.value = false
        synchronized(volumeLock) { reportedVolume = null }
        // Not yet known whether this host takes volume reports.
        config = null
        _state.value = SessionState.Connecting(target)
        job = scope.launch {
            try {
                val s = open()
                // The host sends video, or at least a keepalive frame, every
                // 100 ms plus pongs; 4 s of silence means the link is gone.
                s.soTimeout = 4000
                socket = s
                val w = FrameWriter(BufferedOutputStream(s.getOutputStream(), 64 * 1024))
                writer = w
                sendHandshake()
                _state.value = SessionState.Streaming(target, null)
                launch { pingAndStatsLoop() }
                readLoop(FrameReader(DataInputStream(BufferedInputStream(s.getInputStream(), 256 * 1024))), target)
                fail("host closed the connection")
            } catch (e: Exception) {
                if (isActive) fail(e.message ?: e.javaClass.simpleName)
            }
        }
    }

    private fun fail(reason: String) {
        Log.w(TAG, "session ended: $reason")
        closeTransport()
        releaseDecoder()
        sound.stop()
        _state.value = SessionState.Failed(reason)
    }

    fun disconnect(reason: String = "user") {
        val w = writer
        if (w != null) runCatching { sendControl(ControlMessage.newBuilder().setSessionStop(SessionStop.newBuilder().setReason(reason)).build()) }
        job?.cancel()
        job = null
        closeTransport()
        releaseDecoder()
        sound.stop()
        _state.value = SessionState.Idle
    }

    /** Send finger events to the host (only if its video config allows touch). */
    fun sendTouch(events: List<TouchEvent>) {
        val w = writer ?: return
        if (events.isEmpty() || config?.touch != true || inputThread.isShutdown) return
        inputThread.execute {
            runCatching {
                for (e in events) {
                    w.write(Frame.of(Channel.INPUT, 0, seq.getAndIncrement(), nowUs(), e.toByteArray()))
                }
            }
        }
    }

    fun close() {
        disconnect("app closed")
        inputThread.shutdown()
        scope.cancel()
    }

    fun attachSurface(s: Surface) {
        surface = s
        maybeStartDecoder()
    }

    fun detachSurface() {
        surface = null
        releaseDecoder()
    }

    private fun closeTransport() {
        runCatching { socket?.close() }
        socket = null
        writer = null
    }

    private fun sendHandshake() {
        sendControl(
            ControlMessage.newBuilder().setHello(
                Hello.newBuilder()
                    .setProtoVersion(1)
                    .setRole(Role.ROLE_CLIENT)
                    .setDeviceId("${Build.MANUFACTURER}-${Build.MODEL}")
                    .setSoftware("setu-android/0.0.1 (API ${Build.VERSION.SDK_INT})"),
            ).build(),
        )
        val caps = ClientCapabilities.newBuilder()
            .setDisplayWidth(display.width)
            .setDisplayHeight(display.height)
            .setDisplayRefreshMillihz(display.refreshMilliHz)
            .setDensityDpi(display.densityDpi)
            .setAudio(true)
        for (d in MediaCodecDecoder.describeAvcDecoders()) {
            caps.addDecoders(
                DecoderInfo.newBuilder()
                    .setCodec(Codec.CODEC_H264)
                    .setName(d.name)
                    .setHardware(d.hardware)
                    .setLowLatency(d.lowLatency)
                    .setMaxWidth(d.maxWidth)
                    .setMaxHeight(d.maxHeight)
                    .addAllProfiles(d.profiles),
            )
        }
        sendControl(ControlMessage.newBuilder().setClientCapabilities(caps).build())
    }

    private fun sendControl(msg: ControlMessage) {
        val w = writer ?: return
        w.write(Frame.of(Channel.CONTROL, 0, seq.getAndIncrement(), nowUs(), msg.toByteArray()))
    }

    private fun requestKeyframe() {
        scope.launch {
            runCatching { sendControl(ControlMessage.newBuilder().setKeyframeRequest(KeyframeRequest.getDefaultInstance()).build()) }
        }
    }

    private fun readLoop(reader: FrameReader, target: String) {
        while (true) {
            val f = reader.read() ?: return
            when (f.header.channel) {
                Channel.VIDEO -> {
                    val latency = clock.offsetUs()?.let { off -> (nowUs() + off - f.header.captureTsUs) / 1000.0 }
                    stats.recordReceive(f.payload.size, latency)
                    feedOrPreroll(f.payload, f.header.captureTsUs, f.header.isKeyframe)
                }
                Channel.AUDIO -> {
                    _hasSound.value = true
                    sound.play(f.payload)
                }
                Channel.CONTROL -> handleControl(ControlMessage.parseFrom(f.payload), target)
                Channel.TELEMETRY, Channel.INPUT -> Unit // not used by the host in M1
            }
        }
    }

    private fun handleControl(msg: ControlMessage, target: String) {
        when (msg.msgCase) {
            ControlMessage.MsgCase.HELLO -> Log.i(TAG, "host: ${msg.hello.software} (${msg.hello.deviceId})")
            ControlMessage.MsgCase.VIDEO_CONFIG -> {
                Log.i(TAG, "video config: ${msg.videoConfig}")
                config = msg.videoConfig
                releaseDecoder()
                maybeStartDecoder()
                _state.value = SessionState.Streaming(target, msg.videoConfig)
            }
            ControlMessage.MsgCase.AUDIO_VOLUME -> synchronized(volumeLock) {
                volume.percent = msg.audioVolume.percent
                // The tablet's steps are coarse; this is not a change to report.
                reportedVolume = volume.percent
            }
            ControlMessage.MsgCase.PONG -> clock.onPong(msg.pong.t0Us, msg.pong.t1Us, nowUs())
            ControlMessage.MsgCase.SESSION_STOP -> throw IllegalStateException("host stopped: ${msg.sessionStop.reason}")
            else -> Log.d(TAG, "ignoring control ${msg.msgCase}")
        }
    }

    /**
     * The host starts sending as soon as the handshake ends, which is usually
     * before the SurfaceView is ready. Keep everything from the newest IDR
     * onwards (bounded) so the decoder can start without waiting for a
     * keyframe round trip.
     */
    private fun feedOrPreroll(data: ByteArray, ptsUs: Long, key: Boolean) {
        val d = synchronized(decoderLock) {
            decoder ?: run {
                if (key) {
                    stats.dropped += preroll.size.toLong()
                    preroll.clear()
                }
                if ((key || preroll.isNotEmpty()) && preroll.size < PREROLL_MAX) {
                    preroll.add(Preroll(data, ptsUs, key))
                } else {
                    stats.dropped++
                }
                null
            }
        }
        d?.feed(data, ptsUs, key)
    }

    private fun maybeStartDecoder() {
        synchronized(decoderLock) {
            if (decoder != null) return
            val s = surface ?: return
            val c = config ?: return
            val d = MediaCodecDecoder(s, c.width, c.height, ::requestKeyframe, stats)
            try {
                d.start()
                decoder = d
                if (preroll.isEmpty()) {
                    requestKeyframe()
                } else {
                    preroll.forEach { d.feed(it.data, it.ptsUs, it.key, preroll = true) }
                    Log.i(TAG, "decoder started with ${preroll.size} pre-rolled AUs")
                    preroll.clear()
                }
            } catch (e: Exception) {
                Log.e(TAG, "decoder start failed", e)
                d.release()
                _state.value = SessionState.Failed("decoder: ${e.message}")
            }
        }
    }

    private fun releaseDecoder() {
        synchronized(decoderLock) {
            decoder?.release()
            decoder = null
            preroll.clear()
        }
    }

    private suspend fun pingAndStatsLoop() {
        var tick = 0
        while (scope.isActive && writer != null) {
            runCatching { sendControl(ControlMessage.newBuilder().setPing(Ping.newBuilder().setT0Us(nowUs())).build()) }
            if (tick % 4 == 0) {
                val s = stats.snapshot()
                _snapshot.value = s
                runCatching {
                    sendControl(
                        ControlMessage.newBuilder().setClientStats(
                            ClientStats.newBuilder()
                                .setReceiveFps(s.receiveFps.toFloat())
                                .setDecodeFps(s.decodeFps.toFloat())
                                .setFramesDropped(s.dropped.toInt())
                                .setDecodeLatencyMsP50(s.decodeP50.toFloat())
                                .setDecodeLatencyMsP95(s.decodeP95.toFloat())
                                .setTransportLatencyMsP50(s.transportP50.toFloat())
                                .setBytesReceived(s.bytesReceived),
                        ).build(),
                    )
                }
            }
            reportVolume()
            tick++
            delay(250)
        }
    }

    /** Tell the host the volume at the start, and when it is changed here. */
    private fun reportVolume() {
        if (config?.audioVolume != true) return
        synchronized(volumeLock) {
            val now = volume.percent
            if (now == reportedVolume) return
            runCatching {
                sendControl(ControlMessage.newBuilder().setAudioVolume(AudioVolume.newBuilder().setPercent(now)).build())
                reportedVolume = now
            }
        }
    }

    companion object {
        private const val TAG = "SetuSession"
        private const val PREROLL_MAX = 60 // one GOP at 60 fps
        fun nowUs(): Long = SystemClock.elapsedRealtimeNanos() / 1000
    }
}

/**
 * NTP-style offset between host and client monotonic clocks. Uses the
 * sample with the smallest RTT among the recent ones (least queuing noise).
 * offset = host - client.
 */
class ClockSync(private val window: Int = 32) {
    private data class Sample(val rttUs: Long, val offsetUs: Long)
    private val samples = ArrayDeque<Sample>()

    @Synchronized
    fun onPong(t0: Long, t1: Long, t2: Long) {
        val rtt = t2 - t0
        if (rtt < 0) return
        samples.addLast(Sample(rtt, t1 - (t0 + t2) / 2))
        while (samples.size > window) samples.removeFirst()
    }

    @Synchronized
    fun offsetUs(): Long? = samples.minByOrNull { it.rttUs }?.offsetUs

    @Synchronized
    fun minRttUs(): Long? = samples.minOfOrNull { it.rttUs }
}
