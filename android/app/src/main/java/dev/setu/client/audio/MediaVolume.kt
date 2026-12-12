package dev.setu.client.audio

import android.media.AudioManager
import kotlin.math.roundToInt

/** The tablet's media volume: in the system's own steps, or in percent. */
class MediaVolume(private val audio: AudioManager) {
    val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)

    var index: Int
        get() = audio.getStreamVolume(AudioManager.STREAM_MUSIC)
        set(value) {
            // Refused while Do Not Disturb forbids changes.
            runCatching { audio.setStreamVolume(AudioManager.STREAM_MUSIC, value, 0) }
        }

    var percent: Int
        get() = toPercent(index, max)
        set(value) {
            index = toIndex(value, max)
        }

    companion object {
        fun toPercent(index: Int, max: Int): Int = (index * 100f / max).roundToInt()

        fun toIndex(percent: Int, max: Int): Int = (percent.coerceIn(0, 100) * max / 100f).roundToInt()
    }
}
