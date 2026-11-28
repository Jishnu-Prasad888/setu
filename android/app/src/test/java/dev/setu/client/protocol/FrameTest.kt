package dev.setu.client.protocol

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream

class FrameTest {
    private val sample = FrameHeader(
        channel = Channel.VIDEO,
        flags = Wire.FLAG_KEYFRAME or Wire.FLAG_CONFIG,
        seq = 0xDEADBEEFL,
        captureTsUs = 0x0102030405060708L,
        payloadLen = 1234,
    )

    private fun golden(): ByteArray =
        javaClass.classLoader!!.getResourceAsStream("header_video_key_config.bin")!!.readBytes()

    @Test
    fun goldenVectorMatchesRust() {
        assertArrayEquals(golden(), sample.encode())
        assertEquals(sample, FrameHeader.decode(golden()))
    }

    @Test
    fun rejectsMalformedHeaders() {
        fun mutate(i: Int, v: Int) = golden().also { it[i] = v.toByte() }
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(0, 'X'.code)) }
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(4, 2)) }
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(5, 9)) }
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(7, 0x80)) }
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(23, 0x7F)) } // len way over cap
        assertThrows(ProtocolException::class.java) { FrameHeader.decode(mutate(23, 0xFF)) } // u32 > 2^31
    }

    @Test
    fun streamRoundTrip() {
        val out = ByteArrayOutputStream()
        val w = FrameWriter(out)
        w.write(Frame.of(Channel.CONTROL, 0, 1, 10, byteArrayOf(1, 2, 3)))
        w.write(Frame.of(Channel.VIDEO, Wire.FLAG_KEYFRAME, 2, 20, ByteArray(100_000) { 7 }))
        val r = FrameReader(DataInputStream(ByteArrayInputStream(out.toByteArray())))
        val a = r.read()!!
        assertEquals(Channel.CONTROL, a.header.channel)
        assertArrayEquals(byteArrayOf(1, 2, 3), a.payload)
        val b = r.read()!!
        assertTrue(b.header.isKeyframe)
        assertEquals(100_000, b.payload.size)
        assertNull(r.read())
    }

    @Test
    fun controlMessagesRoundTrip() {
        val msg = dev.setu.protocol.v1.ControlMessage.newBuilder()
            .setPing(dev.setu.protocol.v1.Ping.newBuilder().setT0Us(42))
            .build()
        val back = dev.setu.protocol.v1.ControlMessage.parseFrom(msg.toByteArray())
        assertEquals(42L, back.ping.t0Us)
    }
}
