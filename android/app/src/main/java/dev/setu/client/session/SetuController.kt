package dev.setu.client.session

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Connection policy for the app: find the host by its beacon and keep a
 * session up while the app is in the foreground.
 *
 *  - A discovered host is connected automatically; if the session drops
 *    (cable wiggle, host restarted) it is retried every [RETRY_MS] while the
 *    host keeps announcing itself.
 *  - "Disconnect" pauses auto-connect until the user taps Connect again or
 *    the host disappears and comes back (a new plug-in).
 *  - A manually entered address is tried once; it doesn't auto-retry.
 */
class SetuController(val session: ClientSession) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val discovery = HostDiscovery(scope)

    private val _paused = MutableStateFlow(false)
    val paused: StateFlow<Boolean> = _paused

    /** Why the last attempt failed, kept across retries so the UI can show it. */
    private val _lastFailure = MutableStateFlow<String?>(null)
    val lastFailure: StateFlow<String?> = _lastFailure

    /** Local USB-tethering address we're waiting on, or null if not listening. */
    private val _listeningOn = MutableStateFlow<String?>(null)
    val listeningOn: StateFlow<String?> = _listeningOn

    private val listener = TetherListener(LISTEN_PORT) { sock -> onIncoming(sock) }
    private var hostWasGone = true
    private var loop: Job? = null

    /** App visible: listen for the host and let it connect. */
    fun start() {
        discovery.start()
        if (loop?.isActive == true) return
        loop = scope.launch {
            while (isActive) {
                tick()
                delay(250)
            }
        }
    }

    /** App hidden: drop the session (the host waits for us) and stop listening. */
    fun stop() {
        loop?.cancel()
        loop = null
        discovery.stop()
        listener.close()
        _listeningOn.value = null
        session.disconnect("app in background")
        hostWasGone = true
    }

    fun close() {
        stop()
        session.close()
        scope.cancel()
    }

    fun userDisconnect() {
        _paused.value = true
        session.disconnect("user")
    }

    fun userConnect() {
        _paused.value = false
    }

    fun connectManually(host: String, port: Int) {
        _paused.value = true // don't let an incoming connection replace a manual target
        session.connect(host, port)
    }

    private fun idle(): Boolean = session.state.value.let { it is SessionState.Idle || it is SessionState.Failed }

    private fun onIncoming(sock: java.net.Socket) {
        if (_paused.value || !idle()) {
            runCatching { sock.close() } // busy or paused: the host retries
            return
        }
        session.adopt(sock)
    }

    private fun tick() {
        when (val st = session.state.value) {
            is SessionState.Failed -> _lastFailure.value = st.reason
            is SessionState.Streaming -> _lastFailure.value = null
            else -> Unit
        }
        val host = discovery.host.value
        if (host == null) {
            // A fresh plug-in after the host vanished re-arms auto-connect.
            hostWasGone = true
            listener.close()
            _listeningOn.value = null
            return
        }
        if (hostWasGone) {
            hostWasGone = false
            _paused.value = false
        }
        // Listen on the tethering link; the computer dials in (see TetherListener).
        listener.ensure(host.address)
        _listeningOn.value = listener.boundTo
    }

    companion object {
        /** Same port the host listens on; the host dials the tablet's gateway address on it. */
        const val LISTEN_PORT = 7878
    }
}
