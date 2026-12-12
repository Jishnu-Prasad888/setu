package dev.setu.client.input

import android.view.MotionEvent
import dev.setu.protocol.v1.TouchEvent

/** A finger on the video view, in view pixels. */
data class Finger(val id: Int, val x: Float, val y: Float)

/** Turns Android motion events on the video into Setu touch events. */
object TouchMapper {
    /** The host tracks this many fingers. */
    const val MAX_FINGERS = 10

    /**
     * [action] is `MotionEvent.actionMasked`; [actionIndex] says which of
     * [fingers] it is about for down and up. Positions become 0..1 of the
     * view, and a finger dragged off the video stays on its edge.
     */
    fun map(action: Int, actionIndex: Int, fingers: List<Finger>, width: Int, height: Int): List<TouchEvent> {
        if (width <= 0 || height <= 0) return emptyList()
        val (phase, about) = when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN ->
                TouchEvent.Phase.DOWN to listOfNotNull(fingers.getOrNull(actionIndex))
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP ->
                TouchEvent.Phase.UP to listOfNotNull(fingers.getOrNull(actionIndex))
            MotionEvent.ACTION_MOVE -> TouchEvent.Phase.MOVE to fingers
            MotionEvent.ACTION_CANCEL -> TouchEvent.Phase.CANCEL to fingers
            else -> return emptyList()
        }
        return about.filter { it.id in 0 until MAX_FINGERS }.map {
            TouchEvent.newBuilder()
                .setPhase(phase)
                .setSlot(it.id)
                .setX((it.x / width).coerceIn(0f, 1f))
                .setY((it.y / height).coerceIn(0f, 1f))
                .build()
        }
    }

    fun map(e: MotionEvent, width: Int, height: Int): List<TouchEvent> = map(
        e.actionMasked,
        e.actionIndex,
        List(e.pointerCount) { Finger(e.getPointerId(it), e.getX(it), e.getY(it)) },
        width,
        height,
    )
}
