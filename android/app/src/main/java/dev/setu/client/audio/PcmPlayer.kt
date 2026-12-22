package dev.setu.client.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.util.Log
import java.util.concurrent.LinkedBlockingDeque
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/**
 * Plays the computer's sound: 48 kHz stereo 16-bit PCM, about 10 ms a chunk.
 *
 * Sound shares one connection with the video, so it arrives in bursts whenever
 * a big video frame goes by. A jitter buffer smooths that out: playing waits
 * until a little sound is stored, and if the store runs dry it fills up again
 * before playing on, so a stall is one short gap rather than a stutter.
 *
 * The two machines' clocks differ a little, so the store slowly grows or
 * shrinks. If it grows too long it is cut back in one go, which happens rarely
 * and is inaudible compared with dropping a chunk now and then.
 * The host does the lining up with its own speakers.
 */
class PcmPlayer {
    private var output: Output? = null

    /** Queue a chunk, starting the speaker on the first one. */
    @Synchronized
    fun play(pcm: ByteArray) {
        val out = output ?: Output().also { output = it }
        out.add(pcm)
    }

    @Synchronized
    fun stop() {
        output?.stop()
        output = null
    }

    private class Output {
        private val queue = LinkedBlockingDeque<ByteArray>(MAX_QUEUED)

        @Volatile private var running = true

        fun add(pcm: ByteArray) {
            // Too far behind: cut back to the target in one step.
            if (queue.size >= TRIM_ABOVE) {
                while (queue.size > TARGET) queue.pollFirst()
            }
            while (!queue.offerLast(pcm)) queue.pollFirst()
        }

        private val writer = thread(name = "setu-sound", priority = Thread.MAX_PRIORITY) {
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO)
            val track = try {
                open()
            } catch (e: Exception) {
                Log.e(TAG, "cannot play sound", e)
                return@thread
            }
            try {
                var filling = true
                var underruns = 0
                var dry = 0
                while (running) {
                    if (filling) {
                        // Wait for enough sound before (re)starting.
                        while (running && queue.size < PREFILL) Thread.sleep(5)
                        if (!running) break
                        track.play()
                        filling = false
                    }
                    val pcm = queue.poll(RUN_DRY_MS, TimeUnit.MILLISECONDS)
                    if (pcm == null) {
                        // Nothing arrived for a while: let the speaker drain,
                        // then fill up again.
                        track.pause()
                        track.flush()
                        filling = true
                        Log.w(TAG, "sound ran dry (${++dry} times)")
                        continue
                    }
                    track.write(pcm, 0, pcm.size)
                    val under = track.underrunCount
                    if (under != underruns) {
                        underruns = under
                        Log.w(TAG, "speaker buffer ran empty ($under times)")
                    }
                }
            } catch (e: InterruptedException) {
                // stop() was called.
            } finally {
                track.release()
            }
        }

        fun stop() {
            running = false
            writer.interrupt()
        }

        private fun open(): AudioTrack {
            val format = AudioFormat.Builder()
                .setSampleRate(RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                .build()
            val min = AudioTrack.getMinBufferSize(
                RATE,
                AudioFormat.CHANNEL_OUT_STEREO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            return AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build(),
                )
                .setAudioFormat(format)
                .setTransferMode(AudioTrack.MODE_STREAM)
                // Steady beats quick here: the host lines the speakers up.
                .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_NONE)
                .setBufferSizeInBytes(maxOf(min, TRACK_CHUNKS * CHUNK))
                .build()
        }
    }

    private companion object {
        const val TAG = "SetuSound"
        const val RATE = 48_000
        const val CHUNK = RATE / 100 * 4

        /** Chunks (10 ms each) stored before playing starts. */
        const val PREFILL = 8
        /** Where the store is cut back to when it grows too long. */
        const val TARGET = 8
        const val TRIM_ABOVE = 30
        const val MAX_QUEUED = 60
        /** Speaker buffer, in chunks. */
        const val TRACK_CHUNKS = 12
        const val RUN_DRY_MS = 150L
    }
}
