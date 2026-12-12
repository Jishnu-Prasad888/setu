package dev.setu.client.protocol

import java.io.DataInputStream
import java.io.EOFException
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Mirror of crates/bridge-protocol framing. Keep the two in lock-step; the
 * golden vectors in tests/protocol/vectors are checked by both test suites.
 *
 * 24-byte little-endian header: magic "SETU", version u8, channel u8,
 * flags u16, seq u32, capture_ts_us u64, payload_len u32.
 */
object Wire {
    const val VERSION: Int = 1
    const val HEADER_LEN: Int = 24
    const val MAX_PAYLOAD_LEN: Int = 8 * 1024 * 1024
    val MAGIC = byteArrayOf('S'.code.toByte(), 'E'.code.toByte(), 'T'.code.toByte(), 'U'.code.toByte())

    const val FLAG_KEYFRAME: Int = 1 shl 0
    const val FLAG_CONFIG: Int = 1 shl 1
    private const val RESERVED_MASK: Int = 0xFFFF and (FLAG_KEYFRAME or FLAG_CONFIG).inv()

    fun validateFlags(flags: Int) {
        if (flags and RESERVED_MASK != 0) throw ProtocolException("reserved flag bits set: $flags")
    }
}

enum class Channel(val id: Int) {
    CONTROL(0), VIDEO(1), TELEMETRY(2), INPUT(3), AUDIO(4);

    companion object {
        fun of(id: Int): Channel = entries.firstOrNull { it.id == id }
            ?: throw ProtocolException("unknown channel $id")
    }
}

class ProtocolException(message: String) : Exception(message)

data class FrameHeader(
    val channel: Channel,
    val flags: Int,
    val seq: Long,          // u32
    val captureTsUs: Long,  // u64 (host monotonic µs; fits in a signed Long in practice)
    val payloadLen: Int,
) {
    val isKeyframe get() = flags and Wire.FLAG_KEYFRAME != 0

    fun encode(): ByteArray {
        Wire.validateFlags(flags)
        if (payloadLen < 0 || payloadLen > Wire.MAX_PAYLOAD_LEN) throw ProtocolException("payload too large: $payloadLen")
        val b = ByteBuffer.allocate(Wire.HEADER_LEN).order(ByteOrder.LITTLE_ENDIAN)
        b.put(Wire.MAGIC)
        b.put(Wire.VERSION.toByte())
        b.put(channel.id.toByte())
        b.putShort(flags.toShort())
        b.putInt(seq.toInt())
        b.putLong(captureTsUs)
        b.putInt(payloadLen)
        return b.array()
    }

    companion object {
        fun decode(raw: ByteArray): FrameHeader {
            require(raw.size == Wire.HEADER_LEN)
            for (i in 0 until 4) {
                if (raw[i] != Wire.MAGIC[i]) throw ProtocolException("bad magic")
            }
            val b = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
            b.position(4)
            val version = b.get().toInt() and 0xFF
            if (version != Wire.VERSION) throw ProtocolException("unsupported version $version")
            val channel = Channel.of(b.get().toInt() and 0xFF)
            val flags = b.getShort().toInt() and 0xFFFF
            Wire.validateFlags(flags)
            val seq = b.getInt().toLong() and 0xFFFF_FFFFL
            val ts = b.getLong()
            val len = b.getInt()
            // Negative means > 2^31 as u32, which is also over the cap.
            if (len < 0 || len > Wire.MAX_PAYLOAD_LEN) throw ProtocolException("payload too large")
            return FrameHeader(channel, flags, seq, ts, len)
        }
    }
}

class Frame(val header: FrameHeader, val payload: ByteArray) {
    companion object {
        fun of(channel: Channel, flags: Int, seq: Long, tsUs: Long, payload: ByteArray) =
            Frame(FrameHeader(channel, flags, seq, tsUs, payload.size), payload)
    }
}

/** Blocking frame reader. Any [ProtocolException] is fatal for the session. */
class FrameReader(private val input: DataInputStream) {
    private val headerBuf = ByteArray(Wire.HEADER_LEN)

    /** Returns null on clean EOF at a frame boundary. */
    fun read(): Frame? {
        try {
            input.readFully(headerBuf)
        } catch (e: EOFException) {
            return null
        }
        val h = FrameHeader.decode(headerBuf)
        val payload = ByteArray(h.payloadLen)
        input.readFully(payload)
        return Frame(h, payload)
    }
}

/** Thread-safe frame writer. */
class FrameWriter(private val output: OutputStream) {
    @Synchronized
    fun write(frame: Frame) {
        output.write(frame.header.encode())
        output.write(frame.payload)
        output.flush()
    }
}
