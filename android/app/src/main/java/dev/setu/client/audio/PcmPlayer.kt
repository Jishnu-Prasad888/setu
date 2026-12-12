package dev.setu.client.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.util.Log
import java.util.concurrent.LinkedBlockingDeque
import kotlin.concurrent.thread

/**
 * Plays the computer's sound: 48 kHz stereo 16-bit PCM, about 10 ms a chunk.
 *
 * Writing to the speaker blocks, so it has its own thread. The queue is short
 * and drops the oldest sound when full: the two machines' clocks differ a
 * little, and the delay must not grow over a long session. The host does the
 * lining up with its own speakers.
 */
class PcmPlayer {
    private var output: Output? = null

    /** Queue a chunk, starting the speaker on the first one. */
    @Synchronized
    fun play(pcm: ByteArray) {
        val out = output ?: Output().also { output = it }
        while (!out.queue.offerLast(pcm)) out.queue.pollFirst()
    }

    @Synchronized
    fun stop() {
        output?.stop()
        output = null
    }

    private class Output {
        val queue = LinkedBlockingDeque<ByteArray>(MAX_QUEUED)

        @Volatile private var running = true

        private val writer = thread(name = "setu-sound") {
            val track = try {
                open()
            } catch (e: Exception) {
                Log.e(TAG, "cannot play sound", e)
                return@thread
            }
            try {
                track.play()
                while (running) {
                    val pcm = queue.takeFirst()
                    track.write(pcm, 0, pcm.size)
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
                .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
                // Room for four chunks, to ride out jitter.
                .setBufferSizeInBytes(maxOf(min, 4 * CHUNK))
                .build()
        }
    }

    private companion object {
        const val TAG = "SetuSound"
        const val RATE = 48_000
        const val CHUNK = RATE / 100 * 4
        const val MAX_QUEUED = 8
    }
}
