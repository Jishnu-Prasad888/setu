package dev.setu.client.audio

import org.junit.Assert.assertEquals
import org.junit.Test

class MediaVolumeTest {
    @Test
    fun percentAndStepsMatchUp() {
        assertEquals(0, MediaVolume.toIndex(0, 15))
        assertEquals(15, MediaVolume.toIndex(100, 15))
        assertEquals(15, MediaVolume.toIndex(400, 15))
        assertEquals(8, MediaVolume.toIndex(50, 15))
        assertEquals(53, MediaVolume.toPercent(8, 15))
        for (i in 0..15) assertEquals(i, MediaVolume.toIndex(MediaVolume.toPercent(i, 15), 15))
    }
}
