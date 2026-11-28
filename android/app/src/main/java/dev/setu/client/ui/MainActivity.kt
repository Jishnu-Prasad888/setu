package dev.setu.client.ui

import android.content.Context
import android.os.Bundle
import android.util.DisplayMetrics
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import dev.setu.client.session.ClientSession
import dev.setu.client.session.DisplayInfo
import dev.setu.client.session.SessionState
import dev.setu.client.video.MediaCodecDecoder
import java.util.Locale

class MainActivity : ComponentActivity() {
    private lateinit var session: ClientSession

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        session = ClientSession(displayInfo())
        val prefs = getSharedPreferences("setu", Context.MODE_PRIVATE)
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                Surface(Modifier.fillMaxSize(), color = Color.Black) {
                    App(
                        session = session,
                        initialHost = prefs.getString("host", "") ?: "",
                        initialPort = prefs.getInt("port", 7878),
                        onConnect = { h, p -> prefs.edit().putString("host", h).putInt("port", p).apply() },
                        setImmersive = ::applyImmersive,
                        displayInfo = ::displayInfo,
                    )
                }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        if (isFinishing) session.close()
    }

    private fun applyImmersive(on: Boolean) {
        val c = WindowInsetsControllerCompat(window, window.decorView)
        WindowCompat.setDecorFitsSystemWindows(window, !on)
        if (on) {
            c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            c.hide(WindowInsetsCompat.Type.systemBars())
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            c.show(WindowInsetsCompat.Type.systemBars())
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    @Suppress("DEPRECATION")
    private fun displayInfo(): DisplayInfo {
        val d = display ?: windowManager.defaultDisplay
        val m = DisplayMetrics().also { d.getRealMetrics(it) }
        return DisplayInfo(m.widthPixels, m.heightPixels, (d.refreshRate * 1000).toInt(), m.densityDpi)
    }
}

private enum class Screen { CONNECT, STREAM, DIAGNOSTICS }

@Composable
private fun App(
    session: ClientSession,
    initialHost: String,
    initialPort: Int,
    onConnect: (String, Int) -> Unit,
    setImmersive: (Boolean) -> Unit,
    displayInfo: () -> DisplayInfo,
) {
    var screen by rememberSaveable { mutableStateOf(Screen.CONNECT) }
    val state by session.state.collectAsState()

    LaunchedEffect(screen) { setImmersive(screen == Screen.STREAM) }
    LaunchedEffect(state) {
        if (screen == Screen.STREAM && state is SessionState.Failed) screen = Screen.CONNECT
    }

    when (screen) {
        Screen.CONNECT -> ConnectScreen(
            state = state,
            initialHost = initialHost,
            initialPort = initialPort,
            onConnect = { h, p ->
                onConnect(h, p)
                session.connect(h, p)
                screen = Screen.STREAM
            },
            onDiagnostics = { screen = Screen.DIAGNOSTICS },
        )
        Screen.STREAM -> {
            BackHandler {
                session.disconnect()
                screen = Screen.CONNECT
            }
            StreamScreen(session, state)
        }
        Screen.DIAGNOSTICS -> {
            BackHandler { screen = Screen.CONNECT }
            DiagnosticsScreen(displayInfo())
        }
    }
}

@Composable
private fun ConnectScreen(
    state: SessionState,
    initialHost: String,
    initialPort: Int,
    onConnect: (String, Int) -> Unit,
    onDiagnostics: () -> Unit,
) {
    var host by rememberSaveable { mutableStateOf(initialHost) }
    var port by rememberSaveable { mutableStateOf(initialPort.toString()) }
    Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 480.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text("Setu", style = MaterialTheme.typography.headlineLarge)
            Text(
                "Connect to the Linux host. Over USB tethering, use the host's address on the tethering interface " +
                    "(run `setu doctor` on the host to see it).",
                style = MaterialTheme.typography.bodyMedium,
            )
            OutlinedTextField(
                value = host, onValueChange = { host = it.trim() }, label = { Text("Host IP") },
                singleLine = true, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            )
            OutlinedTextField(
                value = port, onValueChange = { port = it.filter(Char::isDigit).take(5) }, label = { Text("Port") },
                singleLine = true, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            )
            val p = port.toIntOrNull()
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Button(onClick = { onConnect(host, p!!) }, enabled = host.isNotEmpty() && p != null && p in 1..65535) {
                    Text("Connect")
                }
                OutlinedButton(onClick = onDiagnostics) { Text("Diagnostics") }
            }
            if (state is SessionState.Failed) {
                Text("Last session ended: ${state.reason}", color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

@Composable
private fun StreamScreen(session: ClientSession, state: SessionState) {
    var overlay by remember { mutableStateOf(true) }
    val snap by session.snapshot.collectAsState()
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        // The video path never touches Compose: MediaCodec renders into this
        // SurfaceView's Surface directly.
        AndroidView(
            modifier = Modifier.fillMaxSize().clickable { overlay = !overlay },
            factory = { ctx ->
                SurfaceView(ctx).apply {
                    holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(h: SurfaceHolder) = session.attachSurface(h.surface)
                        override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, ht: Int) = Unit
                        override fun surfaceDestroyed(h: SurfaceHolder) = session.detachSurface()
                    })
                }
            },
        )
        if (overlay) {
            val cfg = (state as? SessionState.Streaming)?.config
            val lines = buildList {
                add(
                    when (state) {
                        is SessionState.Connecting -> "connecting ${state.target}…"
                        is SessionState.Streaming -> "tcp ${state.target}"
                        is SessionState.Failed -> "failed: ${state.reason}"
                        SessionState.Idle -> "idle"
                    },
                )
                if (cfg != null) add("${cfg.width}x${cfg.height}@${cfg.fps} ${cfg.bitrateKbps} kbps  enc=${cfg.encoder}")
                snap?.let { s ->
                    add("dec=${s.decoder}")
                    add(String.format(Locale.US, "rx %.1f fps  dec %.1f fps  dropped %d", s.receiveFps, s.decodeFps, s.dropped))
                    add(String.format(Locale.US, "decode p50 %.1f ms  p95 %.1f ms", s.decodeP50, s.decodeP95))
                    add(String.format(Locale.US, "capture→rx p50 %.1f ms  (%.1f MB)", s.transportP50, s.bytesReceived / 1e6))
                }
                add("tap: toggle overlay · back: disconnect")
            }
            Column(Modifier.padding(12.dp).background(Color(0xAA000000)).padding(8.dp)) {
                lines.forEach { Text(it, color = Color(0xFF7CFC00), fontFamily = FontFamily.Monospace, fontSize = 12.sp) }
            }
        }
    }
}

@Composable
private fun DiagnosticsScreen(display: DisplayInfo) {
    val decoders = remember { MediaCodecDecoder.describeAvcDecoders() }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text("Diagnostics", style = MaterialTheme.typography.headlineMedium)
        val mono = Modifier
        Text(
            "Device: ${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL}, API ${android.os.Build.VERSION.SDK_INT}",
            fontFamily = FontFamily.Monospace,
        )
        Text(
            "Display: ${display.width}x${display.height} @ ${display.refreshMilliHz / 1000.0} Hz, ${display.densityDpi} dpi",
            fontFamily = FontFamily.Monospace,
        )
        Text("H.264 decoders:", style = MaterialTheme.typography.titleMedium, modifier = mono.padding(top = 8.dp))
        decoders.forEach { d ->
            Text(
                "${d.name}\n  hw=${d.hardware} lowLatency=${d.lowLatency} max=${d.maxWidth}x${d.maxHeight} " +
                    "1080p max fps=${d.fps1080?.let { String.format(Locale.US, "%.0f", it) } ?: "?"}\n  profiles=${d.profiles}",
                fontFamily = FontFamily.Monospace, fontSize = 12.sp,
            )
        }
    }
}
