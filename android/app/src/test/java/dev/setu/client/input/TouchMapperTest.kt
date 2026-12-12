package dev.setu.client.input

import android.view.MotionEvent
import dev.setu.protocol.v1.TouchEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TouchMapperTest {
    private val two = listOf(Finger(0, 100f, 50f), Finger(1, 300f, 150f))

    @Test
    fun downAndUpAreAboutOneFinger() {
        val down = TouchMapper.map(MotionEvent.ACTION_POINTER_DOWN, 1, two, 400, 200)
        assertEquals(1, down.size)
        assertEquals(TouchEvent.Phase.DOWN, down[0].phase)
        assertEquals(1, down[0].slot)
        assertEquals(0.75f, down[0].x, 1e-6f)
        assertEquals(0.75f, down[0].y, 1e-6f)
        val up = TouchMapper.map(MotionEvent.ACTION_UP, 0, two, 400, 200)
        assertEquals(listOf(TouchEvent.Phase.UP to 0), up.map { it.phase to it.slot })
    }

    @Test
    fun moveAndCancelCoverEveryFinger() {
        val move = TouchMapper.map(MotionEvent.ACTION_MOVE, 0, two, 400, 200)
        assertEquals(listOf(0, 1), move.map { it.slot })
        val cancel = TouchMapper.map(MotionEvent.ACTION_CANCEL, 0, two, 400, 200)
        assertTrue(cancel.size == 2 && cancel.all { it.phase == TouchEvent.Phase.CANCEL })
    }

    @Test
    fun positionsStayOnTheVideo() {
        val e = TouchMapper.map(MotionEvent.ACTION_MOVE, 0, listOf(Finger(0, -5f, 999f)), 400, 200)
        assertEquals(0f, e[0].x, 0f)
        assertEquals(1f, e[0].y, 0f)
    }

    @Test
    fun nothingWithoutASizeOrForExtraFingers() {
        assertTrue(TouchMapper.map(MotionEvent.ACTION_DOWN, 0, two, 0, 200).isEmpty())
        assertTrue(TouchMapper.map(MotionEvent.ACTION_DOWN, 0, listOf(Finger(10, 1f, 1f)), 4, 4).isEmpty())
    }
}
