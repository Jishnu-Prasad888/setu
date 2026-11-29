package dev.setu.client.session

import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException

/**
 * Accepts the host's connection on the USB-tethering link.
 *
 * Android routes an app's outgoing connections through the default network
 * (usually Wi-Fi), even to the tethering subnet, so connecting *to* the
 * computer fails while Wi-Fi is on. Incoming connections on the tethering
 * interface work, so the computer dials us. We bind only to this tablet's
 * address on the computer's subnet, never to Wi-Fi.
 */
class TetherListener(private val port: Int, private val onConnection: (Socket) -> Unit) {
    @Volatile private var server: ServerSocket? = null
    @Volatile var boundTo: String? = null
        private set
    private var thread: Thread? = null

    /** Start listening on the local address that shares a subnet with [hostAddress]. */
    @Synchronized
    fun ensure(hostAddress: String) {
        val local = localAddressFor(hostAddress) ?: run {
            Log.w(TAG, "no local address on the same subnet as $hostAddress")
            close()
            return
        }
        if (server != null && boundTo == local.hostAddress) return
        close()
        val ss = try {
            ServerSocket().apply {
                reuseAddress = true
                bind(InetSocketAddress(local, port), 1)
            }
        } catch (e: Exception) {
            Log.w(TAG, "listen on ${local.hostAddress}:$port failed", e)
            return
        }
        server = ss
        boundTo = local.hostAddress
        Log.i(TAG, "waiting for the computer on ${local.hostAddress}:$port")
        thread = Thread({
            while (!ss.isClosed) {
                try {
                    onConnection(ss.accept())
                } catch (_: SocketException) {
                    break // closed
                } catch (e: Exception) {
                    Log.w(TAG, "accept failed", e)
                }
            }
        }, "setu-listen").apply { isDaemon = true; start() }
    }

    @Synchronized
    fun close() {
        runCatching { server?.close() }
        server = null
        boundTo = null
        thread = null
    }

    companion object {
        private const val TAG = "SetuListen"

        fun localAddressFor(hostAddress: String): InetAddress? {
            val host = runCatching { InetAddress.getByName(hostAddress) }.getOrNull() as? Inet4Address ?: return null
            val ifaces = runCatching { NetworkInterface.getNetworkInterfaces()?.toList() }.getOrNull() ?: return null
            for (ni in ifaces) {
                if (!ni.isUp || ni.isLoopback) continue
                for (ia in ni.interfaceAddresses) {
                    val a = ia.address as? Inet4Address ?: continue
                    if (sameSubnet(a.address, host.address, ia.networkPrefixLength.toInt())) return a
                }
            }
            return null
        }

        fun sameSubnet(a: ByteArray, b: ByteArray, prefix: Int): Boolean {
            if (prefix !in 1..32) return false
            val ai = a.fold(0L) { acc, x -> (acc shl 8) or (x.toLong() and 0xFF) }
            val bi = b.fold(0L) { acc, x -> (acc shl 8) or (x.toLong() and 0xFF) }
            val mask = (0xFFFFFFFFL shl (32 - prefix)) and 0xFFFFFFFFL
            return (ai and mask) == (bi and mask)
        }
    }
}
