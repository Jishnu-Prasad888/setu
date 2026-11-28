package dev.setu.client.session

import android.os.SystemClock
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetSocketAddress
import java.net.SocketTimeoutException

/** A computer running `setu`, seen through its beacon. */
data class DiscoveredHost(val address: String, val port: Int, val name: String)

/**
 * Listens for the host's UDP beacon (`SETU1 <port> <hostname>`, broadcast
 * once a second on the USB-tethering subnet; see crates/bridge-cli/src/tether.rs).
 * [host] is the most recent sender, cleared when beacons stop for
 * [EXPIRY_MS].
 */
class HostDiscovery(private val scope: CoroutineScope) {
    private val _host = MutableStateFlow<DiscoveredHost?>(null)
    val host: StateFlow<DiscoveredHost?> = _host
    private var job: Job? = null

    fun start() {
        if (job?.isActive == true) return
        job = scope.launch(Dispatchers.IO) {
            while (isActive) {
                try {
                    listen()
                } catch (e: Exception) {
                    Log.w(TAG, "beacon listener failed; retrying", e)
                    delay(1000)
                }
            }
        }
    }

    fun stop() {
        job?.cancel()
        job = null
        _host.value = null
    }

    private suspend fun listen() {
        DatagramSocket(null).use { sock ->
            sock.reuseAddress = true
            sock.broadcast = true
            sock.soTimeout = 1000
            sock.bind(InetSocketAddress(PORT))
            val buf = ByteArray(256)
            var lastSeen = 0L
            while (scope.isActive && job?.isActive == true) {
                val pkt = DatagramPacket(buf, buf.size)
                try {
                    sock.receive(pkt)
                    parse(String(pkt.data, 0, pkt.length, Charsets.US_ASCII), pkt.address.hostAddress ?: continue)
                        ?.let {
                            lastSeen = SystemClock.elapsedRealtime()
                            if (_host.value != it) {
                                Log.i(TAG, "found host $it")
                                _host.value = it
                            }
                        }
                } catch (_: SocketTimeoutException) {
                    // fall through to expiry check
                }
                if (_host.value != null && SystemClock.elapsedRealtime() - lastSeen > EXPIRY_MS) {
                    Log.i(TAG, "host ${_host.value} stopped announcing")
                    _host.value = null
                }
            }
        }
    }

    companion object {
        private const val TAG = "SetuDiscovery"
        const val PORT = 7879
        private const val EXPIRY_MS = 3500L

        fun parse(msg: String, from: String): DiscoveredHost? {
            val parts = msg.trim().split(' ', limit = 3)
            if (parts.size < 2 || parts[0] != "SETU1") return null
            val port = parts[1].toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
            return DiscoveredHost(from, port, parts.getOrNull(2)?.take(64) ?: "computer")
        }
    }
}
