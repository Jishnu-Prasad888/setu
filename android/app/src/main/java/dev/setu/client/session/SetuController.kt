package dev.setu.client.session

import android.os.SystemClock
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

    private var lastAttempt = 0L
    private var hostWasGone = true
    private var loop: Job? = null

    /** App visible: listen for the host and keep connected. */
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
        lastAttempt = 0
    }

    fun connectManually(host: String, port: Int) {
        _paused.value = true // don't let auto-connect replace a manual target
        lastAttempt = SystemClock.elapsedRealtime()
        session.connect(host, port)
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
            return
        }
        if (hostWasGone) {
            hostWasGone = false
            _paused.value = false
        }
        if (_paused.value) return
        val st = session.state.value
        val idle = st is SessionState.Idle || st is SessionState.Failed
        val now = SystemClock.elapsedRealtime()
        if (idle && now - lastAttempt >= RETRY_MS) {
            lastAttempt = now
            session.connect(host.address, host.port)
        }
    }

    companion object {
        private const val RETRY_MS = 1500L
    }
}
