package com.asdk.voxtether

import android.Manifest
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.ui.zIndex
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private var pendingQr: QrPairing? = null
    private var scanMessage by mutableStateOf("")
    private var sending by mutableStateOf(false)
    private var showScanner by mutableStateOf(false)
    private var cameraAllowed by mutableStateOf(false)
    private val camera = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        cameraAllowed = it
        if (!it) scanMessage = "Allow camera access to scan, or open a QR image."
    }
    private val qrImage = registerForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) lifecycleScope.launch {
            val result = runCatching { readQrImage(contentResolver, uri) }.getOrNull()
            if (result == null) scanMessage = "Couldn’t read a QR code. Choose a clear screenshot."
            else acceptQr(result)
        }
    }

    private fun acceptQr(content: String) {
        if (!showScanner) return
        pendingQr = runCatching { QrPairing.parse(content) }.getOrNull()
        if (pendingQr == null) {
            scanMessage = "Scan the Wi-Fi code shown in VoxTether on your computer."
            return
        }
        showScanner = false
        requestHosting("Wi-Fi")
    }

    private var requestedMode = "Wi-Fi"
    private var denied by mutableStateOf(false)
    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        denied = requiredPermissions().any { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (!denied) startHosting(requestedMode) else pendingQr = null
    }

    private fun requiredPermissions() = buildList {
        add(Manifest.permission.RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= 37) add("android.permission.ACCESS_LOCAL_NETWORK")
    }

    private fun requestHosting(mode: String) {
        requestedMode = mode
        val missing = requiredPermissions().filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (missing.isEmpty()) startHosting(mode) else permissions.launch(missing.toTypedArray())
    }

    private fun startHosting(mode: String) {
        denied = false
        try {
            val qr = pendingQr
            pendingQr = null
            if (HostService.state.value.stage != "Searching")
                startForegroundService(Intent(this, HostService::class.java).putExtra("mode", mode))
            if (qr != null) lifecycleScope.launch {
                sending = true
                scanMessage = "Contacting your computer…"
                val success = runCatching { qr.send() }.getOrDefault(false)
                sending = false
                scanMessage = if (success || HostService.state.value.stage == "Idle") ""
                    else "Computer unavailable. Check Wi-Fi and scan the latest code."
            }
        } catch (failure: Exception) {
            HostService.state.value = HostState(stage = "Error", problem = failure.message.orEmpty())
        }
    }

    private fun command(action: String) {
        startService(Intent(this, HostService::class.java).setAction(action))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val tokens = JSONObject(assets.open("tokens.json").bufferedReader().use { it.readText() })
        val prefs = getSharedPreferences("settings", Context.MODE_PRIVATE)
        setContent {
            val state by HostService.state.collectAsState()
            var mode by remember { mutableStateOf(if (voxAccessory() != null) "USB" else prefs.getString("mode", "Wi-Fi") ?: "Wi-Fi") }
            var profile by remember { mutableStateOf(prefs.getString("profile", "Maximum")!!) }
            var visualization by remember { mutableStateOf(prefs.getString("visualization", "Bars")!!) }
            DisposableEffect(prefs) {
                val listener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { source, key ->
                    if (key == "visualization") visualization = source.getString(key, "Bars")!!
                }
                prefs.registerOnSharedPreferenceChangeListener(listener)
                onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
            }
            var profileMenu by remember { mutableStateOf(false) }
            var menu by remember { mutableStateOf(false) }
            var keepScreen by remember { mutableStateOf(prefs.getBoolean("keep", false)) }
            val armed = state.stage in listOf("Searching", "Connected", "Streaming")
            SideEffect {
                if (keepScreen && armed) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
            val dark = isSystemInDarkTheme()
            val palette = tokens.getJSONObject(if (dark) "dark" else "light")
            fun color(name: String) = Color(android.graphics.Color.parseColor(palette.getString(name)))
            val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
                primary = color("accent"), onPrimary = color("onInk"),
                primaryContainer = color("accentContainer"), onPrimaryContainer = color("ink"),
                secondary = color("accent"), onSecondary = color("onInk"),
                secondaryContainer = color("accentContainer"), onSecondaryContainer = color("ink"),
                tertiary = color("live"), onTertiary = color("onInk"),
                tertiaryContainer = color("alternate"), onTertiaryContainer = color("live"),
                background = color("background"), onBackground = color("ink"),
                surface = color("surface"), onSurface = color("ink"), onSurfaceVariant = color("muted"),
                surfaceVariant = color("alternate"), outline = color("muted"), outlineVariant = color("border"),
                error = color("danger"), onError = color("onInk"), errorContainer = color("alternate"),
                onErrorContainer = color("danger"), surfaceTint = Color.Transparent,
                surfaceContainer = color("surface"), surfaceContainerLow = color("surface"),
                surfaceContainerHigh = color("alternate"), surfaceContainerHighest = color("alternate"),
                surfaceContainerLowest = color("background"),
            )
            val context = LocalContext.current
            val sans = remember { FontFamily(Font("instrument_sans.ttf", context.assets)) }
            val serif = remember { FontFamily(Font("instrument_serif.ttf", context.assets)) }
            val radius = tokens.getJSONObject("radius")
            val spaces = tokens.getJSONObject("space")
            val scale = tokens.getJSONObject("type")
            val padding = spaces.getInt("large").dp
            val shapes = Shapes(small = RoundedCornerShape(radius.getInt("field").dp),
                medium = RoundedCornerShape(radius.getInt("card").dp),
                large = RoundedCornerShape(radius.getInt("card").dp),
                extraLarge = RoundedCornerShape(radius.getInt("sheet").dp))
            val typography = Typography(
                headlineLarge = TextStyle(fontFamily = serif, fontSize = scale.getInt("headline").sp, lineHeight = 49.sp),
                titleLarge = TextStyle(fontFamily = serif, fontSize = scale.getInt("title").sp),
                bodyLarge = TextStyle(fontFamily = sans, fontSize = scale.getInt("body").sp, lineHeight = 22.sp),
                bodyMedium = TextStyle(fontFamily = sans, fontSize = scale.getInt("body").sp, lineHeight = 21.sp),
                labelLarge = TextStyle(fontFamily = sans, fontSize = scale.getInt("label").sp),
            )
            MaterialTheme(colorScheme = scheme, shapes = shapes, typography = typography) {
                Scaffold(containerColor = scheme.background, contentWindowInsets = WindowInsets.safeDrawing) { content ->
                    PageStack(Modifier.fillMaxSize().padding(content).consumeWindowInsets(content)) { page, open, back ->
                        Box(Modifier.fillMaxSize().padding(horizontal = padding)) {
                            Column(Modifier.fillMaxSize()) {
                                if (page == "Settings") {
                                    SettingsContent(prefs, state, keepScreen, { keepScreen = it }, open, armed, profile, visualization, {
                                        visualization = it
                                        prefs.edit().putString("visualization", it).putBoolean("stylePending", true).apply()
                                    }) { profileMenu = true }
                                } else if (page == "Connection help") {
                                    ConnectionGuide(if (armed) state.mode else mode, { openTethering() }, back)
                                } else if (page.isNotEmpty()) {
                                    PolicyContent(page)
                                } else {
                                    val selected = if (armed) state.mode else mode
                                    if (menu && !armed) {
                                        ChoiceSheet("Connection", listOf("Wi-Fi", "USB"), selected,
                                            { if (it == "USB") Icons.Outlined.Usb else Icons.Outlined.Wifi },
                                            { menu = false }) {
                                            mode = it
                                            prefs.edit().putString("mode", it).apply()
                                            menu = false
                                        }
                                    }
                                    Column(Modifier.weight(1f).fillMaxWidth().pageScroll().padding(vertical = 28.dp),
                                        verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                                        if (state.stage == "Searching") CircularProgressIndicator(Modifier.size(27.dp),
                                            color = scheme.secondary, strokeWidth = 2.dp)
                                        else Icon(painterResource(R.drawable.waveform), null,
                                            Modifier.size(56.dp), tint = scheme.primary)
                                        Spacer(Modifier.height(14.dp))
                                        Text(when {
                                            denied -> "Permission needed"
                                            state.stage == "Searching" -> "Looking for clients…"
                                            state.stage == "Streaming" -> "You’re live"
                                            state.stage == "Connected" -> "Connected"
                                            state.stage == "Error" -> "Connection error"
                                            else -> "Your phone, your mic"
                                        }, style = typography.headlineLarge,
                                            textAlign = androidx.compose.ui.text.style.TextAlign.Center)
                                        Spacer(Modifier.height(8.dp))
                                        Text(when {
                                            denied -> "Allow microphone and local-network access to host."
                                            state.problem.isNotBlank() -> state.problem
                                            state.client.isNotBlank() -> state.client
                                            state.address == USB_DEBUG -> "Waiting for an authorized USB computer or USB tethering."
                                            state.address.isNotBlank() -> state.address
                                            selected == "USB" -> "Connect your phone with a USB cable."
                                            else -> "Connect both devices to the same Wi-Fi network."
                                        }, Modifier.widthIn(max = 285.dp), color = scheme.onSurfaceVariant, textAlign = TextAlign.Center)
                                        if (!armed) {
                                            Spacer(Modifier.height(24.dp))
                                            ActionButton("$profile quality",
                                                Icons.Outlined.GraphicEq, { profileMenu = true },
                                                colors = ButtonDefaults.textButtonColors(contentColor = scheme.onSurfaceVariant))
                                        }
                                        if (!armed || (selected == "Wi-Fi" && state.stage == "Searching")) {
                                            Spacer(Modifier.height(8.dp))
                                            if (!sending) {
                                                ActionButton("Scan PC QR code", Icons.Outlined.QrCodeScanner, {
                                                    scanMessage = ""
                                                    showScanner = true
                                                    cameraAllowed = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
                                                    if (!cameraAllowed) camera.launch(Manifest.permission.CAMERA)
                                                }, colors = ButtonDefaults.filledTonalButtonColors())
                                                if (!armed) {
                                                    Spacer(Modifier.height(8.dp))
                                                    ActionButton("Pair manually", Icons.Outlined.Password, {
                                                        scanMessage = ""
                                                        mode = "Wi-Fi"
                                                        requestHosting(mode)
                                                    }, Modifier.fillMaxWidth(),
                                                        ButtonDefaults.textButtonColors(contentColor = scheme.onSurfaceVariant))
                                                }
                                            }
                                            if (scanMessage.isNotBlank()) Text(scanMessage, Modifier.padding(12.dp),
                                                color = scheme.onSurfaceVariant, textAlign = TextAlign.Center)
                                        }
                                        if (!sending && state.code.isNotBlank() && state.address != USB_DEBUG) {
                                            Spacer(Modifier.height(20.dp))
                                            Surface(Modifier.fillMaxWidth(), shape = shapes.medium) {
                                                Column(Modifier.padding(16.dp)) {
                                                    Text("Pairing code", style = typography.labelLarge)
                                                    Text("On your PC, choose Pair manually and enter this code.",
                                                        color = scheme.onSurfaceVariant)
                                                    Spacer(Modifier.height(8.dp))
                                                    Text(state.code)
                                                    Spacer(Modifier.height(8.dp))
                                                    ActionButton("Copy code", Icons.Outlined.ContentCopy, {
                                                        getSystemService(ClipboardManager::class.java)
                                                            .setPrimaryClip(ClipData.newPlainText("VoxTether pairing code", state.code))
                                                    }, Modifier.fillMaxWidth())
                                                }
                                            }
                                        }
                                        state.format?.let {
                                            Spacer(Modifier.height(20.dp))
                                            Surface(Modifier.fillMaxWidth(), shape = shapes.medium) {
                                                Column(Modifier.padding(16.dp)) {
                                                    Text(state.pcStatus.ifBlank { "Streaming" }, color = scheme.tertiary)
                                                    Spacer(Modifier.height(8.dp))
                                                    LiveWaveform(visualization)
                                                    Spacer(Modifier.height(8.dp))
                                                    Text(formatSummary(it), style = typography.labelLarge)
                                                    state.rttMs?.let { roundTrip -> Text("Link round trip $roundTrip ms", style = typography.labelLarge) }
                                                    Spacer(Modifier.height(8.dp))
                                                    ActionButton("Disconnect desktop", Icons.Outlined.LinkOff,
                                                        { command(HostService.DISCONNECT) }, Modifier.fillMaxWidth())
                                                }
                                            }
                                        }
                                    }
                                    if (selected == "USB" && (armed || voxAccessory() != null) && (state.address.isBlank() || state.address == USB_DEBUG) && state.client.isEmpty()) {
                                        val accessory = voxAccessory()
                                        val needsAccess = accessory != null && !hasAccessoryAccess(accessory)
                                        ActionButton(
                                            if (needsAccess) "Allow USB accessory" else "Open USB settings",
                                            Icons.Outlined.Usb,
                                            {
                                                if (needsAccess) {
                                                    val result = PendingIntent.getBroadcast(this@MainActivity, 8,
                                                        Intent("com.asdk.voxtether.ACCESSORY_PERMISSION").setPackage(packageName),
                                                        PendingIntent.FLAG_IMMUTABLE)
                                                    getSystemService(UsbManager::class.java).requestPermission(accessory, result)
                                                } else openTethering()
                                            }, Modifier.fillMaxWidth(),
                                        )
                                    }
                                    Surface(shape = RoundedCornerShape(100.dp), color = scheme.surface, border = androidx.compose.foundation.BorderStroke(1.dp, scheme.outlineVariant),
                                        modifier = Modifier.fillMaxWidth().padding(vertical = 14.dp)) {
                                        Row(Modifier.padding(7.dp), horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            verticalAlignment = Alignment.CenterVertically) {
                                            val transport = if (selected == "USB") Icons.Outlined.Usb else Icons.Outlined.Wifi
                                            if (armed) {
                                                Icon(transport, selected, Modifier.padding(horizontal = 14.dp))
                                            } else {
                                                ActionButton(selected, transport, { menu = true }, Modifier.weight(0.8f))
                                            }
                                            ActionButton(
                                                when { armed -> "Stop hosting"; denied -> "Allow access"; else -> "Start hosting" },
                                                when { armed -> Icons.Outlined.Stop; denied -> Icons.Outlined.LockOpen; else -> Icons.Outlined.Mic },
                                                { scanMessage = ""; if (armed) command(HostService.STOP) else requestHosting(selected) },
                                                Modifier.weight(1.2f), ButtonDefaults.buttonColors(),
                                            )
                                        }
                                    }
                                }
                            }
                            Row(Modifier.fillMaxWidth().height(AppBarHeight).zIndex(1f), verticalAlignment = Alignment.CenterVertically) {
                                if (page.isEmpty()) {
                                    IconButton({ open("Connection help") }) {
                                        Icon(Icons.AutoMirrored.Outlined.HelpOutline, "Connection help")
                                    }
                                    Text("VoxTether", Modifier.weight(1f), style = typography.titleLarge,
                                        textAlign = TextAlign.Center)
                                    IconButton({ open("Settings") }) {
                                        Icon(Icons.Outlined.Tune, "Settings")
                                    }
                                } else {
                                    IconButton(back, Modifier.size(48.dp)) {
                                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, "Back")
                                    }
                                    Text(page, Modifier.weight(1f), style = typography.titleLarge, textAlign = TextAlign.Center)
                                    Spacer(Modifier.width(48.dp))
                                }
                            }
                        }
                    }
                }
                if (showScanner && state.pairing.isEmpty() && state.client.isBlank()) {
                    ScannerDialog(cameraAllowed, scanMessage, ::acceptQr,
                        { qrImage.launch("image/*") }, { showScanner = false; scanMessage = "" })
                }
                if (profileMenu && state.pairing.isEmpty()) {
                    QualitySheet(profile, prefs.getBoolean("mono", false), state.format,
                        state.routedInputId ?: prefs.getInt("microphone", 0), { profileMenu = false }) {
                        profile = it
                        prefs.edit().putString("profile", it).apply()
                        profileMenu = false
                    }
                }
                if (state.pairing.isNotEmpty()) {
                    AlertDialog({ command(HostService.DECLINE) },
                        title = { Text("Pair with this computer?") }, text = { Text(state.pairing) },
                        confirmButton = {
                            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                ActionButton("Approve", Icons.Outlined.Check, { command(HostService.APPROVE) },
                                    Modifier.fillMaxWidth(), ButtonDefaults.buttonColors())
                                ActionButton("Decline", Icons.Outlined.Close, { command(HostService.DECLINE) },
                                    Modifier.fillMaxWidth())
                            }
                        })
                }
            }
        }
    }

    private fun openTethering() {
        val intent = Intent(Intent.ACTION_MAIN).setClassName("com.android.settings", "com.android.settings.TetherSettings")
        runCatching { startActivity(intent) }.onFailure { startActivity(Intent(Settings.ACTION_WIRELESS_SETTINGS)) }
    }
}

private fun formatSummary(format: JSONObject) =
    "${format.optInt("rate")} Hz · ${format.optString("sample")} PCM · ${format.optInt("channels")} ch"

@Composable
private fun ActionButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    colors: ButtonColors = ButtonDefaults.textButtonColors(),
) {
    Button(onClick, modifier.heightIn(min = 48.dp), colors = colors,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 9.dp)) {
        Icon(icon, null, Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(label, textAlign = TextAlign.Center)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChoiceSheet(
    title: String,
    items: List<String>,
    selected: String,
    icon: (String) -> ImageVector,
    dismiss: () -> Unit,
    choose: (String) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = MaterialTheme.colorScheme.background,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 18.dp).verticalScroll(rememberScrollState())) {
            Text(title, Modifier.fillMaxWidth().padding(bottom = 18.dp),
                textAlign = TextAlign.Center, style = MaterialTheme.typography.titleLarge)
            RowGroup {
                items.forEach { item ->
                    SettingsRow(icon(item), item, null, { choose(item) }) {
                        if (item == selected) Icon(Icons.Outlined.Check, "Selected", tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsContent(
    prefs: android.content.SharedPreferences,
    state: HostState,
    keep: Boolean,
    keepChanged: (Boolean) -> Unit,
    open: (String) -> Unit,
    armed: Boolean,
    profile: String,
    visualization: String,
    setVisualization: (String) -> Unit,
    showQuality: () -> Unit,
) {
    val context = LocalContext.current
    val audio = context.getSystemService(AudioManager::class.java)
    val devices = audio.getDevices(AudioManager.GET_DEVICES_INPUTS)
    var microphone by remember { mutableIntStateOf(prefs.getInt("microphone", 0)) }
    var visualMenu by remember { mutableStateOf(false) }
    var micMenu by remember { mutableStateOf(false) }
    var mono by remember { mutableStateOf(prefs.getBoolean("mono", false)) }
    var forget by remember { mutableStateOf(false) }
    Column(Modifier.pageScroll().padding(bottom = 24.dp)) {
        Section("Audio quality") {
            SettingsRow(Icons.Outlined.GraphicEq, "Quality profile",
                if (armed) "$profile · Next connection" else profile, showQuality) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            val inputs = listOf(0 to "Automatic") + devices.map { it.id to "${it.productName} · ${it.id}" }
            val input = inputs.firstOrNull { it.first == microphone }?.second ?: "Automatic"
            SettingsRow(Icons.Outlined.Mic, "Microphone", input, { micMenu = true }) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            if (micMenu) ChoiceSheet("Microphone", inputs.map { it.second }, input,
                { Icons.Outlined.Mic }, { micMenu = false }) { item ->
                microphone = inputs.first { it.second == item }.first
                prefs.edit().putInt("microphone", microphone).apply()
                micMenu = false
            }
            val format = state.format
            val raw = audio.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED) == "true"
            SettingsRow(Icons.Outlined.Info, "Technical details",
                if (format == null) "Connect to see the active PCM format. Raw source: ${if (raw) "available" else "unavailable"}."
                else "${format.optString("source")} · ${formatSummary(format)}\nDevice: ${format.optString("device_rate", "unknown")} Hz · ${format.optString("device_encoding", "unknown")} · ${format.optString("device_channels", "unknown")} ch\nRoute: ${format.optString("route")}\nEffects: ${format.optString("effects").ifBlank { "none reported" }}\nRaw source: ${if (raw) "available" else "unavailable"}\nLink round trip: ${state.rttMs?.let { "$it ms" } ?: "measuring"}") {}
        }
        Section("Display") {
            SettingsRow(Icons.Outlined.GraphicEq, "Visualization", visualization, { visualMenu = true }) {
                Icon(Icons.Outlined.ChevronRight, null)
            }
            if (visualMenu) ChoiceSheet("Visualization", listOf("Bars", "Dots", "Ribbon"), visualization,
                { when (it) {
                    "Dots" -> Icons.Outlined.Grain
                    "Ribbon" -> Icons.Outlined.Waves
                    else -> Icons.Outlined.GraphicEq
                } }, { visualMenu = false }) {
                setVisualization(it)
                visualMenu = false
            }
        }
        Section("Recording") {
            SettingsRow(Icons.Outlined.Smartphone, "Keep Screen On", "Keep the display awake while hosting.") {
                Switch(keep, { keepChanged(it); prefs.edit().putBoolean("keep", it).apply() },
                    Modifier.semantics { contentDescription = "Keep Screen On" },
                    thumbContent = { Icon(if (keep) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
            SettingsRow(Icons.Outlined.MicNone, "Mono Recording", "Capture one channel and play it through both sides.") {
                Switch(mono, { mono = it; prefs.edit().putBoolean("mono", it).apply() },
                    Modifier.semantics { contentDescription = "Mono Recording" },
                    thumbContent = { Icon(if (mono) Icons.Outlined.Check else Icons.Outlined.Close, null, Modifier.size(14.dp)) })
            }
        }
        fun openLink(address: String) {
            try {
                context.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(address)))
            } catch (_: android.content.ActivityNotFoundException) {
                android.widget.Toast.makeText(context, "No browser available", android.widget.Toast.LENGTH_SHORT).show()
            }
        }
        Section("Credits") {
            SettingsRow(Icons.Outlined.PersonOutline, "theonlyasdk", "Creator · GitHub", { openLink("https://github.com/theonlyasdk") }) {
                Icon(Icons.AutoMirrored.Outlined.OpenInNew, null)
            }
            SettingsRow(Icons.Outlined.Code, "Source code", "theonlyasdk/VoxTether", { openLink("https://github.com/theonlyasdk/VoxTether") }) {
                Icon(Icons.AutoMirrored.Outlined.OpenInNew, null)
            }
        }
        Section("About") {
            for ((icon, title) in listOf(Icons.Outlined.Security to "Privacy Policy",
                Icons.Outlined.Description to "Terms of Service")) {
                SettingsRow(icon, title, null, { open(title) }) {
                    Icon(Icons.Outlined.ChevronRight, null)
                }
            }
            SettingsRow(Icons.Outlined.Forum, "Feedback", null, { openLink("https://github.com/theonlyasdk/VoxTether/issues") }) {
                Icon(Icons.AutoMirrored.Outlined.OpenInNew, null)
            }
            SettingsRow(Icons.Outlined.Language, "Website", "theonlyasdk.github.io",
                { openLink("https://theonlyasdk.github.io/") }) {
                Icon(Icons.AutoMirrored.Outlined.OpenInNew, null)
            }
            SettingsRow(Icons.Outlined.LinkOff, "Forget paired computers", null, { forget = true }) {
                Icon(Icons.Outlined.DeleteOutline, null, tint = MaterialTheme.colorScheme.error)
            }
            SettingsRow(Icons.Outlined.Info, "Version", "0.1.0") {}
        }
    }
    if (forget) AlertDialog({ forget = false }, title = { Text("Forget paired computers?") },
        text = { Text("Each computer will need a new pairing code.") },
        confirmButton = {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ActionButton("Forget all", Icons.Outlined.LinkOff, {
                    context.getSharedPreferences("peers", Context.MODE_PRIVATE).edit().clear().apply()
                    forget = false
                }, Modifier.fillMaxWidth(), ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError))
                ActionButton("Cancel", Icons.Outlined.Close, { forget = false }, Modifier.fillMaxWidth())
            }
        })
}

@Composable
private fun Section(title: String, body: @Composable ColumnScope.() -> Unit) {
    Text(title, Modifier.padding(start = 12.dp, top = 16.dp, bottom = 8.dp),
        color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelLarge)
    RowGroup(body)
}

@Composable
internal fun RowGroup(body: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium),
        verticalArrangement = Arrangement.spacedBy(2.dp), content = body)
}

@Composable
private fun SettingsRow(icon: ImageVector, label: String, description: String?, onClick: (() -> Unit)? = null, trailing: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).background(MaterialTheme.colorScheme.surface)
        .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
        .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(icon, null, Modifier.size(21.dp))
        Column(Modifier.weight(1f)) {
            Text(label)
            if (description != null) Text(description, color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.labelLarge)
        }
        trailing()
    }
}

@Composable
private fun PolicyContent(title: String) {
    val assets = LocalContext.current.assets
    val sections = remember(title) {
        val document = assets.open("policies.json").bufferedReader().use { it.readText() }
        JSONObject(document).getJSONArray(title)
    }
    Column(Modifier.pageScroll().padding(bottom = 28.dp)) {
        repeat(sections.length()) { index ->
            val section = sections.getJSONArray(index)
            val heading = section.getString(0)
            val icon = when (heading) {
                "Microphone access" -> Icons.Outlined.MicNone
                "Local discovery and pairing" -> Icons.Outlined.Wifi
                "What travels between devices" -> Icons.Outlined.SyncAlt
                "Recordings and other apps" -> Icons.Outlined.GraphicEq
                "Storage and deletion" -> Icons.Outlined.Storage
                "Feedback and external links" -> Icons.AutoMirrored.Outlined.OpenInNew
                "Using VoxTether" -> Icons.Outlined.GraphicEq
                "Permission to record" -> Icons.Outlined.VerifiedUser
                "Paired devices" -> Icons.Outlined.Devices
                "Recordings and reliability" -> Icons.Outlined.Backup
                "Third-party software" -> Icons.Outlined.Apps
                "Software license" -> Icons.Outlined.Description
                "Warranty and liability" -> Icons.Outlined.Balance
                "Questions" -> Icons.AutoMirrored.Outlined.HelpOutline
                else -> Icons.Outlined.Info
            }
            Row(Modifier.padding(top = 18.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                Icon(icon, null, Modifier.size(21.dp), tint = MaterialTheme.colorScheme.primary)
                Text(heading, style = MaterialTheme.typography.titleLarge, color = MaterialTheme.colorScheme.primary)
            }
            Text(section.getString(1), style = MaterialTheme.typography.bodyLarge)
        }
    }
}

private val AppBarHeight = 62.dp

@Composable
internal fun Modifier.pageScroll(): Modifier {
    val background = MaterialTheme.colorScheme.background
    // The header floats above the scroll viewport. Paint only the color fade
    // over its content so the controls and title remain sharp.
    return drawWithCache {
        val height = (AppBarHeight + 20.dp).toPx()
        val fade = Brush.verticalGradient(
            0f to background, .32f to background.copy(alpha = .97f),
            .55f to background.copy(alpha = .88f), .8f to background.copy(alpha = .32f),
            1f to background.copy(alpha = 0f), endY = height)
        onDrawWithContent {
            drawContent()
            drawRect(fade, size = size.copy(height = height))
        }
    }.verticalScroll(rememberScrollState()).padding(top = AppBarHeight + 10.dp)
}
