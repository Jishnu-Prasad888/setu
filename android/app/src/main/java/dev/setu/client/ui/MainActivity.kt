package dev.setu.client.ui

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.util.DisplayMetrics
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import dev.setu.client.audio.MediaVolume
import dev.setu.client.input.TouchMapper
import dev.setu.client.session.ClientSession
import dev.setu.client.session.DiscoveredHost
import dev.setu.client.session.DisplayInfo
import dev.setu.client.session.SessionState
import dev.setu.client.session.SetuController
import dev.setu.client.video.DecoderStats
import dev.setu.client.video.MediaCodecDecoder
import java.util.Locale
import kotlin.math.roundToInt

class MainActivity : ComponentActivity() {
    private lateinit var controller: SetuController

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val media = MediaVolume(getSystemService(AudioManager::class.java))
        controller = SetuController(ClientSession(displayInfo(), media))
        // The volume buttons set the sound level, also before any plays.
        volumeControlStream = AudioManager.STREAM_MUSIC
        val prefs = getSharedPreferences("setu", Context.MODE_PRIVATE)
        setContent {
            MaterialTheme(colorScheme = setuColors) {
                Surface(Modifier.fillMaxSize(), color = Color.Black) {
                    App(
                        controller = controller,
                        initialHost = prefs.getString("host", "") ?: "",
                        initialPort = prefs.getInt("port", 7878),
                        rememberManual = { h, p -> prefs.edit().putString("host", h).putInt("port", p).apply() },
                        setImmersive = ::applyImmersive,
                        displayInfo = ::displayInfo,
                    )
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        controller.start()
    }

    override fun onStop() {
        super.onStop()
        controller.stop()
    }

    override fun onDestroy() {
        super.onDestroy()
        if (isFinishing) controller.close()
    }

    private fun applyImmersive(on: Boolean) {
        val c = WindowInsetsControllerCompat(window, window.decorView)
        WindowCompat.setDecorFitsSystemWindows(window, !on)
        if (on) {
            c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            c.hide(WindowInsetsCompat.Type.systemBars())
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            // The computer's display modes are landscape, so show it that
            // way on phones too (either way up, following the sensor).
            requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        } else {
            requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            c.show(WindowInsetsCompat.Type.systemBars())
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    @Suppress("DEPRECATION")
    private fun displayInfo(): DisplayInfo {
        val d = display ?: windowManager.defaultDisplay
        val m = DisplayMetrics().also { d.getRealMetrics(it) }
        // Report the landscape size whatever way the device is held now:
        // streaming is always landscape (see applyImmersive).
        val (w, h) = maxOf(m.widthPixels, m.heightPixels) to minOf(m.widthPixels, m.heightPixels)
        return DisplayInfo(w, h, (d.refreshRate * 1000).toInt(), m.densityDpi)
    }
}

private val Accent = Color(0xFF7DD3C0)
private val setuColors = darkColorScheme(
    primary = Accent,
    onPrimary = Color(0xFF00201A),
    secondaryContainer = Color(0xFF1F2B29),
    onSecondaryContainer = Color(0xFFCDE8E1),
    background = Color.Black,
    surface = Color(0xFF111414),
    surfaceVariant = Color(0xFF1A1F1F),
    onSurfaceVariant = Color(0xFFB8C4C1),
)

@Composable
private fun App(
    controller: SetuController,
    initialHost: String,
    initialPort: Int,
    rememberManual: (String, Int) -> Unit,
    setImmersive: (Boolean) -> Unit,
    displayInfo: () -> DisplayInfo,
) {
    val session = controller.session
    val state by session.state.collectAsState()
    val host by controller.discovery.host.collectAsState()
    val paused by controller.paused.collectAsState()
    val lastFailure by controller.lastFailure.collectAsState()
    val listeningOn by controller.listeningOn.collectAsState()
    val vpnActive = rememberVpnActive()
    var showDiagnostics by rememberSaveable { mutableStateOf(false) }

    val streaming = state is SessionState.Streaming
    LaunchedEffect(streaming) { setImmersive(streaming) }

    when {
        streaming -> {
            BackHandler { controller.userDisconnect() }
            StreamScreen(controller, state as SessionState.Streaming, host)
        }
        showDiagnostics -> {
            BackHandler { showDiagnostics = false }
            DiagnosticsScreen(displayInfo(), onClose = { showDiagnostics = false })
        }
        else -> HomeScreen(
            state = state,
            host = host,
            paused = paused,
            lastFailure = lastFailure,
            listeningOn = listeningOn,
            vpnActive = vpnActive,
            initialHost = initialHost,
            initialPort = initialPort,
            onConnect = controller::userConnect,
            onManual = { h, p ->
                rememberManual(h, p)
                controller.connectManually(h, p)
            },
            onDiagnostics = { showDiagnostics = true },
        )
    }
}

// ---------------------------------------------------------------- home

@Composable
private fun HomeScreen(
    state: SessionState,
    host: DiscoveredHost?,
    paused: Boolean,
    lastFailure: String?,
    listeningOn: String?,
    vpnActive: Boolean,
    initialHost: String,
    initialPort: Int,
    onConnect: () -> Unit,
    onManual: (String, Int) -> Unit,
    onDiagnostics: () -> Unit,
) {
    var manualOpen by rememberSaveable { mutableStateOf(false) }
    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).verticalScroll(rememberScrollState()),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(horizontal = 28.dp, vertical = 48.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Text("Setu", style = MaterialTheme.typography.displaySmall, fontWeight = FontWeight.SemiBold)
            Text(
                "Use this tablet as a screen for your Linux computer.",
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            StatusCard(state, host, paused, lastFailure, listeningOn, onConnect)
            if (vpnActive) VpnWarning()
            if (host == null) SetupSteps()

            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(onClick = { manualOpen = !manualOpen }) {
                    Text(if (manualOpen) "Hide manual connection" else "Connect by address…")
                }
                TextButton(onClick = onDiagnostics) { Text("Diagnostics") }
                val ctx = LocalContext.current
                TextButton(onClick = { openUrl(ctx, HELP_URL) }) { Text("Help") }
            }
            AnimatedVisibility(manualOpen) { ManualConnect(initialHost, initialPort, onManual) }
        }
    }
}

@Composable
private fun StatusCard(
    state: SessionState,
    host: DiscoveredHost?,
    paused: Boolean,
    lastFailure: String?,
    listeningOn: String?,
    onConnect: () -> Unit,
) {
    val connecting = state is SessionState.Connecting
    Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = RoundedCornerShape(20.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(20.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when {
                host != null && paused && !connecting -> StatusDot(Accent)
                else -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.5.dp, color = Accent)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                val (title, detail) = when {
                    connecting -> "Connecting…" to ((state as SessionState.Connecting).target)
                    host == null -> "Looking for your computer…" to lastFailure?.let { "Last connection: " + explain(it) }
                    paused -> "Found ${host.name}" to "Tap Connect to show its screen here."
                    listeningOn == null ->
                        "Found ${host.name}" to "This tablet has no address on the USB link. Is USB tethering on?"
                    lastFailure != null ->
                        "Waiting for ${host.name} to reconnect…" to "Last connection: " + explain(lastFailure)
                    else -> "Found ${host.name}" to "Waiting for it to connect…"
                }
                Text(title, style = MaterialTheme.typography.titleMedium)
                if (detail != null) {
                    Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (lastFailure != null && !connecting) {
                    val ctx = LocalContext.current
                    TextButton(
                        onClick = { openUrl(ctx, TROUBLESHOOTING_URL) },
                        contentPadding = PaddingValues(0.dp),
                    ) { Text("Troubleshooting guide") }
                }
            }
            if (host != null && paused && !connecting) Button(onClick = onConnect) { Text("Connect") }
        }
    }
}

@Composable
private fun StatusDot(color: Color) {
    Box(Modifier.size(14.dp).clip(CircleShape).background(color))
}

private fun explain(reason: String): String {
    return when {
        "ECONNREFUSED" in reason || "refused" in reason -> "the computer isn't running setu"
        "host closed" in reason || "host stopped" in reason -> "the computer stopped sharing"
        "ETIMEDOUT" in reason || "timed out" in reason -> "the computer didn't answer"
        "ENETUNREACH" in reason || "unreachable" in reason -> "no connection to the computer"
        else -> reason
    } + if ("failed to connect" in reason) "\n($reason)" else ""
}

/** Polls for an active VPN: VPNs capture app traffic and can bypass the USB link. */
@Composable
private fun rememberVpnActive(): Boolean {
    val ctx = LocalContext.current
    var active by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        val cm = ctx.getSystemService(android.net.ConnectivityManager::class.java)
        while (true) {
            @Suppress("DEPRECATION")
            active = cm.allNetworks.any {
                cm.getNetworkCapabilities(it)?.hasTransport(android.net.NetworkCapabilities.TRANSPORT_VPN) == true
            }
            kotlinx.coroutines.delay(2000)
        }
    }
    return active
}

@Composable
private fun VpnWarning() {
    Surface(color = Color(0xFF3A2A12), shape = RoundedCornerShape(16.dp)) {
        Column(Modifier.fillMaxWidth().padding(18.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("A VPN is on", style = MaterialTheme.typography.titleSmall, color = Color(0xFFFFD58A))
            Text(
                "VPN apps (Tailscale, WireGuard, …) can send Setu's connection away from the USB cable, " +
                    "so it never reaches the computer. Turn the VPN off, or exclude Setu from it " +
                    "(in Tailscale: Settings → Split tunneling / Excluded apps).",
                style = MaterialTheme.typography.bodyMedium,
                color = Color(0xFFEADFCB),
            )
        }
    }
}

@Composable
private fun SetupSteps() {
    val ctx = LocalContext.current
    Column(verticalArrangement = Arrangement.spacedBy(14.dp), modifier = Modifier.padding(top = 4.dp)) {
        Text("To connect", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Step(1, "Connect this tablet to the computer with a USB cable.")
        Step(2, "Turn on USB tethering on this tablet.") {
            FilledTonalButton(onClick = { openTetherSettings(ctx) }) { Text("Open tethering settings") }
        }
        Step(3, "On the computer, run: setu start")
        Text(
            "This screen connects by itself as soon as the computer is found.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun Step(n: Int, text: String, action: (@Composable () -> Unit)? = null) {
    Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Box(
            Modifier.size(28.dp).clip(CircleShape).background(MaterialTheme.colorScheme.secondaryContainer),
            contentAlignment = Alignment.Center,
        ) {
            Text("$n", color = MaterialTheme.colorScheme.onSecondaryContainer, style = MaterialTheme.typography.labelLarge)
        }
        Column(Modifier.weight(1f).padding(top = 3.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(text, style = MaterialTheme.typography.bodyLarge)
            action?.invoke()
        }
    }
}

/** The README on GitHub: install, use and troubleshooting. */
private const val HELP_URL = "https://github.com/Jishnu-Prasad888/setu#readme"
private const val TROUBLESHOOTING_URL = "https://github.com/Jishnu-Prasad888/setu#troubleshooting"

/** Opens [url] in the browser. Over USB tethering alone there may be no
 *  internet; the browser then says so itself. */
private fun openUrl(ctx: Context, url: String) {
    runCatching {
        ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }.onFailure { Toast.makeText(ctx, "No browser found. Help is at $url", Toast.LENGTH_LONG).show() }
}

/** USB tethering lives on different screens per vendor; try the specific one first. */
private fun openTetherSettings(ctx: Context) {
    val candidates = listOf(
        Intent().setComponent(ComponentName("com.android.settings", "com.android.settings.TetherSettings")),
        Intent().setComponent(ComponentName("com.android.settings", "com.android.settings.Settings\$TetherSettingsActivity")),
        Intent(Settings.ACTION_WIRELESS_SETTINGS),
        Intent(Settings.ACTION_SETTINGS),
    )
    for (i in candidates) {
        if (runCatching { ctx.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess) return
    }
}

@Composable
private fun ManualConnect(initialHost: String, initialPort: Int, onConnect: (String, Int) -> Unit) {
    var host by rememberSaveable { mutableStateOf(initialHost) }
    var port by rememberSaveable { mutableStateOf(initialPort.toString()) }
    val p = port.toIntOrNull()
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            "Only needed for Wi-Fi or when automatic discovery is blocked. On the computer: setu --listen <ip>:7878",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = host, onValueChange = { host = it.trim() }, label = { Text("Computer IP") },
                singleLine = true, modifier = Modifier.weight(1f),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            )
            OutlinedTextField(
                value = port, onValueChange = { port = it.filter(Char::isDigit).take(5) }, label = { Text("Port") },
                singleLine = true, modifier = Modifier.width(110.dp),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            )
        }
        Button(onClick = { onConnect(host, p!!) }, enabled = host.isNotEmpty() && p != null && p in 1..65535) {
            Text("Connect")
        }
    }
}

// ---------------------------------------------------------------- stream

@Composable
private fun StreamScreen(controller: SetuController, state: SessionState.Streaming, host: DiscoveredHost?) {
    val session = controller.session
    var controls by remember { mutableStateOf(false) }
    var showStats by rememberSaveable { mutableStateOf(false) }
    var touchWanted by rememberSaveable { mutableStateOf(true) }
    val touchOffered = state.config?.touch == true
    // While touch is on, fingers on the picture go to the computer; the
    // controls open from the handle on the right edge (or Back).
    val touchOn = touchOffered && touchWanted
    val snap by session.snapshot.collectAsState()
    val firstFrame by session.hasPicture.collectAsState()
    val hasSound by session.hasSound.collectAsState()
    val volume = rememberMediaVolume(watch = controls)

    // Controls fade away by themselves, later if the volume is being set.
    LaunchedEffect(controls, volume.level) {
        if (controls) {
            kotlinx.coroutines.delay(4000)
            controls = false
        }
    }

    // Takes over from the screen-level Back (disconnect): with touch on, an
    // edge swipe meant for the computer must not end the session.
    BackHandler(enabled = touchOn && !controls) { controls = true }

    val tapToggles = if (touchOn) {
        Modifier
    } else {
        Modifier.clickable(
            interactionSource = remember { MutableInteractionSource() },
            indication = null,
        ) { controls = !controls }
    }
    Box(Modifier.fillMaxSize().background(Color.Black).then(tapToggles)) {
        // Keep the picture's shape: if the stream doesn't match this screen
        // exactly, it is letterboxed in black instead of stretched.
        val aspect = state.config?.takeIf { it.width > 0 && it.height > 0 }
            ?.let { it.width.toFloat() / it.height }
        val videoModifier = if (aspect != null) {
            Modifier.align(Alignment.Center).aspectRatio(aspect)
        } else {
            Modifier.fillMaxSize()
        }
        // The video path never touches Compose: MediaCodec renders into this
        // SurfaceView's Surface directly.
        AndroidView(
            modifier = videoModifier,
            factory = { ctx ->
                SurfaceView(ctx).apply {
                    holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(h: SurfaceHolder) = session.attachSurface(h.surface)
                        override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, ht: Int) = Unit
                        override fun surfaceDestroyed(h: SurfaceHolder) = session.detachSurface()
                    })
                }
            },
            update = { view ->
                if (touchOn) {
                    view.setOnTouchListener { v, e ->
                        v.parent?.requestDisallowInterceptTouchEvent(true)
                        session.sendTouch(TouchMapper.map(e, v.width, v.height))
                        true
                    }
                } else {
                    view.setOnTouchListener(null)
                    view.isClickable = false
                }
            },
        )

        if (touchOn && !controls) {
            Box(
                Modifier.align(Alignment.CenterEnd).size(width = 22.dp, height = 72.dp)
                    .clickable { controls = true },
                contentAlignment = Alignment.Center,
            ) {
                Box(Modifier.size(width = 5.dp, height = 44.dp).clip(CircleShape).background(Color(0x66FFFFFF)))
            }
        }

        if (!firstFrame) {
            Column(Modifier.align(Alignment.Center), horizontalAlignment = Alignment.CenterHorizontally) {
                CircularProgressIndicator(color = Accent)
                Spacer(Modifier.height(16.dp))
                Text("Waiting for the picture…", color = Color.White.copy(alpha = 0.8f))
            }
        }

        AnimatedVisibility(controls, enter = fadeIn(), exit = fadeOut(), modifier = Modifier.align(Alignment.TopCenter)) {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Row(
                    Modifier.padding(16.dp).clip(RoundedCornerShape(28.dp)).background(Color(0xE0151A1A))
                        .padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    StatusDot(Accent)
                    Text(host?.name ?: state.target, color = Color.White)
                    state.config?.let {
                        Text("${it.width}×${it.height} · ${it.fps} fps", color = Color.White.copy(alpha = 0.6f), fontSize = 13.sp)
                    }
                    if (touchOffered) {
                        TextButton(onClick = { touchWanted = !touchWanted }) {
                            Text(if (touchWanted) "Touch: on" else "Touch: off")
                        }
                    }
                    TextButton(onClick = { showStats = !showStats }) { Text(if (showStats) "Hide stats" else "Stats") }
                    Button(onClick = controller::userDisconnect) { Text("Disconnect") }
                }
                if (hasSound) VolumeSlider(volume)
            }
        }

        if (showStats) StatsOverlay(state, snap, Modifier.align(Alignment.BottomStart))
    }
}

/** The media volume as the controls show it. */
private class VolumeState(private val media: MediaVolume) {
    val max = media.max
    private var current by mutableIntStateOf(media.index)
    val level: Int get() = current

    fun set(level: Int) {
        media.index = level
        read()
    }

    fun read() {
        current = media.index
    }
}

/** While [watch] is true, also follows changes made elsewhere. */
@Composable
private fun rememberMediaVolume(watch: Boolean): VolumeState {
    val ctx = LocalContext.current
    val volume = remember { VolumeState(MediaVolume(ctx.getSystemService(AudioManager::class.java))) }
    LaunchedEffect(watch) {
        while (watch) {
            volume.read()
            kotlinx.coroutines.delay(300)
        }
    }
    return volume
}

@Composable
private fun VolumeSlider(volume: VolumeState) {
    Row(
        Modifier.width(420.dp).clip(RoundedCornerShape(28.dp)).background(Color(0xE0151A1A))
            .padding(horizontal = 20.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text("Volume", color = Color.White)
        Slider(
            value = volume.level.toFloat(),
            onValueChange = { volume.set(it.roundToInt()) },
            valueRange = 0f..volume.max.toFloat(),
            steps = (volume.max - 1).coerceAtLeast(0),
            modifier = Modifier.weight(1f),
        )
        Text("${volume.level * 100 / volume.max}%", color = Color.White.copy(alpha = 0.6f), fontSize = 13.sp)
    }
}

@Composable
private fun StatsOverlay(state: SessionState.Streaming, s: DecoderStats.Snapshot?, modifier: Modifier) {
    val cfg = state.config
    val lines = buildList {
        add("tcp ${state.target}")
        if (cfg != null) add("${cfg.width}x${cfg.height}@${cfg.fps} ${cfg.bitrateKbps} kbps enc=${cfg.encoder}")
        if (s != null) {
            add("dec=${s.decoder}")
            add(String.format(Locale.US, "rx %.1f fps  dec %.1f fps  dropped %d", s.receiveFps, s.decodeFps, s.dropped))
            add(String.format(Locale.US, "decode p50 %.1f ms  p95 %.1f ms", s.decodeP50, s.decodeP95))
            add(String.format(Locale.US, "capture→rx p50 %.1f ms  (%.1f MB)", s.transportP50, s.bytesReceived / 1e6))
        }
    }
    Column(modifier.padding(12.dp).clip(RoundedCornerShape(8.dp)).background(Color(0xAA000000)).padding(10.dp)) {
        lines.forEach { Text(it, color = Color(0xFF7CFC00), fontFamily = FontFamily.Monospace, fontSize = 12.sp) }
    }
}

// ---------------------------------------------------------------- diagnostics

@Composable
private fun DiagnosticsScreen(display: DisplayInfo, onClose: () -> Unit) {
    val decoders = remember { MediaCodecDecoder.describeAvcDecoders() }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(28.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Diagnostics", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.weight(1f))
            TextButton(onClick = onClose) { Text("Close") }
        }
        Text(
            "Device: ${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL}, API ${android.os.Build.VERSION.SDK_INT}",
            fontFamily = FontFamily.Monospace,
        )
        Text(
            "Display: ${display.width}x${display.height} @ ${display.refreshMilliHz / 1000.0} Hz, ${display.densityDpi} dpi",
            fontFamily = FontFamily.Monospace,
        )
        Text("H.264 decoders:", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
        decoders.forEach { d ->
            Text(
                "${d.name}\n  hw=${d.hardware} lowLatency=${d.lowLatency} max=${d.maxWidth}x${d.maxHeight} " +
                    "1080p max fps=${d.fps1080?.let { String.format(Locale.US, "%.0f", it) } ?: "?"}\n  profiles=${d.profiles}",
                fontFamily = FontFamily.Monospace, fontSize = 12.sp,
            )
        }
    }
}
